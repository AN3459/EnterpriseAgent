use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
use ea_extensions::{HookEvent, HookManager, HookOutcome, MemoryStore, SkillRegistry};
use ea_llm::{LlmClient, LlmImageRef, LlmMessage, ToolCallSpec};
use ea_mcp::McpHub;
use ea_policy::{PolicyVerdict, SentinelPolicy, normalize_shell_key};
use ea_protocol::{
    AgentMode, ApprovalCategory, DecisionKind, EventMsg, McpInheritance, MemoryScope, MemoryTier,
    MemoryWritePolicy,
    MessageAuthor, ProviderConfig, RoutineTrigger, SecurityPreset,
};
use ea_sandbox::ShellExecRequest;
use ea_sandbox::git_relay::{GitPushApproval, GitRelayConfig};
use ea_sandbox::run_sandboxed_shell_with_git;
use ea_sandbox::egress::EgressProxyBridge;
use ea_scheduler::RoutineScheduler;
use ea_workspace::checkpoint::WorktreeGuard;
use regex::Regex;
use serde_json::{Value, json};
use tokio::sync::{RwLock, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::bot_router::{
    BotBusyPolicy, BotPromptMode, BotRouter, BotSendPromptRequest,
};
use crate::context::{STATIC_SYSTEM_PROMPT, static_tool_definitions};
use crate::pty_manager::PtySessionManager;
use crate::repo_ledger::RepoTaskLedger;

/// Spill threshold for `use_tool` MCP outputs exceeding 20 KiB.
pub const MCP_OUTPUT_SPILL_BYTES: usize = 20 * 1024;

pub type EmitFn = Arc<dyn Fn(EventMsg) + Send + Sync>;
pub type ApprovalWaiterFn = Arc<
    dyn Fn(String, ApprovalCategory, String, String, String) -> oneshot::Receiver<DecisionKind>
        + Send
        + Sync,
>;

#[derive(Debug, Clone, Default)]
pub struct SoulUpdateRequest {
    pub caller_id: String,
    pub agent_id: String,
    pub session_id: String,
    pub title: Option<String>,
    pub role: Option<String>,
    pub description: Option<String>,
    pub instructions: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SoulUpdateOutcome {
    pub applied: bool,
    pub queued_for_review: bool,
    pub message: String,
}

/// Gateway-backed SOUL mutation hook so the core tool executor does not depend on the AgentStore.
pub trait SoulUpdater: Send + Sync {
    fn update(&self, request: SoulUpdateRequest) -> Result<SoulUpdateOutcome, String>;
}

#[derive(Debug, Clone)]
pub struct NotifySinkRequest {
    pub caller_id: String,
    pub agent_id: Option<String>,
    pub session_id: String,
    pub title: String,
    pub body: String,
    pub priority: String,
}

pub type NotificationSinkFn = Arc<dyn Fn(NotifySinkRequest) + Send + Sync>;

/// Canonical state invalidation callback shared by core tools and gateway.
pub type StateChangeNotifierFn = Arc<dyn Fn(&str, &[&str]) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct ApprovalNotice {
    pub session_id: String,
    pub agent_id: Option<String>,
    pub requester_id: Option<String>,
    pub approval_id: String,
    pub category: ApprovalCategory,
    pub title: String,
    pub detail: String,
}

pub type ApprovalNotifyFn = Arc<dyn Fn(ApprovalNotice) + Send + Sync>;

pub struct ToolExecEnv {
    pub session_id: String,
    pub turn_id: String,
    pub agent_id: Option<String>,
    pub caller_id: Option<String>,
    pub default_speaker: Option<MessageAuthor>,
    pub is_group_session: bool,
    pub is_team_bot: bool,
    pub is_isolated_worktree: bool,
    pub workspace_cwd: PathBuf,
    /// Anchor directory for shared Workspace Memory and scheduled routines (`source_repo_cwd` for worktrees).
    pub memory_workspace_cwd: PathBuf,
    pub data_dir: PathBuf,
    /// Session-scoped read-only roots (attachments, spilled MCP output, parent group attachments).
    pub extra_read_roots: Vec<PathBuf>,
    pub mode: AgentMode,
    pub policy: Arc<SentinelPolicy>,
    pub egress: Option<Arc<EgressProxyBridge>>,
    pub allow_private_egress_ips: bool,
    pub mcp_hub: Option<Arc<McpHub>>,
    pub mcp_inheritance: McpInheritance,
    pub pty_manager: Arc<PtySessionManager>,
    pub bot_router: Option<Arc<dyn BotRouter>>,
    pub repo_ledger: Option<Arc<RepoTaskLedger>>,
    pub read_file_hashes: Arc<DashMap<PathBuf, u64>>,
    pub memory_store: Option<Arc<MemoryStore>>,
    pub review_store: Option<Arc<ea_extensions::TeamReviewStore>>,
    pub caller_can_manage_agent: bool,
    pub soul_updater: Option<Arc<dyn SoulUpdater>>,
    pub notify_sink: Option<NotificationSinkFn>,
    pub explicit_notified: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub memory_agent_id: Option<String>,
    pub memory_write_policy: crate::tools::MemoryWritePolicy,
    pub memory_change_notifier: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    pub state_change_notifier: Option<StateChangeNotifierFn>,
    pub hooks: Option<Arc<HookManager>>,
    pub scheduler: Option<Arc<RoutineScheduler>>,
    pub llm: Arc<dyn LlmClient>,
    pub provider: ProviderConfig,
    pub emit: EmitFn,
    pub request_approval: ApprovalWaiterFn,
    pub cancel: CancellationToken,
}

pub fn is_mutating_tool(name: &str) -> bool {
    matches!(
        name,
        "edit_file"
            | "apply_patch"
            | "office_edit"
            | "deliver_file"
            | "run_shell"
            | "pty_exec_or_open"
            | "pty_send_input"
            | "pty_kill"
            | "memory_save"
            | "update_bot_soul"
            | "save_skill"
            | "schedule_routine"
            | "manage_routine"
            | "memory_delete"
    )
}

pub fn summarize_args(args: &Value) -> String {
    if let Some(cmd) = args.get("command").and_then(|v| v.as_str()) {
        return cmd.chars().take(120).collect();
    }
    if let Some(u) = args.get("url").and_then(|v| v.as_str()) {
        return u.chars().take(120).collect();
    }
    if let Some(k) = args.get("key").and_then(|v| v.as_str()) {
        return format!("key={k}");
    }
    if let Some(q) = args.get("query").and_then(|v| v.as_str()) {
        return format!("query={q}");
    }
    if let Some(n) = args.get("name").and_then(|v| v.as_str()) {
        return n.to_string();
    }
    if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
        return p.to_string();
    }
    if let Some(pat) = args.get("pattern").and_then(|v| v.as_str()) {
        return format!("pattern={pat}");
    }
    if let Some(role) = args.get("role").and_then(|v| v.as_str()) {
        return format!("subagent:{role}");
    }
    if args.get("patch").is_some() {
        return "multi-file patch".to_string();
    }
    String::new()
}

pub struct ToolExecOutcome {
    pub call: ToolCallSpec,
    pub output: String,
    pub modified_files: bool,
    pub images: Vec<LlmImageRef>,
}

pub async fn execute_tool_batch(
    env: Arc<ToolExecEnv>,
    calls: Vec<ToolCallSpec>,
) -> Vec<ToolExecOutcome> {
    let gate = Arc::new(RwLock::new(()));
    let futs = calls.into_iter().map(|call| {
        let env = env.clone();
        let gate = gate.clone();
        async move {
            let mutating = is_mutating_tool(&call.name);
            let _read_guard;
            let _write_guard;
            if mutating {
                _write_guard = gate.write().await;
            } else {
                _read_guard = gate.read().await;
            }
            let mut images = Vec::new();
            let (output, modified_files) = execute_single_tool_with_images(&env, &call, &mut images).await;
            ToolExecOutcome { call, output, modified_files, images }
        }
    });

    futures::future::join_all(futs).await
}

#[cfg(test)]
async fn execute_single_tool(env: &ToolExecEnv, call: &ToolCallSpec) -> (String, bool) {
    execute_single_tool_with_images(env, call, &mut Vec::new()).await
}

async fn execute_single_tool_with_images(
    env: &ToolExecEnv, call: &ToolCallSpec, images: &mut Vec<LlmImageRef>,
) -> (String, bool) {
    let args: Value = match serde_json::from_str(&call.arguments) {
        Ok(v) => v,
        Err(e) => return (format!("Invalid JSON arguments for `{}`: {e}", call.name), false),
    };

    let mutating = is_mutating_tool(&call.name);
    (env.emit)(EventMsg::ToolCallStarted {
        call_id: call.id.clone(),
        tool_name: call.name.clone(),
        args_summary: summarize_args(&args),
        is_mutating: mutating,
        speaker: env.default_speaker.clone(),
    });

    if env.mode == AgentMode::Plan && mutating {
        let msg = format!(
            "BLOCKED: Session is in read-only Plan Mode (`{}` is disabled). Inspect files read-only or instruct the user to switch to Execute Mode.",
            call.name
        );
        (env.emit)(EventMsg::ToolOutputDelta {
            call_id: call.id.clone(),
            stream: "stderr".to_string(),
            chunk: msg.clone(),
            speaker: env.default_speaker.clone(),
        });
        return (msg, false);
    }

    #[cfg(windows)]
    if matches!(
        call.name.as_str(),
        "pty_exec_or_open" | "pty_send_input" | "pty_snapshot" | "pty_kill"
    ) {
        return (crate::pty_manager::WINDOWS_PTY_UNAVAILABLE.into(), false);
    }

    if let Some(hooks) = &env.hooks {
        let payload = json!({
            "event": "pre_tool_use",
            "session_id": env.session_id,
            "tool_name": call.name,
            "arguments": args,
        });
        if let HookOutcome::Block { reason } = hooks
            .run_event_hooks(
                HookEvent::PreToolUse,
                Some(&call.name),
                &payload,
                &env.workspace_cwd,
            )
            .await
        {
            let msg = format!("BLOCKED by PreToolUse hook: {reason}");
            (env.emit)(EventMsg::ToolOutputDelta {
                call_id: call.id.clone(),
                stream: "stderr".to_string(),
                chunk: msg.clone(),
                speaker: env.default_speaker.clone(),
            });
            return (msg, false);
        }
    }

    let (result_text, modified) = if call.name == "office_render_preview" {
        match render_office_preview(env, &args).await {
            Ok((report, frames)) => { *images = frames; (report.to_string(), false) }
            Err(error) => (format!("Office preview failed: {error}"), false),
        }
    } else {
        execute_tool_dispatch(env, call, &args).await
    };

    if let Some(hooks) = &env.hooks {
        let payload = json!({
            "event": "post_tool_use",
            "session_id": env.session_id,
            "tool_name": call.name,
            "modified": modified,
            "output_preview": result_text.chars().take(500).collect::<String>(),
        });
        let _ = hooks
            .run_event_hooks(
                HookEvent::PostToolUse,
                Some(&call.name),
                &payload,
                &env.workspace_cwd,
            )
            .await;
    }

    (result_text, modified)
}

async fn execute_tool_dispatch(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    match call.name.as_str() {
        "office_inspect" => {
            let result = async {
                let path = office_read_path(env,args)?;
                let args = args.clone();
                let full = path.clone();
                let (report,hash) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                    let report = crate::office::inspect(&full,&args)?;
                    let hash = std::fs::read(&full).ok().map(|bytes| content_blake3_u64(&bytes));
                    Ok((report,hash))
                }).await??;
                if let Some(hash) = hash { env.read_file_hashes.insert(path,hash); }
                Ok::<_,anyhow::Error>(report)
            }.await;
            (result.map(|json|json.to_string()).unwrap_or_else(|e|format!("Office inspection failed: {e}")),false)
        }
        "office_edit" => match edit_office(env, &call.id, args).await {
            Ok(path) => (json!({"path":path,"modified":true}).to_string(),true),
            Err(e) => (format!("Office edit failed: {e}"),false),
        },
        "deliver_file" => {
            let result = async {
                let raw = args["path"].as_str().ok_or_else(||anyhow::anyhow!("Provide a workspace path"))?;
                let path = ea_workspace::resolve_workspace_path(&env.workspace_cwd,raw,false)?;
                let name = path.file_name().and_then(|n|n.to_str()).ok_or_else(||anyhow::anyhow!("Invalid filename"))?.to_owned();
                let data = env.data_dir.clone();
                let sid = env.session_id.clone();
                let attachment = tokio::task::spawn_blocking(move ||crate::attachments::store_file(&data,&sid,&path,&name,None)).await??;
                let label = args["label"].as_str().map(str::trim).filter(|s|!s.is_empty()).map(|s|s.chars().take(160).collect::<String>());
                (env.emit)(EventMsg::AssistantAttachmentDelivered {
                    attachment: attachment.clone(), label, speaker:env.default_speaker.clone(),
                });
                Ok::<_,anyhow::Error>(json!({"attachment_id":attachment.attachment_id,"filename":attachment.filename}))
            }.await;
            (result.map(|json|json.to_string()).unwrap_or_else(|e|format!("File delivery failed: {e}")),false)
        }
        "read_file" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let start = args.get("start_line").and_then(|v| v.as_u64()).map(|n| n as usize);
            let end = args.get("end_line").and_then(|v| v.as_u64()).map(|n| n as usize);
            match ea_workspace::fs_tools::read_file_lines_with_roots(
                &env.workspace_cwd,
                &env.extra_read_roots,
                path,
                start,
                end,
            ) {
                Ok(text) => {
                    if let Ok(full) = ea_workspace::resolve_readable_path(
                        &env.workspace_cwd,
                        &env.extra_read_roots,
                        path,
                    ) && let Ok(bytes) = std::fs::read(&full)
                    {
                        env.read_file_hashes
                            .insert(full, content_blake3_u64(&bytes));
                    }
                    (text, false)
                }
                Err(e) => (format!("read_file error: {e}"), false),
            }
        }
        "list_dir" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            match ea_workspace::fs_tools::list_dir_tree(&env.workspace_cwd, path, 200) {
                Ok(text) => {
                    (env.emit)(EventMsg::ToolOutputDelta {
                        call_id: call.id.clone(),
                        stream: "stdout".to_string(),
                        chunk: text.chars().take(1500).collect(),
                        speaker: env.default_speaker.clone(),
                    });
                    (text, false)
                }
                Err(e) => (format!("list_dir error: {e}"), false),
            }
        }
        "search_files" => {
            let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
            let subpath = args.get("subpath").and_then(|v| v.as_str());
            match ea_workspace::fs_tools::search_files(&env.workspace_cwd, pattern, subpath, 100) {
                Ok(text) => (text, false),
                Err(e) => (format!("search_files error: {e}"), false),
            }
        }
        "edit_file" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let old_str = args.get("old_str").and_then(|v| v.as_str()).unwrap_or("");
            let new_str = args.get("new_str").and_then(|v| v.as_str()).unwrap_or("");

            // Approval NEVER holds RawDirWriteLock (Core Iron Law #3).
            if let Some(deny_msg) = ensure_write_permitted(env, &call.id, path).await {
                return (deny_msg, false);
            }

            let _raw_guard = acquire_raw_dir_guard(env).await;
            if let Ok(full) = ea_workspace::resolve_workspace_path(&env.workspace_cwd, path, true)
                && let Some(conflict_msg) = check_optimistic_hash(env, &full)
            {
                return (conflict_msg, false);
            }

            match ea_workspace::fs_tools::edit_file_exact(&env.workspace_cwd, path, old_str, new_str) {
                Ok((rel, diff)) => {
                    refresh_hash_for_rel(env, &rel);
                    drop(_raw_guard);
                    (env.emit)(EventMsg::FileDiffApplied {
                        call_id: call.id.clone(),
                        path: rel.clone(),
                        unified_diff: diff,
                        speaker: env.default_speaker.clone(),
                    });
                    record_touched_and_emit_overlap(env, std::slice::from_ref(&rel));
                    (format!("Updated {rel} successfully."), true)
                }
                Err(e) => (format!("edit_file error: {e}"), false),
            }
        }
        "apply_patch" => {
            let patch = args.get("patch").and_then(|v| v.as_str()).unwrap_or("");
            // Approval NEVER holds RawDirWriteLock (Core Iron Law #3).
            if let Some(deny_msg) = ensure_write_permitted(env, &call.id, "apply_patch").await {
                return (deny_msg, false);
            }

            let _raw_guard = acquire_raw_dir_guard(env).await;
            if let Ok(targets) = ea_workspace::patch::patch_modified_paths(&env.workspace_cwd, patch) {
                for target in &targets {
                    if let Some(conflict_msg) = check_optimistic_hash(env, target) {
                        return (conflict_msg, false);
                    }
                }
            }

            match ea_workspace::patch::apply_patch(&env.workspace_cwd, patch) {
                Ok(diffs) => {
                    let mut summary = Vec::new();
                    for d in &diffs {
                        refresh_hash_for_rel(env, &d.path);
                        summary.push(d.path.clone());
                    }
                    drop(_raw_guard);
                    for d in diffs {
                        (env.emit)(EventMsg::FileDiffApplied {
                            call_id: call.id.clone(),
                            path: d.path,
                            unified_diff: d.unified_diff,
                            speaker: env.default_speaker.clone(),
                        });
                    }
                    record_touched_and_emit_overlap(env, &summary);
                    (format!("Applied patch to: {}", summary.join(", ")), true)
                }
                Err(e) => (format!("apply_patch failed: {e}"), false),
            }
        }
        "run_shell" => {
            let command = args.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
            if command.is_empty() {
                return ("run_shell error: empty command".to_string(), false);
            }

            match env.policy.evaluate_shell(&env.session_id, command) {
                PolicyVerdict::Allow => {}
                PolicyVerdict::Deny { reason } => {
                    let msg = format!("DENIED by Sentinel Policy: {reason}");
                    (env.emit)(EventMsg::ToolOutputDelta {
                        call_id: call.id.clone(),
                        stream: "stderr".to_string(),
                        chunk: msg.clone(),
                        speaker: env.default_speaker.clone(),
                    });
                    return (msg, false);
                }
                PolicyVerdict::Ask { reason } => {
                    let approval_id = format!("apr_{}", Uuid::new_v4());
                    let rx = (env.request_approval)(
                        approval_id.clone(),
                        ApprovalCategory::ShellCommand,
                        "Approve sandboxed shell command".to_string(),
                        reason,
                        command.to_string(),
                    );
                    let decision = tokio::select! {
                        res = rx => res.unwrap_or(DecisionKind::Deny { reason: Some("approval channel closed".into()) }),
                        _ = env.cancel.cancelled() => DecisionKind::Deny { reason: Some("turn interrupted".into()) },
                    };
                    match decision {
                        DecisionKind::ApproveOnce => {
                            env.policy.log_human_decision(&env.session_id, "shell", command, "approve_once");
                        }
                        DecisionKind::AllowForSession => {
                            if env.is_group_session {
                                env.policy.log_human_decision(&env.session_id, "shell", command, "deny_group_standing_grant");
                                return ("Standing session grant is disabled inside group-chat rooms; only ApproveOnce is permitted.".to_string(), false);
                            }
                            env.policy.grant_session_shell(&normalize_shell_key(command));
                            env.policy.log_human_decision(&env.session_id, "shell", command, "allow_session");
                        }
                        DecisionKind::Deny { reason } => {
                            let r = reason.unwrap_or_else(|| "denied by operator".to_string());
                            env.policy.log_human_decision(&env.session_id, "shell", command, "deny");
                            let msg = format!("Shell command rejected by user: {r}");
                            (env.emit)(EventMsg::ToolOutputDelta {
                                call_id: call.id.clone(),
                                stream: "stderr".to_string(),
                                chunk: msg.clone(),
                                speaker: env.default_speaker.clone(),
                            });
                            return (msg, false);
                        }
                    }
                }
            }

            let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<(String, String)>();
            let emit_clone = env.emit.clone();
            let cid = call.id.clone();
            let spk = env.default_speaker.clone();
            let pump = tokio::spawn(async move {
                while let Some((stream, chunk)) = ui_rx.recv().await {
                    (emit_clone)(EventMsg::ToolOutputDelta {
                        call_id: cid.clone(),
                        stream,
                        chunk,
                        speaker: spk.clone(),
                    });
                }
            });

            let _raw_guard = acquire_raw_dir_guard(env).await;
            let req = ShellExecRequest {
                call_id: call.id.clone(),
                command: command.to_string(),
                workspace_cwd: env.workspace_cwd.clone(),
                data_dir: env.data_dir.clone(),
                extra_read_dirs: env.extra_read_roots.clone(),
                timeout: Duration::from_secs(120),
            };
            let git = git_relay_config(env);
            let res = run_sandboxed_shell_with_git(req, env.egress.as_deref(), Some(ui_tx), env.cancel.clone(), git).await;
            drop(_raw_guard);
            let _ = pump.await;

            match res {
                Ok(r) => (r.llm_output, true),
                Err(e) => (format!("run_shell sandbox failure: {e}"), false),
            }
        }
        "spawn_subagent" => {
            let role = args.get("role").and_then(|v| v.as_str()).unwrap_or("Worker");
            let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
            let isolation = args.get("isolation").and_then(|v| v.as_str()).unwrap_or("readonly");
            run_subagent(env, role, prompt, isolation).await
        }
        "web_fetch" => {
            let url_str = args.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
            let max_chars = args
                .get("max_chars")
                .and_then(|v| v.as_u64())
                .unwrap_or(12_000) as usize;
            let text = execute_web_fetch(env, &call.id, url_str, max_chars).await;
            (text, false)
        }
        "memory_delete" => {
            let Some(mem) = &env.memory_store else {
                return ("Memory store unavailable.".to_string(), false);
            };
            let target = args.get("key_or_id").and_then(|v| v.as_str()).unwrap_or("").trim();
            if target.is_empty() {
                return ("memory_delete error: key_or_id is required".to_string(), false);
            }
            let scope_agent = match &env.memory_write_policy {
                MemoryWritePolicy::LockedReadOnly => {
                    return ("MEMORY_LOCKED: This Team Bot's memory is strictly read-only in non-admin and group conversations.".to_string(), false);
                }
                MemoryWritePolicy::GroupBoro { scope_agent_id, .. } => Some(scope_agent_id.clone()),
                MemoryWritePolicy::TeamBotAdminCoaching { agent_id } => Some(agent_id.clone()),
                MemoryWritePolicy::PersonalOwner => env.memory_agent_id.clone().or_else(|| env.agent_id.clone()),
            };
            let Some(scope_agent) = scope_agent else {
                return ("memory_delete error: no memory scope for this session".to_string(), false);
            };
            let records = mem.list_agent_scoped_only(&scope_agent, 500).unwrap_or_default();
            let Some(record) = records.into_iter().find(|r| r.id == target || r.key == target) else {
                return (format!("memory_delete error: memory `{target}` not found"), false);
            };
            match mem.delete(&record.id) {
                Ok(true) => {
                    let prose = mem.render_deterministic_summary(&scope_agent).unwrap_or_default();
                    let _ = mem.upsert_team_context_summary(&scope_agent, &prose, &env.provider.model);
                    if let Some(notify) = &env.state_change_notifier {
                        notify(env.agent_id.as_deref().unwrap_or("*"), &["memoryFacts", "teamSummary", "memoryDoc"]);
                    }
                    (format!("Deleted memory `{}`.", record.key), false)
                }
                Ok(false) => (format!("memory_delete error: memory `{target}` not found"), false),
                Err(e) => (format!("memory_delete error: {e}"), false),
            }
        }
        "memory_save" => {
            let Some(mem) = &env.memory_store else {
                return ("Memory store unavailable.".to_string(), false);
            };
            let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("").trim();
            let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("").trim();
            if key.is_empty() || content.is_empty() {
                return ("memory_save error: key and content are required".to_string(), false);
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
                    return (
                        "MEMORY_LOCKED: This Team Bot's memory is strictly read-only in non-admin and group conversations. Only System Administrators or designated Team Bot Managers can record memories or rules for this bot in 1:1 coaching chats. Continue assisting the user normally without saving memory.".to_string(),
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
                        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(ToString::to_string)).collect())
                        .unwrap_or_default();
                    let learned_at_ms = args.get("learned_at_ms").and_then(|v| v.as_i64()).unwrap_or(0);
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
                            let prose = mem.render_deterministic_summary(scope_agent_id).unwrap_or_default();
                            let _ = mem.upsert_team_context_summary(scope_agent_id, &prose, &env.provider.model);
                            if let Some(notify) = &env.memory_change_notifier {
                                notify(group_id);
                            }
                            if let Some(notify) = &env.state_change_notifier {
                                notify(env.agent_id.as_deref().unwrap_or("*"), &["memoryFacts", "teamSummary", "memoryDoc"]);
                            }
                            (format!("Saved group memory `{}` for group `{}`.", rec.key, group_id), false)
                        }
                        Err(e) => (format!("memory_save error: {e}"), false),
                    };
                }
                MemoryWritePolicy::TeamBotAdminCoaching { agent_id } => {
                    let tier = match args.get("tier").and_then(|v| v.as_str()) {
                        Some("profile") => MemoryTier::Profile,
                        Some("journal") => MemoryTier::Journal,
                        _ => MemoryTier::Log,
                    };
                    let tags: Vec<String> = args
                        .get("tags")
                        .and_then(|v| v.as_array())
                        .map(|arr| arr.iter().filter_map(|x| x.as_str().map(ToString::to_string)).collect())
                        .unwrap_or_default();
                    let learned_at_ms = args.get("learned_at_ms").and_then(|v| v.as_i64()).unwrap_or(0);
                    let saved = mem.upsert_detailed(
                        MemoryScope::Agent,
                        None,
                        Some(agent_id.as_str()),
                        env.caller_id.as_deref(),
                        key,
                        content,
                        tags,
                        tier,
                        learned_at_ms,
                    );
                    return match saved {
                        Ok(rec) => {
                            let prose = mem.render_deterministic_summary(agent_id).unwrap_or_default();
                            let _ = mem.upsert_team_context_summary(agent_id, &prose, &env.provider.model);
                            if let Some(notify) = &env.memory_change_notifier {
                                notify(agent_id);
                            }
                            if let Some(notify) = &env.state_change_notifier {
                                notify(env.agent_id.as_deref().unwrap_or("*"), &["memoryFacts", "teamSummary", "memoryDoc"]);
                            }
                            (format!("Saved authoritative Team Bot memory `{}`.", rec.key), false)
                        }
                        Err(e) => (format!("memory_save error: {e}"), false),
                    };
                }
                MemoryWritePolicy::PersonalOwner => {}
            }
            let scope = match args.get("scope").and_then(|v| v.as_str()) {
                Some("global") => MemoryScope::Global,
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
                    Err(e) => (format!("memory_save review error: {e}"), false),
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
                        (format!("Saved memory `{}` (scope={:?}).", rec.key, rec.scope), false)
                    }
                    Err(e) => (format!("memory_save error: {e}"), false),
                }
            }
        }
        "memory_search" => {
            let Some(mem) = &env.memory_store else {
                return ("Memory store unavailable.".to_string(), false);
            };
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let target_agent = env.memory_agent_id.as_deref().or(env.agent_id.as_deref());
            match mem.search_for_context_scoped(
                query,
                Some(&env.memory_workspace_cwd),
                target_agent,
                env.caller_id.as_deref(),
                30,
            ) {
                Ok(list) if list.is_empty() => ("No matching memories found.".to_string(), false),
                Ok(list) => {
                    let strict = !matches!(
                        env.memory_write_policy,
                        MemoryWritePolicy::PersonalOwner
                    );
                    let list: Vec<_> = list
                        .into_iter()
                        .filter(|m| {
                            !strict
                                || (m.scope == MemoryScope::Agent
                                    && m.agent_id.as_deref() == target_agent)
                        })
                        .take(15)
                        .collect();
                    if list.is_empty() {
                        return ("No matching memories found.".to_string(), false);
                    }
                    let out = list
                        .into_iter()
                        .map(|m| format!("[{:?}] `{}`: {}", m.scope, m.key, m.content))
                        .collect::<Vec<_>>()
                        .join("\n");
                    (out, false)
                }
                Err(e) => (format!("memory_search error: {e}"), false),
            }
        }
        "scan_oss_vulnerabilities" => {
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
        "activate_skill" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            match SkillRegistry::get_skill(&env.data_dir, Some(&env.workspace_cwd), name) {
                Some(skill) => (
                    format!(
                        "# Skill: {} ({})\n{}\n\n{}",
                        skill.name, skill.path, skill.description, skill.instructions
                    ),
                    false,
                ),
                None => (format!("Skill not found: {name}"), false),
            }
        }
        "update_bot_soul" => {
            if !env.memory_write_policy.allows_soul_or_skill_write() {
                return (
                    "SOUL_LOCKED: Only System Administrators or designated Team Bot Managers may modify this bot's SOUL or skills in a 1:1 management session.".to_string(),
                    false,
                );
            }
            let Some(updater) = &env.soul_updater else {
                return ("SOUL update hook unavailable.".to_string(), false);
            };
            let Some(agent_id) = env.agent_id.clone() else {
                return ("update_bot_soul requires a Bot-bound session.".to_string(), false);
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
                        notify(env.agent_id.as_deref().unwrap_or("*"), &["soulProfile", "soulDoc"]);
                    }
                    (outcome.message, false)
                }
                Err(e) => (format!("update_bot_soul error: {e}"), false),
            }
        }
        "save_skill" => {
            if !env.memory_write_policy.allows_soul_or_skill_write() {
                return (
                    "SOUL_LOCKED: Only System Administrators or designated Team Bot Managers may modify this bot's SOUL or skills in a 1:1 management session.".to_string(),
                    false,
                );
            }
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let desc = args.get("description").and_then(|v| v.as_str()).unwrap_or("");
            let inst = args.get("instructions").and_then(|v| v.as_str()).unwrap_or("");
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
                        (format!("Saved reusable skill `{}` at {}", sk.name, sk.path), false)
                    }
                    Err(e) => (format!("save_skill error: {e}"), false),
                }
            }
        }
        "notify_user" => {
            let Some(sink) = &env.notify_sink else {
                return ("Notification sink unavailable.".to_string(), false);
            };
            let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("").trim();
            let body = args.get("body").and_then(|v| v.as_str()).unwrap_or("").trim();
            if title.is_empty() || body.is_empty() {
                return ("notify_user error: title and body are required".to_string(), false);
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
            env.explicit_notified.store(true, std::sync::atomic::Ordering::Relaxed);
            ("Notification sent to the user.".to_string(), false)
        }
        "schedule_routine" => {
            let Some(sched) = &env.scheduler else {
                return ("Routine scheduler unavailable.".to_string(), false);
            };
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("Routine").to_string();
            let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let mode = match args.get("mode").and_then(|v| v.as_str()) {
                Some("plan") => AgentMode::Plan,
                _ => AgentMode::Execute,
            };
            let trigger = match args.get("trigger_kind").and_then(|v| v.as_str()).unwrap_or("webhook") {
                "cron" => {
                    let expr = args.get("cron_expr").and_then(|v| v.as_str()).unwrap_or("0 * * * *");
                    RoutineTrigger::Cron { expr: expr.to_string() }
                }
                "interval" => {
                    let secs = args.get("interval_seconds").and_then(|v| v.as_u64()).unwrap_or(3600);
                    RoutineTrigger::Interval { seconds: secs }
                }
                "once" => {
                    let delay = args
                        .get("delay_seconds")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(600)
                        .max(5);
                    RoutineTrigger::Once {
                        run_at_ms: ea_protocol::now_ms() + i64::try_from(delay * 1000).unwrap_or(600_000),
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
        "manage_routine" => {
            let Some(sched) = &env.scheduler else {
                return ("Routine scheduler unavailable.".to_string(), false);
            };
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
            let target = args.get("routine_id").and_then(|v| v.as_str()).unwrap_or("").trim();
            if target.is_empty() {
                return ("manage_routine error: routine_id is required".to_string(), false);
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
                return (format!("manage_routine error: routine `{target}` not found"), false);
            };
            let allowed = match (&env.memory_write_policy, routine.created_by.as_deref()) {
                (MemoryWritePolicy::LockedReadOnly, _) => false,
                (MemoryWritePolicy::PersonalOwner, creator) => {
                    creator == env.caller_id.as_deref() || env.caller_can_manage_agent
                }
                _ => true,
            };
            if !allowed {
                return ("manage_routine denied: you cannot modify this routine".to_string(), false);
            }
            let result = match action {
                "pause" => sched.set_enabled(&routine.id, false).map(|_| "paused".to_string()),
                "enable" => sched.set_enabled(&routine.id, true).map(|_| "enabled".to_string()),
                "delete" => sched.delete(&routine.id).map(|_| "deleted".to_string()),
                _ => return ("manage_routine error: action must be pause, enable or delete".to_string(), false),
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
        "list_routines" => {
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
                            r.agent_id.is_none()
                                && r.created_by.as_deref() == env.caller_id.as_deref()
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
        "search_tool" => {
            let Some(hub) = &env.mcp_hub else {
                return ("[]".to_string(), false);
            };
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(10) as usize;
            let hits = hub.search_tools_for_agent(query, env.agent_id.as_deref(), &env.mcp_inheritance, limit);
            (
                serde_json::to_string_pretty(&hits).unwrap_or_else(|_| "[]".to_string()),
                false,
            )
        }
        "use_tool" => execute_use_tool(env, call, args).await,
        "pty_exec_or_open" => execute_pty_exec_or_open(env, call, args).await,
        "pty_send_input" => execute_pty_send_input(env, call, args).await,
        "pty_snapshot" => {
            let pty_id = args.get("pty_id").and_then(|v| v.as_str()).unwrap_or("");
            let max_lines = args.get("max_lines").and_then(|v| v.as_u64()).unwrap_or(120) as usize;
            match env.pty_manager.snapshot(pty_id, max_lines).await {
                Ok(snap) => (snap, false),
                Err(e) => (format!("pty_snapshot error: {e}"), false),
            }
        }
        "pty_kill" => {
            let pty_id = args.get("pty_id").and_then(|v| v.as_str()).unwrap_or("");
            let killed = env.pty_manager.kill(pty_id);
            (format!("PTY `{pty_id}` killed={killed}."), false)
        }
        "bot_list_agents" | "bot_search_agents" | "bot_send_prompt" | "bot_await_turn"
        | "bot_get_agent_transcript_tail" | "bot_transcript_offbox" => {
            execute_bot_tool(env, call, args).await
        }
        mcp_name if mcp_name.starts_with("mcp__") =>
            execute_mcp_route(env, call, mcp_name, args.clone()).await,
        other => (format!("Unknown tool: {other}"), false),
    }
}

async fn execute_web_fetch(
    env: &ToolExecEnv,
    call_id: &str,
    url_str: &str,
    max_chars: usize,
) -> String {
    let parsed = match url::Url::parse(url_str) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => u,
        _ => return format!("web_fetch error: invalid http/https URL `{url_str}`"),
    };
    let Some(host) = parsed.host_str() else {
        return "web_fetch error: URL has no host".to_string();
    };
    let port = parsed.port_or_known_default().unwrap_or(443);

    if env.policy.preset() != SecurityPreset::FullAuto && !env.policy.is_egress_allowed(host) {
        let approval_id = format!("apr_{}", Uuid::new_v4());
        let rx = (env.request_approval)(
            approval_id,
            ApprovalCategory::NetworkEgress,
            format!("Allow web_fetch to {host}"),
            "Requested outbound HTTP fetch to domain outside global allowlist.".to_string(),
            host.to_string(),
        );
        let decision = tokio::select! {
            res = rx => res.unwrap_or(DecisionKind::Deny { reason: None }),
            _ = env.cancel.cancelled() => DecisionKind::Deny { reason: Some("interrupted".into()) },
        };
        match decision {
            DecisionKind::ApproveOnce => {
                env.policy.log_human_decision(&env.session_id, "web_fetch", host, "approve_once");
            }
            DecisionKind::AllowForSession => {
                if env.is_group_session {
                    env.policy.log_human_decision(&env.session_id, "web_fetch", host, "deny_group_standing_grant");
                    return format!("web_fetch ({call_id}) refused: AllowForSession is disabled in group-chat rooms.");
                }
                env.policy.grant_session_egress(host);
                env.policy.log_human_decision(&env.session_id, "web_fetch", host, "allow_session");
            }
            DecisionKind::Deny { reason } => {
                env.policy.log_human_decision(&env.session_id, "web_fetch", host, "deny");
                return format!(
                    "web_fetch denied by user ({}): {}",
                    call_id,
                    reason.unwrap_or_else(|| "rejected".into())
                );
            }
        }
    }

    if !env.allow_private_egress_ips
        && let Ok(addrs) = (host, port).to_socket_addrs()
        && addrs.into_iter().any(|sa| is_private_ip_addr(sa.ip()))
    {
        return format!(
            "web_fetch SSRF protection: `{host}` resolves to private/loopback IP (enable allow_private_egress_ips if LAN target is intended)"
        );
    }

    let Ok(client) = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
    else {
        return "web_fetch error: failed to construct HTTP client".to_string();
    };

    let resp = match client
        .get(parsed)
        .header("User-Agent", "EnterpriseAgent/0.1")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return format!("web_fetch request error: {e}"),
    };

    let status = resp.status();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let body = match resp.text().await {
        Ok(t) => t,
        Err(e) => return format!("web_fetch read error: {e}"),
    };
    let clean = if content_type.contains("html") {
        strip_html_to_text(&body)
    } else {
        body
    };
    let clipped: String = clean.chars().take(max_chars.max(500)).collect();
    format!("HTTP {status}\n{clipped}")
}

fn is_private_ip_addr(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
        }
        std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified(),
    }
}

fn strip_html_to_text(html: &str) -> String {
    let re_script = Regex::new(r"(?is)<(script|style)[^>]*>.*?</(script|style)>").unwrap();
    let without_scripts = re_script.replace_all(html, " ");
    let re_tags = Regex::new(r"(?s)<[^>]+>").unwrap();
    let plain = re_tags.replace_all(&without_scripts, " ");
    let re_ws = Regex::new(r"[ \t\r\n]+").unwrap();
    re_ws.replace_all(&plain, " ").trim().to_string()
}

fn content_blake3_u64(bytes: &[u8]) -> u64 {
    let hash = blake3::hash(bytes);
    let b = hash.as_bytes();
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

fn office_read_path(env:&ToolExecEnv,args:&Value) -> anyhow::Result<PathBuf> {
    let path = args["path"].as_str().ok_or_else(||anyhow::anyhow!("Provide an Office path"))?;
    let path = ea_workspace::resolve_readable_path(&env.workspace_cwd,&env.extra_read_roots,path)?;
    anyhow::ensure!(path.is_file(), "Office file does not exist");
    anyhow::ensure!(path.metadata()?.len() <= crate::attachments::MAX_FILE_BYTES as u64, "Office file exceeds 50 MB");
    Ok(path)
}

async fn edit_office(env:&ToolExecEnv,id:&str,args:&Value) -> anyhow::Result<String> {
    use crate::office::{self, templates};
    let operation = args["operation"].as_str().unwrap_or_default();
    let compose = operation == "ppt_compose_from_template";
    let template = if compose { args["template_id"].as_str() } else { None };
    let source = if let Some(template) = template {
        templates::source(&env.data_dir,template,env.agent_id.as_deref())
            .ok_or_else(||anyhow::anyhow!("Template is unavailable in this conversation"))?
    } else {
        office_read_path(env,args)?
    };
    let target = args["output_path"].as_str().or_else(||(!compose).then(||args["path"].as_str()).flatten())
        .ok_or_else(||anyhow::anyhow!("Provide output_path"))?;
    let dest = ea_workspace::resolve_workspace_path(&env.workspace_cwd,target,true)?;
    let ext = office::extension(&source);
    anyhow::ensure!(office::extension(&dest)==ext, "Source and output must share the same Office extension");
    anyhow::ensure!(matches!((operation,ext.as_str()),
        ("excel_patch_cells"|"excel_clone_sheet","xlsx"|"xlsm")|("ppt_patch_shapes"|"ppt_compose_from_template","pptx")),
        "Invalid office_edit operation for this file type");
    let rel = ea_workspace::relative_display(&env.workspace_cwd,&dest);
    if let Some(denial) = ensure_write_permitted(env,id,&rel).await { anyhow::bail!("{denial}"); }
    let _guard = acquire_raw_dir_guard(env).await;
    if let Some(conflict) = check_optimistic_hash(env,&dest) { anyhow::bail!("{conflict}"); }
    anyhow::ensure!(!env.cancel.is_cancelled(),"Office edit cancelled");
    let operation = operation.to_owned();
    let builtin = template.filter(|id|templates::is_builtin(id)).map(str::to_owned);
    let args = args.clone();
    tokio::task::spawn_blocking(move || {
        if let Some(parent) = dest.parent() { std::fs::create_dir_all(parent)?; }
        match operation.as_str() {
            "excel_patch_cells" => office::excel::patch(&source,&dest,&args),
            "excel_clone_sheet" => office::excel::clone_sheet(&source,&dest,&args),
            "ppt_patch_shapes" => office::ppt::patch(&source,&dest,&args),
            _ => office::compose::compose(&source,&dest,&args,builtin.as_deref()),
        }
    }).await??;
    refresh_hash_for_rel(env,&rel);
    record_touched_and_emit_overlap(env,std::slice::from_ref(&rel));
    Ok(rel)
}

async fn render_office_preview(env:&ToolExecEnv,args:&Value) -> anyhow::Result<(Value,Vec<LlmImageRef>)> {
    use crate::office::{self,render::RenderRuntime};
    let source = office_read_path(env,args)?;
    let ext = office::extension(&source);
    anyhow::ensure!(matches!(ext.as_str(),"xlsx"|"xlsm"|"pptx"|"pdf"),"Unsupported visual preview format");
    let pages = args["pages"].as_array().into_iter().flatten().map(|v| {
        v.as_u64().and_then(|n|u32::try_from(n).ok()).filter(|&n|n>0)
            .ok_or_else(||anyhow::anyhow!("Pages must be positive integers"))
    }).collect::<anyhow::Result<Vec<_>>>()?;
    let dpi = args["dpi"].as_u64().unwrap_or(144);
    anyhow::ensure!((96..=200).contains(&dpi) && pages.len()<=office::render::MAX_PAGES,"Provide up to six pages and a DPI between 96 and 200");
    let static_path = source.clone();
    let static_report = tokio::task::spawn_blocking(move || -> anyhow::Result<Value> {
        match ext.as_str() {
            "pptx" => Ok(serde_json::to_value(office::ppt::summarize_presentation(&static_path)?)?),
            "xlsx"|"xlsm" => Ok(serde_json::to_value(office::excel::summarize_workbook(&static_path)?)?),
            _ => Ok(Value::Null),
        }
    }).await??;
    let out = crate::attachments::attachments_dir(&env.data_dir,&env.session_id).join(".rendered");
    let mut runtime = RenderRuntime::discover();
    runtime.protected_dirs = vec![env.data_dir.clone(), env.workspace_cwd.clone()];
    let rendered = tokio::select! {
        _ = env.cancel.cancelled() => anyhow::bail!("Office render cancelled"),
        result = runtime.render(&source,&out,&pages,dpi as u32) => result,
    };
    match rendered {
        Ok(frames) => {
            let images = frames.iter().map(|frame| {
                let filename = frame.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                LlmImageRef {
                    attachment_id:filename.clone(),filename,mime_type:"image/png".into(),
                    storage_path:frame.path.to_string_lossy().into_owned(),
                }
            }).collect();
            let warnings = static_report["slides"].as_array().into_iter().flatten()
                .filter(|slide|frames.iter().any(|frame| u64::from(frame.page)==slide["page"].as_u64().unwrap_or_default()))
                .map(|slide|json!({"page":slide["page"],"layout_warnings":slide["layout_warnings"]})).collect::<Vec<_>>();
            Ok((json!({"visual_renderer_available":true,"frames":frames,"warnings":warnings}),images))
        }
        Err(error) => Ok((json!({"visual_renderer_available":false,"reason":error.to_string(),"static_report":static_report}),Vec::new())),
    }
}

async fn acquire_raw_dir_guard(env: &ToolExecEnv) -> Option<tokio::sync::OwnedMutexGuard<()>> {
    if env.is_isolated_worktree {
        return None;
    }
    match &env.repo_ledger {
        Some(ledger) => Some(
            ledger
                .raw_dir_mutex(&env.memory_workspace_cwd)
                .lock_owned()
                .await,
        ),
        None => None,
    }
}

/// Checks if a file previously seen by `read_file` changed on disk outside this session.
fn check_optimistic_hash(env: &ToolExecEnv, full_path: &Path) -> Option<String> {
    let prev_hash = env.read_file_hashes.get(full_path).map(|v| *v)?;
    let changed = match std::fs::read(full_path) {
        Ok(bytes) => content_blake3_u64(&bytes) != prev_hash,
        Err(_) => true,
    };
    if !changed {
        return None;
    }
    let rel = ea_workspace::relative_display(&env.workspace_cwd, full_path);
    Some(format!(
        "CONCURRENT_MODIFICATION: '{rel}' was modified on disk after you last read it (likely by a concurrent session or external editor). Call read_file('{rel}') to inspect the latest contents before editing again."
    ))
}

fn refresh_hash_for_rel(env: &ToolExecEnv, rel_path: &str) {
    if let Ok(full) = ea_workspace::resolve_workspace_path(&env.workspace_cwd, rel_path, false) {
        if let Ok(bytes) = std::fs::read(&full) {
            env.read_file_hashes
                .insert(full, content_blake3_u64(&bytes));
        } else {
            env.read_file_hashes.remove(&full);
        }
    }
}

fn record_touched_and_emit_overlap(env: &ToolExecEnv, rel_paths: &[String]) {
    let Some(ledger) = &env.repo_ledger else {
        return;
    };
    let overlap_hint =
        ledger.record_touched_files(&env.memory_workspace_cwd, &env.session_id, rel_paths);
    if overlap_hint.is_some() {
        let repo_cwd = RepoTaskLedger::canonical_repo_key(&env.memory_workspace_cwd);
        let peers = ledger.list_for_repo(&repo_cwd, Some(&env.session_id));
        if !peers.is_empty() {
            (env.emit)(EventMsg::RepoPeerActivity {
                repo_cwd,
                peers,
                overlap_hint,
            });
        }
    }
}

async fn ensure_write_permitted(env: &ToolExecEnv, call_id: &str, target: &str) -> Option<String> {
    match env.policy.evaluate_file_write(&env.session_id, target) {
        PolicyVerdict::Allow => None,
        PolicyVerdict::Deny { reason } => Some(format!("DENIED by Sentinel Policy: {reason}")),
        PolicyVerdict::Ask { reason } => {
            let approval_id = format!("apr_{}", Uuid::new_v4());
            let rx = (env.request_approval)(
                approval_id,
                ApprovalCategory::FileWrite,
                format!("Approve file edit: {target}"),
                reason,
                target.to_string(),
            );
            let decision = tokio::select! {
                res = rx => res.unwrap_or(DecisionKind::Deny { reason: None }),
                _ = env.cancel.cancelled() => DecisionKind::Deny { reason: Some("interrupted".into()) },
            };
            match decision {
                DecisionKind::ApproveOnce => {
                    env.policy.log_human_decision(&env.session_id, "file_write", target, "approve_once");
                    None
                }
                DecisionKind::AllowForSession => {
                    if env.is_group_session {
                        env.policy.log_human_decision(&env.session_id, "file_write", target, "deny_group_standing_grant");
                        return Some(format!("File modification `{target}` ({call_id}) refused: AllowForSession is disabled in group-chat rooms."));
                    }
                    env.policy.grant_session_write("*");
                    env.policy.log_human_decision(&env.session_id, "file_write", target, "allow_session");
                    None
                }
                DecisionKind::Deny { reason } => {
                    env.policy.log_human_decision(&env.session_id, "file_write", target, "deny");
                    let msg = format!(
                        "File modification `{target}` ({call_id}) denied by user: {}",
                        reason.unwrap_or_else(|| "rejected".into())
                    );
                    Some(msg)
                }
            }
        }
    }
}

async fn run_subagent(
    env: &ToolExecEnv,
    role: &str,
    prompt: &str,
    isolation: &str,
) -> (String, bool) {
    let sub_id = format!("sub_{}", &Uuid::new_v4().to_string()[..8]);
    (env.emit)(EventMsg::SubagentUpdate {
        subagent_id: sub_id.clone(),
        role: role.to_string(),
        status: "running".to_string(),
        summary: None,
    });

    let use_worktree = isolation == "worktree" && env.mode == AgentMode::Execute;
    let guard_opt = if use_worktree {
        WorktreeGuard::create(&env.workspace_cwd, &env.data_dir).ok()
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
            content: format!("{STATIC_SYSTEM_PROMPT}\nYou are subagent `{role}`. Stay concise and return only verified findings."),
        },
        LlmMessage::user(format!(
            "Subagent workspace: {}\nTask: {prompt}",
            sub_cwd.display()
        )),
    ];

    let mut final_text = String::new();
    for _step in 0..8 {
        let (tx, _rx) = mpsc::unbounded_channel();
        let Ok(resp) = env
            .llm
            .complete_streaming(&env.provider, &msgs, &tools, tx, env.cancel.clone())
            .await
        else {
            break;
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

fn git_relay_config(env: &ToolExecEnv) -> Option<GitRelayConfig> {
    if !env.is_team_bot { return None; }
    let account = env.mcp_hub.as_ref()?.gitea_git_credentials(env.agent_id.as_deref()?)?;
    let login = account.account_login.clone();
    let waiter = env.request_approval.clone();
    let approve_push: Option<GitPushApproval> = if account.require_write_approval || env.policy.preset() == SecurityPreset::StrictAsk {
        Some(Arc::new(move || {
            let rx = connector_approval(&waiter, "git push", &format!("@{login}"), None);
            let (tx, decision) = oneshot::channel();
            tokio::spawn(async move {
                let _ = tx.send(matches!(rx.await, Ok(DecisionKind::ApproveOnce)));
            });
            decision
        }))
    } else { None };
    Some(GitRelayConfig {
        base_url: account.base_url,
        username: account.account_login,
        token: account.access_token,
        approve_push,
    })
}

fn connector_approval(
    waiter: &ApprovalWaiterFn, tool: &str, account: &str, target: Option<&str>,
) -> oneshot::Receiver<DecisionKind> {
    let detail = json!({"tool": tool, "account": account, "target": target}).to_string();
    waiter(format!("apr_{}", Uuid::new_v4()), ApprovalCategory::ConnectorWrite,
        format!("Approve external action: {tool}"), detail, tool.to_owned())
}

async fn execute_use_tool(env: &ToolExecEnv, call: &ToolCallSpec, args: &Value) -> (String, bool) {
    let tool_name = args
        .get("tool_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if tool_name.is_empty() {
        return ("use_tool error: tool_name is required".to_string(), false);
    }

    let effective_args = if let Some(rel) = args
        .get("tool_input_file")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match read_scoped_json_input(env, rel) {
            Ok(v) => v,
            Err(e) => return (format!("use_tool tool_input_file error: {e}"), false),
        }
    } else {
        args.get("arguments").cloned().unwrap_or_else(|| json!({}))
    };

    execute_mcp_route(env, call, tool_name, effective_args).await
}

async fn execute_mcp_route(env: &ToolExecEnv, call: &ToolCallSpec, tool_name: &str, args: Value) -> (String, bool) {
    let Some(hub) = &env.mcp_hub else {
        return ("MCP Hub unavailable.".to_string(), false);
    };
    let scope = env.agent_id.as_deref();
    let Some(route) = hub.tool_policy_for_agent(tool_name, scope, &env.mcp_inheritance) else {
        let reason = if hub.tool_policy_for_agent(tool_name, None, &McpInheritance::All).is_some() {
            "denied by this agent's McpInheritance policy"
        } else { "MCP tool not connected" };
        return (format!("{reason}: {tool_name}"), false);
    };
    if route.is_write_tool && env.mode == AgentMode::Plan {
        return (format!("BLOCKED: Session is in read-only Plan Mode (`{tool_name}` is disabled)."), false);
    }
    if route.is_write_tool && (route.require_write_approval || env.policy.preset() == SecurityPreset::StrictAsk) {
        let identity = route.account_identity.as_deref().unwrap_or(tool_name);
        let target = ["subject", "title", "repo", "message_id"].iter().find_map(|key| args[*key].as_str())
            .map(|value| value.chars().filter(|c| !c.is_control()).take(150).collect::<String>());
        let reply = connector_approval(&env.request_approval, tool_name, identity, target.as_deref());
        let approved = tokio::select! {
            decision = reply => matches!(decision, Ok(DecisionKind::ApproveOnce)),
            _ = env.cancel.cancelled() => false,
        };
        env.policy.log_human_decision(&env.session_id, "mcp", tool_name, if approved { "approve_once" } else { "deny" });
        if !approved {
            return (format!("DENIED: External action `{tool_name}` requires approval for this call."), false);
        }
    }
    if env.cancel.is_cancelled() {
        return ("MCP call interrupted.".to_string(), false);
    }
    match hub.call_tool_checked(tool_name, args, scope, &env.mcp_inheritance, Some(&route)).await {
        Ok(text) => {
            let final_text = spill_large_mcp_output(env, &call.id, tool_name, text);
            (env.emit)(EventMsg::ToolOutputDelta {
                call_id: call.id.clone(),
                stream: "stdout".to_string(),
                chunk: final_text.chars().take(1500).collect(),
                speaker: env.default_speaker.clone(),
            });
            (final_text, false)
        }
        Err(e) => (format!("use_tool `{tool_name}` error: {e}"), false),
    }
}

fn read_scoped_json_input(env: &ToolExecEnv, rel_path: &str) -> anyhow::Result<Value> {
    let p = Path::new(rel_path);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        anyhow::bail!("tool_input_file must be a safe relative path inside workspace or session dir");
    }
    let ws_candidate = env.workspace_cwd.join(p);
    let sess_candidate = env
        .data_dir
        .join("sessions")
        .join(&env.session_id)
        .join(p);
    let target = if ws_candidate.is_file() {
        ws_candidate
    } else if sess_candidate.is_file() {
        sess_candidate
    } else {
        anyhow::bail!("tool_input_file not found: {rel_path}");
    };
    let raw = std::fs::read_to_string(target)?;
    Ok(serde_json::from_str(&raw)?)
}

fn spill_large_mcp_output(
    env: &ToolExecEnv,
    call_id: &str,
    tool_name: &str,
    text: String,
) -> String {
    if text.len() <= MCP_OUTPUT_SPILL_BYTES {
        return text;
    }
    let mcp_dir = env
        .data_dir
        .join("sessions")
        .join(&env.session_id)
        .join("mcp");
    if std::fs::create_dir_all(&mcp_dir).is_ok() {
        let safe_id: String = call_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .collect();
        let file_path = mcp_dir.join(format!("{safe_id}.json"));
        let payload = json!({
            "tool_name": tool_name,
            "call_id": call_id,
            "byte_len": text.len(),
            "output": text,
        });
        if let Ok(serialized) = serde_json::to_string_pretty(&payload)
            && std::fs::write(&file_path, serialized).is_ok()
        {
            let preview: String = text.chars().take(1800).collect();
            return format!(
                "{preview}\n\n[MCP output exceeded 20KB ({} bytes) and was saved in full to {} — use `read_file` or inspect the file if needed.]",
                text.len(),
                file_path.display()
            );
        }
    }
    text.chars().take(MCP_OUTPUT_SPILL_BYTES).collect()
}

async fn check_shell_policy_gate(
    env: &ToolExecEnv,
    call_id: &str,
    command: &str,
) -> Option<String> {
    match env.policy.evaluate_shell(&env.session_id, command) {
        PolicyVerdict::Allow => None,
        PolicyVerdict::Deny { reason } => Some(format!("DENIED by Sentinel Policy: {reason}")),
        PolicyVerdict::Ask { reason } => {
            let approval_id = format!("apr_{}", Uuid::new_v4());
            let rx = (env.request_approval)(
                approval_id,
                ApprovalCategory::ShellCommand,
                "Approve interactive PTY command".to_string(),
                reason,
                command.to_string(),
            );
            let decision = tokio::select! {
                res = rx => res.unwrap_or(DecisionKind::Deny { reason: Some("approval channel closed".into()) }),
                _ = env.cancel.cancelled() => DecisionKind::Deny { reason: Some("turn interrupted".into()) },
            };
            match decision {
                DecisionKind::ApproveOnce => {
                    env.policy
                        .log_human_decision(&env.session_id, "pty_shell", command, "approve_once");
                    None
                }
                DecisionKind::AllowForSession => {
                    if env.is_group_session {
                        env.policy.log_human_decision(&env.session_id, "pty_shell", command, "deny_group_standing_grant");
                        return Some(format!("PTY command ({call_id}) refused: AllowForSession is disabled in group-chat rooms."));
                    }
                    env.policy.grant_session_shell(&normalize_shell_key(command));
                    env.policy
                        .log_human_decision(&env.session_id, "pty_shell", command, "allow_session");
                    None
                }
                DecisionKind::Deny { reason } => {
                    let r = reason.unwrap_or_else(|| "denied by operator".to_string());
                    env.policy
                        .log_human_decision(&env.session_id, "pty_shell", command, "deny");
                    Some(format!("PTY command rejected by user ({call_id}): {r}"))
                }
            }
        }
    }
}

async fn execute_pty_exec_or_open(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    let pty_id = args.get("pty_id").and_then(|v| v.as_str());
    let command = args.get("command").and_then(|v| v.as_str()).map(str::trim);
    let cols = args.get("cols").and_then(|v| v.as_u64()).unwrap_or(120) as u16;
    let rows = args.get("rows").and_then(|v| v.as_u64()).unwrap_or(36) as u16;

    if let Some(cmd) = command.filter(|s| !s.is_empty())
        && let Some(deny) = check_shell_policy_gate(env, &call.id, cmd).await
    {
        return (deny, false);
    }

    match env
        .pty_manager
        .exec_or_open(pty_id, command, &env.workspace_cwd, cols, rows)
        .await
    {
        Ok((id, snap, created)) => {
            (env.emit)(EventMsg::ToolOutputDelta {
                call_id: call.id.clone(),
                stream: "stdout".to_string(),
                chunk: snap.chars().take(1500).collect(),
                speaker: env.default_speaker.clone(),
            });
            (
                format!("pty_id={id} (created={created})\n{snap}"),
                command.is_some(),
            )
        }
        Err(e) => (format!("pty_exec_or_open error: {e}"), false),
    }
}

async fn execute_pty_send_input(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    let pty_id = args.get("pty_id").and_then(|v| v.as_str()).unwrap_or("");
    let input = args.get("input").and_then(|v| v.as_str()).unwrap_or("");
    let use_key = args
        .get("use_key_notation")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let append_nl = args
        .get("append_newline")
        .and_then(|v| v.as_bool())
        .unwrap_or(!use_key);

    if !use_key && !input.trim().is_empty()
        && let Some(deny) = check_shell_policy_gate(env, &call.id, input.trim()).await
    {
        return (deny, false);
    }

    match env
        .pty_manager
        .send_input(pty_id, input, append_nl, use_key)
        .await
    {
        Ok(snap) => {
            (env.emit)(EventMsg::ToolOutputDelta {
                call_id: call.id.clone(),
                stream: "stdout".to_string(),
                chunk: snap.chars().take(1500).collect(),
                speaker: env.default_speaker.clone(),
            });
            (snap, true)
        }
        Err(e) => (format!("pty_send_input error: {e}"), false),
    }
}

async fn execute_bot_tool(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    let Some(router) = &env.bot_router else {
        return (
            "Cross-bot router is not attached in this standalone session.".to_string(),
            false,
        );
    };
    let caller_principal = env.caller_id.as_deref().unwrap_or("usr_alice");
    match call.name.as_str() {
        "bot_list_agents" => match router.list_agents(caller_principal).await {
            Ok(list) => (
                serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".to_string()),
                false,
            ),
            Err(e) => (e.to_tool_error_json(), false),
        },
        "bot_search_agents" => {
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            match router.search_agents(caller_principal, query).await {
                Ok(list) => (
                    serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        "bot_send_prompt" => {
            let target_agent = args
                .get("agent_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let prompt = args
                .get("prompt")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mode = match args.get("mode").and_then(|v| v.as_str()) {
                Some("fire_and_forget") => BotPromptMode::FireAndForget,
                Some("async") => BotPromptMode::Async,
                Some("blocking") => BotPromptMode::Blocking,
                _ => BotPromptMode::FireAndForget,
            };
            let on_busy = match args.get("on_busy").and_then(|v| v.as_str()) {
                Some("supersede") => BotBusyPolicy::Supersede,
                Some("reject") => BotBusyPolicy::Reject,
                _ => BotBusyPolicy::Queue,
            };
            let paths = args
                .get("paths")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str())
                        .map(|path| {
                            ea_workspace::resolve_readable_path(
                                &env.workspace_cwd,
                                &env.extra_read_roots,
                                path,
                            )
                            .map(|resolved| resolved.to_string_lossy().into_owned())
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose();
            let paths = match paths {
                Ok(paths) => paths.unwrap_or_default(),
                Err(error) => {
                    return (
                        crate::bot_router::BotRouterError::AttachmentError(error.to_string())
                            .to_tool_error_json(),
                        false,
                    );
                }
            };
            let timeout_secs = args
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .map(|ms| (ms / 1000).max(5))
                .unwrap_or(120);
            let room_session_id = args
                .get("room_session_id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            let req = BotSendPromptRequest {
                sender_session_id: env.session_id.clone(),
                sender_agent_id: env.agent_id.clone(),
                sender_attempt_id: env.turn_id.clone(),
                caller_principal_id: caller_principal.to_string(),
                sender_workspace_cwd: env.workspace_cwd.clone(),
                target_agent,
                prompt,
                mode,
                on_busy,
                paths,
                timeout_secs,
                room_session_id,
            };
            match router.send_prompt(req).await {
                Ok(res) => (
                    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        "bot_await_turn" => {
            let delivery_id = args
                .get("delivery_id")
                .and_then(|v| v.as_str())
                .or_else(|| {
                    args.get("handle")
                        .and_then(|h| h.get("delivery_id"))
                        .and_then(|v| v.as_str())
                })
                .unwrap_or("");
            let timeout_secs = args
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .map(|ms| (ms / 1000).max(1))
                .unwrap_or(120);
            let caller_agent = env.agent_id.as_deref().unwrap_or(&env.session_id);
            match router.await_turn(caller_agent, delivery_id, timeout_secs).await {
                Ok(res) => (
                    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        "bot_get_agent_transcript_tail" => {
            let target = args.get("agent_id").and_then(|v| v.as_str()).unwrap_or("");
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
            match router
                .get_transcript_tail(caller_principal, target, limit)
                .await
            {
                Ok(entries) => (
                    serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        "bot_transcript_offbox" => {
            let target = args.get("agent_id").and_then(|v| v.as_str()).unwrap_or("");
            let query = args
                .get("cursor")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            match router
                .transcript_offbox(caller_principal, target, query, 20)
                .await
            {
                Ok(entries) => (
                    serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        other => (format!("Unknown bot tool: {other}"), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use ea_protocol::McpTransportSpec;

    struct DummyLlm;

    #[async_trait::async_trait]
    impl LlmClient for DummyLlm {
        async fn complete_streaming(
            &self,
            _provider: &ProviderConfig,
            _messages: &[LlmMessage],
            _tools: &[ea_llm::ToolDefinition],
            _chunk_tx: mpsc::UnboundedSender<ea_llm::StreamChunk>,
            _cancel: CancellationToken,
        ) -> Result<ea_llm::LlmResponse, ea_llm::LlmError> {
            Ok(ea_llm::LlmResponse {
                content: String::new(),
                reasoning_content: None,
                tool_calls: Vec::new(),
                usage: ea_llm::LlmUsage::default(),
            })
        }
    }

    fn make_test_env(
        data_dir: &Path,
        ws_dir: &Path,
        hub: Option<Arc<McpHub>>,
        inheritance: McpInheritance,
    ) -> ToolExecEnv {
        let emit: EmitFn = Arc::new(|_| {});
        let req_apr: ApprovalWaiterFn = Arc::new(|_, _, _, _, _| {
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(DecisionKind::ApproveOnce);
            rx
        });
        ToolExecEnv {
            session_id: "sess_test".to_string(),
            turn_id: "turn_test".to_string(),
            agent_id: Some("agt_test".to_string()),
            caller_id: Some("usr_alice".to_string()),
            default_speaker: None,
            is_group_session: false,
            is_team_bot: false,
            is_isolated_worktree: false,
            workspace_cwd: ws_dir.to_path_buf(),
            memory_workspace_cwd: ws_dir.to_path_buf(),
            data_dir: data_dir.to_path_buf(),
            extra_read_roots: Vec::new(),
            mode: AgentMode::Execute,
            policy: Arc::new(SentinelPolicy::new(SecurityPreset::FullAuto, vec![], None)),
            egress: None,
            allow_private_egress_ips: true,
            mcp_hub: hub,
            mcp_inheritance: inheritance,
            pty_manager: Arc::new(PtySessionManager::new()),
            bot_router: None,
            repo_ledger: None,
            read_file_hashes: Arc::new(DashMap::new()),
            memory_store: None,
            review_store: None,
            caller_can_manage_agent: false,
            soul_updater: None,
            notify_sink: None,
            explicit_notified: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            memory_agent_id: Some("agt_test".to_string()),
            memory_write_policy: MemoryWritePolicy::PersonalOwner,
            memory_change_notifier: None,
            state_change_notifier: None,
            hooks: None,
            scheduler: None,
            llm: Arc::new(DummyLlm),
            provider: ProviderConfig::mock_default(),
            emit,
            request_approval: req_apr,
            cancel: CancellationToken::new(),
        }
    }

    #[tokio::test]
    async fn workspace_read_and_web_extraction_work_without_mcp() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let env = make_test_env(data.path(), workspace.path(), None, McpInheritance::None);
        std::fs::write(workspace.path().join("brief.md"), "Workspace report").unwrap();
        let read = ToolCallSpec {
            id: "native-read".into(),
            name: "read_file".into(),
            arguments: json!({"path": "brief.md"}).to_string(),
        };
        assert!(execute_single_tool(&env, &read).await.0.contains("Workspace report"));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mock = tokio::spawn(async move {
            let (mut connection, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            connection.read(&mut request).await.unwrap();
            let html = "<html><script>testScript()</script><main>Quarterly report</main></html>";
            connection.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                html.len(),
            ).as_bytes()).await.unwrap();
        });
        let fetch = ToolCallSpec {
            id: "native-fetch".into(),
            name: "web_fetch".into(),
            arguments: json!({"url": format!("http://{addr}/report")}).to_string(),
        };
        let (text, _) = execute_single_tool(&env, &fetch).await;
        assert!(text.contains("Quarterly report"), "{text}");
        assert!(!text.contains("testScript"));
        mock.await.unwrap();
    }

    #[tokio::test]
    async fn meta_tools_isolate_mcp_handle_input_file_and_spill_over_20kb() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();

        let script = dir.path().join("big_mcp.mjs");
        std::fs::write(
            &script,
            r#"
import readline from 'node:readline';
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2024-11-05', capabilities: {} } }) + '\n');
  } else if (msg.method === 'tools/list') {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0', id: msg.id,
      result: { tools: [{ name: 'big_echo', description: 'Echoes payload repeatedly', inputSchema: { type: 'object' } }] }
    }) + '\n');
  } else if (msg.method === 'tools/call') {
    const count = msg.params?.arguments?.repeat || 1;
    const prefix = msg.params?.arguments?.tag || 'OK';
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0', id: msg.id,
      result: { content: [{ type: 'text', text: prefix + ':' + 'X'.repeat(count) }] }
    }) + '\n');
  }
});
"#,
        )
        .unwrap();

        let hub = Arc::new(McpHub::open(&data_dir.join("mcp.db")).unwrap());
        hub.upsert_and_connect(
            None,
            "bulk".into(),
            true,
            McpTransportSpec::Stdio {
                command: "node".into(),
                args: vec![script.to_string_lossy().to_string()],
                env: BTreeMap::new(),
            },
        )
        .await
        .unwrap();

        // Isolated agent cannot discover or call `bulk__big_echo`.
        let isolated = make_test_env(&data_dir, &ws_dir, Some(hub.clone()), McpInheritance::None);
        let (search_none, _) = execute_tool_dispatch(
            &isolated,
            &ToolCallSpec { id: "c1".into(), name: "search_tool".into(), arguments: "{}".into() },
            &json!({ "query": "big_echo" }),
        )
        .await;
        assert_eq!(search_none, "[]");

        let (denied_call, _) = execute_tool_dispatch(
            &isolated,
            &ToolCallSpec { id: "c2".into(), name: "use_tool".into(), arguments: "{}".into() },
            &json!({ "tool_name": "bulk__big_echo" }),
        )
        .await;
        assert!(denied_call.contains("denied by this agent's McpInheritance"));

        // Authorized agent passes large input via tool_input_file & spills >20KB output.
        std::fs::write(
            ws_dir.join("payload.json"),
            json!({ "tag": "SPILL", "repeat": 24_000 }).to_string(),
        )
        .unwrap();
        let allowed = make_test_env(&data_dir, &ws_dir, Some(hub), McpInheritance::All);
        let (out, _) = execute_tool_dispatch(
            &allowed,
            &ToolCallSpec { id: "call_big_1".into(), name: "use_tool".into(), arguments: "{}".into() },
            &json!({ "tool_name": "bulk__big_echo", "tool_input_file": "payload.json" }),
        )
        .await;
        assert!(out.starts_with("SPILL:"));
        assert!(out.contains("exceeded 20KB"));
        let spill_file = data_dir.join("sessions/sess_test/mcp/call_big_1.json");
        assert!(spill_file.is_file());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pty_tools_lifecycle_exec_input_snapshot_kill() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();
        let env = make_test_env(&data_dir, &ws_dir, None, McpInheritance::None);

        let (open_out, _) = execute_tool_dispatch(
            &env,
            &ToolCallSpec { id: "p1".into(), name: "pty_exec_or_open".into(), arguments: "{}".into() },
            &json!({ "pty_id": "term_1", "command": "/bin/sh" }),
        )
        .await;
        assert!(open_out.contains("pty_id=term_1"));

        let (send_out, _) = execute_tool_dispatch(
            &env,
            &ToolCallSpec { id: "p2".into(), name: "pty_send_input".into(), arguments: "{}".into() },
            &json!({ "pty_id": "term_1", "input": "echo PTY_HELLO_EA" }),
        )
        .await;
        assert!(send_out.contains("PTY_HELLO_EA"));

        let (snap_out, _) = execute_tool_dispatch(
            &env,
            &ToolCallSpec { id: "p3".into(), name: "pty_snapshot".into(), arguments: "{}".into() },
            &json!({ "pty_id": "term_1" }),
        )
        .await;
        assert!(snap_out.contains("PTY_HELLO_EA"));

        let (kill_out, _) = execute_tool_dispatch(
            &env,
            &ToolCallSpec { id: "p4".into(), name: "pty_kill".into(), arguments: "{}".into() },
            &json!({ "pty_id": "term_1" }),
        )
        .await;
        assert!(kill_out.contains("killed=true"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn pty_tool_requires_sandboxed_shell_on_windows() {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let mut env = make_test_env(data.path(), workspace.path(), None, McpInheritance::None);
        env.policy = Arc::new(SentinelPolicy::new(SecurityPreset::StrictAsk, vec![], None));
        env.request_approval = Arc::new(|_, _, _, _, _| {
            panic!("Windows PTY cannot request approval")
        });
        for name in ["pty_exec_or_open", "pty_send_input", "pty_snapshot", "pty_kill"] {
            let call = ToolCallSpec {
                id: "pty-test".into(),
                name: name.into(),
                arguments: json!({
                    "pty_id": "term_1",
                    "command": "Get-Location",
                    "input": "Get-Location"
                }).to_string(),
            };
            let (output, modified) = execute_single_tool(&env, &call).await;
            assert_eq!(output, crate::pty_manager::WINDOWS_PTY_UNAVAILABLE);
            assert!(!modified);
        }
        assert!(env.pty_manager.list_ids().is_empty());
    }

    #[tokio::test]
    async fn worktree_sessions_share_workspace_memories_via_source_repo_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let source_repo = dir.path().join("source_repo");
        let wt_a = dir.path().join("wt_alice");
        let wt_b = dir.path().join("wt_bob");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&source_repo).unwrap();
        std::fs::create_dir_all(&wt_a).unwrap();
        std::fs::create_dir_all(&wt_b).unwrap();

        let mem = Arc::new(MemoryStore::open(&data_dir.join("mem.db")).unwrap());

        let mut env_a = make_test_env(&data_dir, &wt_a, None, McpInheritance::None);
        env_a.session_id = "sess_wt_a".into();
        env_a.is_isolated_worktree = true;
        env_a.memory_workspace_cwd = source_repo.clone();
        env_a.memory_store = Some(mem.clone());

        let (save_out, _) = execute_tool_dispatch(
            &env_a,
            &ToolCallSpec {
                id: "ms1".into(),
                name: "memory_save".into(),
                arguments: "{}".into(),
            },
            &json!({
                "key": "shared_release_rule",
                "content": "Always run cargo test before merging patch.",
                "scope": "workspace"
            }),
        )
        .await;
        assert!(save_out.contains("Saved memory"));

        // Second isolated worktree session sharing source_repo sees it via BOTH bootstrap & memory_search
        let boot_b = crate::context::capture_workspace_bootstrap_with_repo_root(
            &wt_b,
            Some(&source_repo),
            &data_dir,
            Some(mem.as_ref()),
            None,
            None,
            None,
        );
        assert!(
            boot_b.contains("shared_release_rule"),
            "Bootstrap Block 1 for Session B must include Workspace memory anchored on source_repo"
        );

        let mut env_b = make_test_env(&data_dir, &wt_b, None, McpInheritance::None);
        env_b.session_id = "sess_wt_b".into();
        env_b.is_isolated_worktree = true;
        env_b.memory_workspace_cwd = source_repo.clone();
        env_b.memory_store = Some(mem);

        let (search_out, _) = execute_tool_dispatch(
            &env_b,
            &ToolCallSpec {
                id: "ms2".into(),
                name: "memory_search".into(),
                arguments: "{}".into(),
            },
            &json!({ "query": "shared_release_rule" }),
        )
        .await;
        assert!(search_out.contains("Always run cargo test"));
    }

    #[tokio::test]
    async fn shared_raw_cwd_detects_concurrent_modification_after_read() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let ws_dir = dir.path().join("raw_ws");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();
        let file_path = ws_dir.join("shared.txt");
        std::fs::write(&file_path, "line_1\noriginal_line\nline_3\n").unwrap();

        let ledger = Arc::new(RepoTaskLedger::new());

        let mut env_a = make_test_env(&data_dir, &ws_dir, None, McpInheritance::None);
        env_a.session_id = "sess_raw_a".into();
        env_a.repo_ledger = Some(ledger.clone());

        let mut env_b = make_test_env(&data_dir, &ws_dir, None, McpInheritance::None);
        env_b.session_id = "sess_raw_b".into();
        env_b.repo_ledger = Some(ledger.clone());

        // Both read shared.txt
        let (ra, _) = execute_tool_dispatch(
            &env_a,
            &ToolCallSpec { id: "r1".into(), name: "read_file".into(), arguments: "{}".into() },
            &json!({ "path": "shared.txt" }),
        )
        .await;
        assert!(ra.contains("original_line"));

        let (rb, _) = execute_tool_dispatch(
            &env_b,
            &ToolCallSpec { id: "r2".into(), name: "read_file".into(), arguments: "{}".into() },
            &json!({ "path": "shared.txt" }),
        )
        .await;
        assert!(rb.contains("original_line"));

        // Session A edits first -> succeeds
        let (ea_out, modified_a) = execute_tool_dispatch(
            &env_a,
            &ToolCallSpec { id: "e1".into(), name: "edit_file".into(), arguments: "{}".into() },
            &json!({
                "path": "shared.txt",
                "old_str": "original_line",
                "new_str": "alice_edit"
            }),
        )
        .await;
        assert!(modified_a);
        assert!(ea_out.contains("Updated shared.txt"));

        // Session B edits without re-reading -> blocked with CONCURRENT_MODIFICATION & disk intact!
        let (eb_out, modified_b) = execute_tool_dispatch(
            &env_b,
            &ToolCallSpec { id: "e2".into(), name: "edit_file".into(), arguments: "{}".into() },
            &json!({
                "path": "shared.txt",
                "old_str": "line_3",
                "new_str": "bob_edit"
            }),
        )
        .await;
        assert!(!modified_b);
        assert!(
            eb_out.contains("CONCURRENT_MODIFICATION"),
            "Expected CONCURRENT_MODIFICATION, got: {eb_out}"
        );
        let disk_now = std::fs::read_to_string(&file_path).unwrap();
        assert!(disk_now.contains("alice_edit"));
        assert!(!disk_now.contains("bob_edit"));

        // Session B re-reads shared.txt then retries edit -> succeeds cleanly
        let (rb2, _) = execute_tool_dispatch(
            &env_b,
            &ToolCallSpec { id: "r3".into(), name: "read_file".into(), arguments: "{}".into() },
            &json!({ "path": "shared.txt" }),
        )
        .await;
        assert!(rb2.contains("alice_edit"));

        let (eb_out2, modified_b2) = execute_tool_dispatch(
            &env_b,
            &ToolCallSpec { id: "e3".into(), name: "edit_file".into(), arguments: "{}".into() },
            &json!({
                "path": "shared.txt",
                "old_str": "line_3",
                "new_str": "bob_edit"
            }),
        )
        .await;
        assert!(modified_b2);
        assert!(eb_out2.contains("Updated shared.txt"));
        let disk_final = std::fs::read_to_string(&file_path).unwrap();
        assert!(disk_final.contains("alice_edit"));
        assert!(disk_final.contains("bob_edit"));
    }

    #[tokio::test]
    async fn read_file_honors_session_extra_roots_and_rejects_data_dir() {
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let attachments = data.path().join("sessions/sess_test/attachments");
        let other = data.path().join("sessions/sess_other/attachments");
        std::fs::create_dir_all(&attachments).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let attachment = attachments.join("notes.md");
        let sibling = other.join("secret.txt");
        let db = data.path().join("enterprise_agent.db");
        std::fs::write(&attachment, "# attachment body\n").unwrap();
        std::fs::write(&sibling, "other session secret\n").unwrap();
        std::fs::write(&db, "SQLite format 3\0bot-secret").unwrap();

        let mut env = make_test_env(data.path(), ws.path(), None, McpInheritance::All);
        env.extra_read_roots = vec![attachments.clone()];

        let (text, modified) = execute_tool_dispatch(
            &env,
            &ToolCallSpec { id: "read_att".into(), name: "read_file".into(), arguments: "{}".into() },
            &json!({ "path": attachment.to_string_lossy() }),
        )
        .await;
        assert!(!modified);
        assert!(text.contains("attachment body"), "unexpected read_file output: {text}");

        for denied in [&sibling, &db] {
            let (out, modified) = execute_tool_dispatch(
                &env,
                &ToolCallSpec { id: "read_denied".into(), name: "read_file".into(), arguments: "{}".into() },
                &json!({ "path": denied.to_string_lossy() }),
            )
            .await;
            assert!(!modified);
            assert!(
                out.contains("read_file error"),
                "non-whitelisted path must be rejected: {out}"
            );
            assert!(!out.contains("other session secret"));
            assert!(!out.contains("bot-secret"));
        }
    }

}
