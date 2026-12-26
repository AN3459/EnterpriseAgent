use std::path::{Path, PathBuf};

use ea_extensions::SkillRegistry;
use ea_llm::{LlmMessage, ToolCallSpec};
use ea_protocol::{
    AgentMode, EventMsg, MemoryScope, MemoryTier, MemoryWritePolicy, RoutineTrigger,
};
use ea_workspace::checkpoint::WorktreeGuard;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::context::{STATIC_SYSTEM_PROMPT, static_tool_definitions};

use super::{NotifySinkRequest, SoulUpdateRequest, ToolExecEnv};

pub(crate) async fn execute_spawn_subagent(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let role = args
        .get("role")
        .and_then(|v| v.as_str())
        .unwrap_or("Worker");
    let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
    let isolation = args
        .get("isolation")
        .and_then(|v| v.as_str())
        .unwrap_or("readonly");
    ea_llm::Run::child(ea_llm::Purpose::Subagent).scope(run_subagent(env, role, prompt, isolation)).await
}

// This event is a receipt for the operation, never a copy of private content.
// Only the store can issue an id. Never infer outcomes from a tool's prose.
#[derive(serde::Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum MemoryReceipt {
    Denied,
    Review,
    Saved { id: String, scope: MemoryScope },
    Updated { id: String, scope: MemoryScope },
    Unchanged { id: String, scope: MemoryScope },
    Skipped,
    Deleted { id: String, scope: MemoryScope },
    Error,
}

pub(super) fn memory_change(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
    failure: &mut Option<super::FailureReceipt>,
) -> (String, bool) {
    let mut receipt = MemoryReceipt::Error;
    let save = call.name == "memory_save";
    let result = if let Some(source) = &env.preference_source {
        receipt = private_change(env, args, save, source);
        match receipt {
            MemoryReceipt::Error => ("memory_save error: preference storage unavailable".into(), false),
            MemoryReceipt::Denied => ("MEMORY_LOCKED: private preference not authorized".into(), false),
            _ => ("Private preference processed.".into(), false),
        }
    } else if env.is_team_bot && (env.is_group_session || env.mode != AgentMode::Execute
        || !env.llm.conversation_memory_writes() || env.cancel.is_cancelled()
        || !env.team_write_check.as_ref().is_some_and(|check| check())
        || !matches!(&env.memory_write_policy, MemoryWritePolicy::TeamBotAdminCoaching { agent_id }
            if env.agent_id.as_ref() == Some(agent_id))
        || (save && env.memory_intent != Some("team_coaching")))
    {
        receipt = MemoryReceipt::Denied;
        ("MEMORY_LOCKED: Shared memory is host-managed. No change. Do not retry or save elsewhere. Do not infer an identity or settings problem.".into(), false)
    } else if save && env.is_team_bot {
        execute_memory_save(env, args, &mut receipt)
    } else if env.memory_intent != Some(if save { "save" } else { "delete" }) {
        receipt = MemoryReceipt::Denied;
        ("MEMORY_LOCKED: explicit human request required under current memory policy. No change. Do not retry, change scope, save elsewhere or infer an identity mismatch.".into(), false)
    } else if save {
        execute_memory_save(env, args, &mut receipt)
    } else {
        execute_memory_delete(env, args, &mut receipt)
    };
    if matches!(receipt, MemoryReceipt::Denied) || (env.is_team_bot && save && matches!(receipt, MemoryReceipt::Skipped | MemoryReceipt::Error)) {
        *failure = Some(super::FailureReceipt::MemoryDenied);
    }
    emit_memory_receipt(env, call, receipt);
    result
}

pub(super) fn memory_blocked(env: &ToolExecEnv, call: &ToolCallSpec, failure: &mut Option<super::FailureReceipt>) {
    if matches!(call.name.as_str(), "memory_save" | "memory_delete") {
        *failure = Some(super::FailureReceipt::MemoryDenied);
        emit_memory_receipt(env, call, MemoryReceipt::Denied);
    }
}

fn emit_memory_receipt(env: &ToolExecEnv, call: &ToolCallSpec, receipt: MemoryReceipt) {
    let mut payload = json!(receipt);
    if env.preference_source.is_some() {
        payload["automatic"] = json!(true);
    }
    (env.emit)(EventMsg::ToolOutputDelta {
        call_id: call.id.clone(),
        stream: "memory_receipt".into(),
        chunk: payload.to_string(),
        speaker: env.default_speaker.clone(),
    });
}

fn private_change(
    env: &ToolExecEnv,
    args: &Value,
    save: bool,
    source: &ea_extensions::memory::PreferenceSource,
) -> MemoryReceipt {
    use ea_extensions::memory::PreferenceResult;
    let (Some(principal), Some(agent), Some(mem)) = (&env.caller_id, &env.agent_id, &env.memory_store) else {
        return MemoryReceipt::Denied;
    };
    if !matches!(env.memory_write_policy, MemoryWritePolicy::PersonalOwner)
        || env.mode != AgentMode::Execute || env.is_group_session || env.is_team_bot
        || env.memory_agent_id.as_ref().is_some_and(|id| id != agent)
        || env.cancel.is_cancelled() || !env.llm.conversation_memory_writes()
        || !env.llm.automatic_personal_memory()
    {
        return MemoryReceipt::Denied;
    }
    let Some(key) = args[if save { "key" } else { "key_or_id" }].as_str() else {
        return MemoryReceipt::Error;
    };
    let value = if save {
        let Some(text) = args["content"].as_str() else { return MemoryReceipt::Error };
        Some(text)
    } else { None };
    let scope = MemoryScope::User;
    let receipt = match mem.commit_preference(agent, principal, &env.session_id, source, key, value) {
        Ok(PreferenceResult::Created(id)) => MemoryReceipt::Saved { id, scope },
        Ok(PreferenceResult::Updated(id)) => MemoryReceipt::Updated { id, scope },
        Ok(PreferenceResult::Deleted(id)) => MemoryReceipt::Deleted { id, scope },
        Ok(PreferenceResult::Unchanged(id)) => return MemoryReceipt::Unchanged { id, scope },
        Ok(PreferenceResult::Skipped) => return MemoryReceipt::Skipped,
        Err(_) => return MemoryReceipt::Error,
    };
    if let Some(notify) = &env.state_change_notifier {
        notify(agent, &["memoryFacts", "memoryDoc"]);
    }
    (env.emit)(EventMsg::AgentStateChanged {
        agent_id: agent.clone(),
        families: vec!["memoryFacts".into(), "memoryDoc".into()],
        changed_at_ms: ea_protocol::now_ms(),
    });
    receipt
}

fn execute_memory_delete(env: &ToolExecEnv, args: &Value, receipt: &mut MemoryReceipt) -> (String, bool) {
    let Some(mem) = &env.memory_store else {
        return ("Memory store unavailable.".to_string(), false);
    };
    let target = args
        .get("key_or_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if target.is_empty() {
        return ("memory_delete error: key_or_id is required".to_string(), false);
    }
    let scope_agent = match &env.memory_write_policy {
        MemoryWritePolicy::LockedReadOnly => {
            *receipt = MemoryReceipt::Denied;
            return (
                "MEMORY_LOCKED: This Team Bot's memory is strictly read-only in non-admin and group conversations."
                    .to_string(),
                false,
            );
        }
        MemoryWritePolicy::GroupBoro { scope_agent_id, .. } => Some(scope_agent_id.clone()),
        MemoryWritePolicy::TeamBotAdminCoaching { agent_id } => Some(agent_id.clone()),
        MemoryWritePolicy::PersonalOwner => {
            env.memory_agent_id.clone().or_else(|| env.agent_id.clone())
        }
    };
    let Some(scope_agent) = scope_agent else {
        return (
            "memory_delete error: no memory scope for this session".to_string(),
            false,
        );
    };
    let records = if matches!(env.memory_write_policy,MemoryWritePolicy::PersonalOwner) {
        mem.list_for_context_scoped(Some(&env.memory_workspace_cwd),Some(&scope_agent),env.caller_id.as_deref(),500)
            .unwrap_or_default().into_iter().filter(|r|matches!(r.scope,MemoryScope::Agent|MemoryScope::User)).collect()
    }else{mem.list_agent_scoped_only(&scope_agent,500).unwrap_or_default()};
    let Some(record) = records
        .into_iter()
        .find(|r| r.id == target || r.key == target)
    else {
        return (
            format!("memory_delete error: memory `{target}` not found"),
            false,
        );
    };
    match mem.delete(&record.id) {
        Ok(true) => {
            *receipt = MemoryReceipt::Deleted { id: record.id.clone(), scope: record.scope };
            if record.scope == MemoryScope::Agent {
                let _ = mem.bump_team_context_summary(&scope_agent);
            }
            if let Some(notify) = &env.state_change_notifier {
                notify(
                    env.agent_id.as_deref().unwrap_or("*"),
                    &["memoryFacts", "teamSummary", "memoryDoc"],
                );
            }
            (format!("Deleted memory `{}`.", record.key), false)
        }
        Ok(false) => (
            format!("memory_delete error: memory `{target}` not found"),
            false,
        ),
        Err(e) => (format!("memory_delete error: {e}"), false),
    }
}

fn execute_memory_save(env: &ToolExecEnv, args: &Value, receipt: &mut MemoryReceipt) -> (String, bool) {
    let Some(mem) = &env.memory_store else {
        return ("Memory store unavailable.".to_string(), false);
    };
    let key = args
        .get("key")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let content = args
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if key.is_empty() || content.is_empty() {
        return (
            "memory_save error: key and content are required".to_string(),
            false,
        );
    }
    if ea_extensions::memory::contains_credential_pattern(content)
        || ea_extensions::memory::contains_credential_pattern(key)
    {
        return (
            "memory_save error: credential-like content cannot be stored".to_string(),
            false,
        );
    }
    match &env.memory_write_policy {
        MemoryWritePolicy::LockedReadOnly => {
            *receipt = MemoryReceipt::Denied;
            return (
                "MEMORY_LOCKED: This Team Bot's memory is strictly read-only in non-admin and group conversations. Only System Administrators or designated Team Bot Managers can record memories or rules for this bot in 1:1 coaching chats. Continue assisting the user normally without saving memory."
                    .to_string(),
                false,
            );
        }
        MemoryWritePolicy::GroupBoro {
            group_id,
            scope_agent_id,
        } => {
            let tier = match args.get("tier").and_then(|v| v.as_str()) {
                Some("profile") => MemoryTier::Profile,
                Some("journal") => MemoryTier::Journal,
                _ => MemoryTier::Log,
            };
            let tags: Vec<String> = args
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let learned_at_ms = args
                .get("learned_at_ms")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let saved = mem.upsert_detailed(
                MemoryScope::Agent,
                None,
                Some(scope_agent_id.as_str()),
                env.caller_id.as_deref(),
                key,
                content,
                tags,
                tier,
                learned_at_ms,
            );
            return match saved {
                Ok(rec) => {
                    *receipt = MemoryReceipt::Saved { id: rec.id.clone(), scope: rec.scope };
                    let prose = mem
                        .render_deterministic_summary(scope_agent_id)
                        .unwrap_or_default();
                    let _ = mem.upsert_team_context_summary(
                        scope_agent_id,
                        &prose,
                        &env.provider.model,
                    );
                    if let Some(notify) = &env.memory_change_notifier {
                        notify(group_id);
                    }
                    if let Some(notify) = &env.state_change_notifier {
                        notify(
                            env.agent_id.as_deref().unwrap_or("*"),
                            &["memoryFacts", "teamSummary", "memoryDoc"],
                        );
                    }
                    (
                        format!("Saved group memory `{}` for group `{}`.", rec.key, group_id),
                        false,
                    )
                }
                Err(e) => (format!("memory_save error: {e}"), false),
            };
        }
        MemoryWritePolicy::TeamBotAdminCoaching { agent_id } => {
            use ea_extensions::memory::PreferenceResult;
            let (Some(actor), Some(version), Some(revise)) = (
                env.caller_id.as_deref(), args["expected_version"].as_u64(), args["revise"].as_bool()
            ) else {
                *receipt = MemoryReceipt::Denied;
                return ("MEMORY_LOCKED: missing team coaching decision.".into(), false);
            };
            let scope = MemoryScope::Agent;
            let ttl_days = args["ttl_days"]
                .as_u64()
                .and_then(|days| u16::try_from(days).ok());
            *receipt = match mem
                .commit_coaching_with_ttl(agent_id, actor, version, key, content, revise, ttl_days)
            {
                Err(e) if e.to_string().contains("coaching_cap_reached") => {
                    *receipt = MemoryReceipt::Denied;
                    return ("MEMORY_LOCKED: coaching_cap_reached".into(), false);
                }
                Ok(PreferenceResult::Created(id)) => MemoryReceipt::Saved { id, scope },
                Ok(PreferenceResult::Updated(id)) => MemoryReceipt::Updated { id, scope },
                Ok(PreferenceResult::Unchanged(id)) => MemoryReceipt::Unchanged { id, scope },
                Ok(PreferenceResult::Skipped) => {
                    *receipt = MemoryReceipt::Skipped;
                    return ("MEMORY_LOCKED: Team memory changed during evaluation. No write. Check the latest document.".into(), false);
                }
                _ => return ("memory_save error: team storage unavailable".into(), false),
            };
            if !matches!(receipt, MemoryReceipt::Unchanged { .. }) {
                if let Some(notify) = &env.memory_change_notifier {
                    notify(agent_id);
                }
                if let Some(notify) = &env.state_change_notifier {
                    notify(agent_id, &["memoryFacts", "teamSummary", "memoryDoc"]);
                }
            }
            return (format!("Verified Team Bot memory `{key}` in MEMORY.md."), false);
        }
        MemoryWritePolicy::PersonalOwner => {}
    }
    let scope = match args.get("scope").and_then(|v| v.as_str()) {
        Some("global") => {
            *receipt = MemoryReceipt::Denied;
            return ("MEMORY_LOCKED: global changes require administration".into(),false);
        }
        None if env.caller_id.is_some()=>MemoryScope::User,
        Some("agent") => MemoryScope::Agent,
        Some("user") => MemoryScope::User,
        _ => MemoryScope::Workspace,
    };
    let tier = match args.get("tier").and_then(|v| v.as_str()) {
        Some("profile") => MemoryTier::Profile,
        Some("journal") => MemoryTier::Journal,
        _ => MemoryTier::Log,
    };
    let learned_at_ms = args
        .get("learned_at_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if scope == MemoryScope::User && env.caller_id.is_none() {
        return (
            "memory_save error: user scope requires an authenticated caller".to_string(),
            false,
        );
    }
    let tags: Vec<String> = args
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    if scope == MemoryScope::Agent
        && env.agent_id.is_some()
        && !env.caller_can_manage_agent
        && let Some(reviews) = &env.review_store
    {
        match reviews.create(ea_extensions::ReviewProposal {
            agent_id: env.agent_id.clone().unwrap_or_default(),
            kind: "memory".to_string(),
            key_or_name: key.to_string(),
            summary: format!("Shared memory proposal: {key}"),
            proposed_content: content.to_string(),
            tags: {
                let mut review_tags = tags.clone();
                if !review_tags.iter().any(|t| t == "untrusted_team_memory") {
                    review_tags.push("untrusted_team_memory".to_string());
                }
                review_tags
            },
            proposer_id: env.caller_id.clone(),
            proposer_name: None,
            source_session_id: Some(env.session_id.clone()),
        }) {
            Ok(item) => {
                *receipt = MemoryReceipt::Review;
                if let Some(notify) = &env.state_change_notifier {
                    notify(env.agent_id.as_deref().unwrap_or("*"), &["reviews"]);
                }
                (
                    format!(
                        "Memory proposal `{key}` submitted for Owner/Manager review (review_id={}). It is not active until approved.",
                        item.id
                    ),
                    false,
                )
            }
            Err(e) => (format!("memory_save error: review submission failed: {e}"), false),
        }
    } else {
        match mem.upsert_detailed(
            scope,
            if scope == MemoryScope::User {
                None
            } else {
                Some(&env.memory_workspace_cwd)
            },
            env.agent_id.as_deref(),
            env.caller_id.as_deref(),
            key,
            content,
            tags,
            tier,
            learned_at_ms,
        ) {
            Ok(rec) => {
                *receipt = MemoryReceipt::Saved { id: rec.id.clone(), scope: rec.scope };
                if let Some(agent_id) = env.agent_id.as_deref() {
                    if scope == MemoryScope::Agent {
                        let _ = mem.bump_team_context_summary(agent_id);
                    }
                    if let Some(notify) = &env.memory_change_notifier {
                        notify(agent_id);
                    }
                    if let Some(notify) = &env.state_change_notifier {
                        notify(agent_id, &["memoryFacts", "teamSummary", "memoryDoc"]);
                    }
                    (env.emit)(EventMsg::AgentStateChanged {
                        agent_id: agent_id.to_string(),
                        families: if scope == MemoryScope::Agent {
                            vec!["memoryFacts".to_string(), "teamSummary".to_string()]
                        } else {
                            vec!["memoryFacts".to_string()]
                        },
                        changed_at_ms: ea_protocol::now_ms(),
                    });
                }
                (
                    format!("Saved memory `{}` (scope={:?}).", rec.key, rec.scope),
                    false,
                )
            }
            Err(e) => (format!("memory_save error: {e}"), false),
        }
    }
}

pub(crate) fn execute_memory_search(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let Some(mem) = &env.memory_store else {
        return ("Memory store unavailable.".to_string(), false);
    };
    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let target_agent = env.memory_agent_id.as_deref().or(env.agent_id.as_deref());
    // Do not put the knowledge body in a persisted tool result. Material
    // is supplied separately on the next authorized model call.
    let references = env.caller_id.as_deref().and_then(|viewer|
        mem.knowledge_for_session(&env.session_id,viewer,query).ok()).unwrap_or_default()
        .into_iter().map(|r| serde_json::json!({"entry_id":r["entry_id"],"version":r["version"],"source_ref":r["source_ref"]}))
        .collect::<Vec<_>>();
    match mem.search_for_context_scoped(
        query,
        Some(&env.memory_workspace_cwd),
        target_agent,
        env.caller_id.as_deref(),
        30,
    ) {

        Ok(list) => {
            let strict = !matches!(env.memory_write_policy, MemoryWritePolicy::PersonalOwner);
            let list: Vec<_> = list
                .into_iter()
                .filter(|m| {
                    !strict
                        || (m.scope == MemoryScope::Agent
                            && m.agent_id.as_deref() == target_agent)
                })
                .take(15)
                .collect();
            let mut lines = list.into_iter()
                .map(|m|format!("[{:?}] `{}`: {}",m.scope,m.key,m.content))
                .collect::<Vec<_>>();
            if !references.is_empty() {
                lines.push(serde_json::json!({"knowledge_references":references}).to_string());
            }
            if lines.is_empty() {return ("No matching memories found.".to_string(),false);}
            let out=lines.join("\n");
            (out, false)
        }
        Err(e) => (format!("memory_search error: {e}"), false),
    }
}

pub(crate) async fn execute_scan_oss_vulnerabilities(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    let subpath = args.get("subpath").and_then(|v| v.as_str());
    let offline_only = args
        .get("offline_only")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    match crate::vuln_scan::scan_workspace_oss_vulnerabilities(
        &env.workspace_cwd,
        subpath,
        offline_only,
    )
    .await
    {
        Ok(report) => {
            let text = crate::vuln_scan::format_vuln_report_for_llm(&report);
            (env.emit)(EventMsg::ToolOutputDelta {
                call_id: call.id.clone(),
                stream: "stdout".to_string(),
                chunk: text.chars().take(2000).collect(),
                speaker: env.default_speaker.clone(),
            });
            (text, false)
        }
        Err(e) => (format!("scan_oss_vulnerabilities error: {e}"), false),
    }
}

pub(crate) fn execute_activate_skill(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let pinned_version = args
        .get("version")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty());
    match SkillRegistry::resolve_for_execution(
        &env.data_dir,
        Some(&env.workspace_cwd),
        name,
        env.skill_allowlist.as_deref(),
        env.skill_job_code.as_deref(),
        pinned_version,
    ) {
        Ok(skill) => (
            format!(
                "# Skill: {} ({}@{} · digest={})\n{}\n\n{}",
                skill.name,
                skill.path,
                skill.version.as_deref().unwrap_or("1.0.0"),
                skill.content_digest.as_deref().unwrap_or("none"),
                skill.description,
                skill.instructions
            ),
            false,
        ),
        Err(reason) => (format!("Error: {reason}"), false),
    }
}

pub(crate) fn execute_update_bot_soul(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    if !env.memory_write_policy.allows_soul_or_skill_write() {
        return (
            "SOUL_LOCKED: Only System Administrators or designated Team Bot Managers may modify this bot's SOUL or skills in a 1:1 management session."
                .to_string(),
            false,
        );
    }
    let Some(updater) = &env.soul_updater else {
        return ("SOUL update hook unavailable.".to_string(), false);
    };
    let Some(agent_id) = env.agent_id.clone() else {
        return (
            "update_bot_soul requires a Bot-bound session.".to_string(),
            false,
        );
    };
    let request = SoulUpdateRequest {
        caller_id: env.caller_id.clone().unwrap_or_default(),
        agent_id,
        session_id: env.session_id.clone(),
        title: args.get("title").and_then(|v| v.as_str()).map(str::to_string),
        role: args.get("role").and_then(|v| v.as_str()).map(str::to_string),
        description: args
            .get("description")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        instructions: args
            .get("instructions")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    };
    match updater.update(request) {
        Ok(outcome) => {
            if let Some(notify) = &env.state_change_notifier {
                notify(
                    env.agent_id.as_deref().unwrap_or("*"),
                    &["soulProfile", "soulDoc"],
                );
            }
            (outcome.message, false)
        }
        Err(e) => (format!("update_bot_soul error: {e}"), false),
    }
}

pub(crate) fn execute_save_skill(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    if !env.memory_write_policy.allows_soul_or_skill_write() {
        return (
            "SOUL_LOCKED: Only System Administrators or designated Team Bot Managers may modify this bot's SOUL or skills in a 1:1 management session."
                .to_string(),
            false,
        );
    }
    let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let desc = args
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let inst = args
        .get("instructions")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if env.agent_id.is_some()
        && !env.caller_can_manage_agent
        && let Some(reviews) = &env.review_store
    {
        match reviews.create(ea_extensions::ReviewProposal {
            agent_id: env.agent_id.clone().unwrap_or_default(),
            kind: "skill".to_string(),
            key_or_name: name.to_string(),
            summary: desc.to_string(),
            proposed_content: inst.to_string(),
            tags: Vec::new(),
            proposer_id: env.caller_id.clone(),
            proposer_name: None,
            source_session_id: Some(env.session_id.clone()),
        }) {
            Ok(item) => {
                if let Some(notify) = &env.state_change_notifier {
                    notify(env.agent_id.as_deref().unwrap_or("*"), &["reviews"]);
                }
                (
                    format!(
                        "Skill proposal `{name}` submitted for Owner/Manager review (review_id={}). It is not active until approved.",
                        item.id
                    ),
                    false,
                )
            }
            Err(e) => (format!("save_skill review error: {e}"), false),
        }
    } else {
        match SkillRegistry::save_skill(&env.data_dir, name, desc, inst) {
            Ok(sk) => {
                if let Some(notify) = &env.state_change_notifier {
                    notify(env.agent_id.as_deref().unwrap_or("*"), &["skills"]);
                }
                (
                    format!("Saved reusable skill `{}` at {}", sk.name, sk.path),
                    false,
                )
            }
            Err(e) => (format!("save_skill error: {e}"), false),
        }
    }
}

pub(crate) fn execute_notify_user(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let Some(sink) = &env.notify_sink else {
        return ("Notification sink unavailable.".to_string(), false);
    };
    let title = args
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let body = args
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if title.is_empty() || body.is_empty() {
        return (
            "notify_user error: title and body are required".to_string(),
            false,
        );
    }
    let priority = match args.get("priority").and_then(|v| v.as_str()) {
        Some("success") => "success",
        Some("warning") => "warning",
        Some("urgent") => "urgent",
        _ => "info",
    };
    (sink)(NotifySinkRequest {
        caller_id: env.caller_id.clone().unwrap_or_default(),
        agent_id: env.agent_id.clone(),
        session_id: env.session_id.clone(),
        title: title.chars().take(80).collect(),
        body: body.chars().take(400).collect(),
        priority: priority.to_string(),
    });
    env.explicit_notified
        .store(true, std::sync::atomic::Ordering::Relaxed);
    ("Notification sent to the user.".to_string(), false)
}

pub(crate) fn execute_schedule_routine(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let Some(sched) = &env.scheduler else {
        return ("Routine scheduler unavailable.".to_string(), false);
    };
    let name = args
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Routine")
        .to_string();
    let prompt = args
        .get("prompt")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let mode = match args.get("mode").and_then(|v| v.as_str()) {
        Some("plan") => AgentMode::Plan,
        _ => AgentMode::Execute,
    };
    let trigger = match args
        .get("trigger_kind")
        .and_then(|v| v.as_str())
        .unwrap_or("webhook")
    {
        "cron" => {
            let expr = args
                .get("cron_expr")
                .and_then(|v| v.as_str())
                .unwrap_or("0 * * * *");
            RoutineTrigger::Cron {
                expr: expr.to_string(),
            }
        }
        "interval" => {
            let secs = args
                .get("interval_seconds")
                .and_then(|v| v.as_u64())
                .unwrap_or(3600);
            RoutineTrigger::Interval { seconds: secs }
        }
        "once" => {
            let delay = args
                .get("delay_seconds")
                .and_then(|v| v.as_u64())
                .unwrap_or(600)
                .max(5);
            RoutineTrigger::Once {
                run_at_ms: ea_protocol::now_ms()
                    + i64::try_from(delay * 1000).unwrap_or(600_000),
            }
        }
        _ => RoutineTrigger::Webhook,
    };
    let notify_on_complete = args
        .get("notify_on_complete")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let routine_agent_id = match &env.memory_write_policy {
        MemoryWritePolicy::GroupBoro { group_id, .. } => Some(group_id.clone()),
        _ => env.agent_id.clone(),
    };
    match sched.create_full(
        name,
        env.memory_workspace_cwd.clone(),
        prompt,
        mode,
        trigger,
        true,
        routine_agent_id.clone(),
        env.caller_id.clone(),
        Some(env.session_id.clone()),
        notify_on_complete,
    ) {
        Ok(rec) => {
            if let Some(notify) = &env.state_change_notifier {
                notify(routine_agent_id.as_deref().unwrap_or("*"), &["routines"]);
            }
            (
                format!(
                    "Scheduled routine `{}` (id={}, next_run_ms={:?}, webhook_secret={}).",
                    rec.name, rec.id, rec.next_run_ms, rec.webhook_secret
                ),
                false,
            )
        }
        Err(e) => (format!("schedule_routine error: {e}"), false),
    }
}

pub(crate) fn execute_manage_routine(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let Some(sched) = &env.scheduler else {
        return ("Routine scheduler unavailable.".to_string(), false);
    };
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let target = args
        .get("routine_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if target.is_empty() {
        return (
            "manage_routine error: routine_id is required".to_string(),
            false,
        );
    }
    let routine_agent_id = match &env.memory_write_policy {
        MemoryWritePolicy::GroupBoro { group_id, .. } => Some(group_id.clone()),
        _ => env.agent_id.clone(),
    };
    let candidate = sched
        .list_for_agent(routine_agent_id.as_deref())
        .unwrap_or_default()
        .into_iter()
        .find(|r| r.id == target || r.name == target);
    let Some(routine) = candidate else {
        return (
            format!("manage_routine error: routine `{target}` not found"),
            false,
        );
    };
    let allowed = match (&env.memory_write_policy, routine.created_by.as_deref()) {
        (MemoryWritePolicy::LockedReadOnly, _) => false,
        (MemoryWritePolicy::PersonalOwner, creator) => {
            creator == env.caller_id.as_deref() || env.caller_can_manage_agent
        }
        _ => true,
    };
    if !allowed {
        return (
            "manage_routine denied: you cannot modify this routine".to_string(),
            false,
        );
    }
    let result = match action {
        "pause" => sched
            .set_enabled(&routine.id, false)
            .map(|_| "paused".to_string()),
        "enable" => sched
            .set_enabled(&routine.id, true)
            .map(|_| "enabled".to_string()),
        "delete" => sched.delete(&routine.id).map(|_| "deleted".to_string()),
        _ => {
            return (
                "manage_routine error: action must be pause, enable or delete".to_string(),
                false,
            );
        }
    };
    match result {
        Ok(status) => {
            if let Some(notify) = &env.state_change_notifier {
                notify(routine_agent_id.as_deref().unwrap_or("*"), &["routines"]);
            }
            (format!("Routine `{}` {}.", routine.name, status), false)
        }
        Err(e) => (format!("manage_routine error: {e}"), false),
    }
}

pub(crate) fn execute_list_routines(env: &ToolExecEnv) -> (String, bool) {
    let Some(sched) = &env.scheduler else {
        return ("Routine scheduler unavailable.".to_string(), false);
    };
    let routine_agent_id = match &env.memory_write_policy {
        MemoryWritePolicy::GroupBoro { group_id, .. } => Some(group_id.clone()),
        _ => env.agent_id.clone(),
    };
    let items = if let Some(aid) = routine_agent_id.as_deref() {
        sched.list_for_agent(Some(aid))
    } else {
        sched.list_for_agent(None).map(|all| {
            all.into_iter()
                .filter(|r| {
                    r.agent_id.is_none() && r.created_by.as_deref() == env.caller_id.as_deref()
                })
                .collect()
        })
    };
    match items {
        Ok(items) if items.is_empty() => ("No routines configured.".to_string(), false),
        Ok(items) => {
            let lines = items
                .into_iter()
                .map(|r| {
                    format!(
                        "- {} [{}]: trigger={:?}, enabled={}, last_status={:?}",
                        r.id, r.name, r.trigger, r.enabled, r.last_status
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            (lines, false)
        }
        Err(e) => (format!("list_routines error: {e}"), false),
    }
}

async fn run_subagent(
    env: &ToolExecEnv,
    role: &str,
    prompt: &str,
    isolation: &str,
) -> (String, bool) {
    let sub_id = format!("sub_{}", Uuid::new_v4().simple());
    (env.emit)(EventMsg::SubagentUpdate {
        subagent_id: sub_id.clone(),
        role: role.to_string(),
        status: "running".to_string(),
        summary: None,
    });

    let failed = |message: String| {
        (env.emit)(EventMsg::SubagentUpdate {
            subagent_id: sub_id.clone(),
            role: role.to_string(),
            status: "failed".to_string(),
            summary: Some(message.chars().take(240).collect()),
        });
        (message, true)
    };
    let use_worktree = isolation == "worktree" && env.mode == AgentMode::Execute;
    let guard_opt = if use_worktree {
        if !env.workspace_cwd.join(".git").exists() {
            return failed("subagent worktree isolation failed: no Git checkout; refusing unisolated write access".into());
        }
        match WorktreeGuard::create(&env.workspace_cwd, &env.data_dir) {
            Ok(guard) => Some(guard),
            Err(err) => {
                return failed(format!(
                    "subagent worktree isolation failed: {err}; refusing unisolated write access"
                ));
            }
        }
    } else {
        None
    };
    let sub_cwd: PathBuf = guard_opt
        .as_ref()
        .map(|g| g.path.clone())
        .unwrap_or_else(|| env.workspace_cwd.clone());

    let tools: Vec<_> = static_tool_definitions()
        .into_iter()
        .filter(|t| {
            if use_worktree {
                t.name != "spawn_subagent" && t.name != "run_shell"
            } else {
                matches!(t.name.as_str(), "read_file" | "list_dir" | "search_files")
            }
        })
        .collect();

    let mut msgs = vec![
        LlmMessage::System {
            content: format!(
                "{STATIC_SYSTEM_PROMPT}\nYou are subagent `{role}`. Stay concise and return only verified findings."
            ),
        },
        LlmMessage::user(format!(
            "Subagent workspace: {}\nTask: {prompt}",
            sub_cwd.display()
        )),
    ];

    let mut final_text = String::new();
    let mut inference_failed = false;
    for _step in 0..8 {
        let (tx, _rx) = mpsc::unbounded_channel();
        let resp = match env
            .llm
            .metered(ea_llm::Purpose::Subagent, &env.provider, &msgs, &tools, tx, env.cancel.clone())
            .await {
                Ok(resp)=>resp,
                Err(error) => { final_text = error.to_string(); inference_failed = true; break; }
            };
        let calls = resp.tool_calls.clone();
        msgs.push(LlmMessage::Assistant {
            content: resp.content.clone(),
            reasoning_content: resp.reasoning_content,
            tool_calls: calls.clone(),
        });
        if calls.is_empty() {
            final_text = resp.content;
            break;
        }
        for c in calls {
            let out = run_subagent_tool(&sub_cwd, use_worktree, &c);
            msgs.push(LlmMessage::Tool {
                tool_call_id: c.id,
                name: c.name,
                content: out,
            });
        }
    }

    if final_text.is_empty() {
        final_text = "Subagent finished without a final text summary.".to_string();
    }

    if let Some(guard) = guard_opt {
        let patch = format!("subagent_patches/{sub_id}.patch");
        match guard.archive_patch(&env.data_dir.join(&patch)) {
            Ok(true) => final_text.push_str(&format!("\nCandidate patch: {patch}")),
            Ok(false) => {}
            Err(err) => return failed(format!("Cannot archive candidate patch: {err}")),
        }
    }
    if inference_failed {
        return failed(final_text);
    }
    (env.emit)(EventMsg::SubagentUpdate {
        subagent_id: sub_id,
        role: role.to_string(),
        status: "completed".to_string(),
        summary: Some(final_text.chars().take(240).collect()),
    });

    (final_text, false)
}

fn run_subagent_tool(cwd: &Path, allow_write: bool, call: &ToolCallSpec) -> String {
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
    match call.name.as_str() {
        "read_file" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            ea_workspace::fs_tools::read_file_lines(cwd, path, None, None)
                .unwrap_or_else(|e| format!("error: {e}"))
        }
        "list_dir" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            ea_workspace::fs_tools::list_dir_tree(cwd, path, 100)
                .unwrap_or_else(|e| format!("error: {e}"))
        }
        "search_files" => {
            let pat = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
            ea_workspace::fs_tools::search_files(cwd, pat, None, 50)
                .unwrap_or_else(|e| format!("error: {e}"))
        }
        "apply_patch" if allow_write => {
            let patch = args.get("patch").and_then(|v| v.as_str()).unwrap_or("");
            match ea_workspace::patch::apply_patch(cwd, patch) {
                Ok(diffs) => format!("Worktree patched {} files.", diffs.len()),
                Err(e) => format!("patch error: {e}"),
            }
        }
        other => format!("Tool `{other}` not allowed in subagent"),
    }
}
