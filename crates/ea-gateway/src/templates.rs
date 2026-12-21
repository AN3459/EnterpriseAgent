//! Literal-safe bot SOUL templates and atomic CreateFromTemplate provisioning.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use ea_protocol::{
    AgentKind, AgentMode, AgentProfile, BotTemplateRecipe, BotVisibility, McpInheritance,
    MemoryScope, MemoryTier, RoutineTrigger, SecurityPreset, TemplateMemory, TemplateRoutine,
    now_ms,
};
use serde::Deserialize;

use crate::GatewayState;
use crate::routes_ext::{project_agent_for_viewer, provision_team_bot, resolve_caller_principal};

/// Builds a literal-preserving creator context. `$`, `$&`, `$100` and `$PATH` are never expanded.
pub fn build_creator_context(role: &str, tools: &[String]) -> String {
    let role = role.trim();
    if role.is_empty() && tools.is_empty() {
        return String::new();
    }
    let mut lines = vec!["<creator_context>".to_string()];
    if !role.is_empty() {
        lines.push(format!("  <role>{role}</role>"));
    }
    if !tools.is_empty() {
        lines.push(format!("  <tools>{}</tools>", tools.join(", ")));
    }
    lines.push("</creator_context>".to_string());
    lines.join("\n")
}

fn memory(key: &str, content: &str) -> TemplateMemory {
    TemplateMemory {
        key: key.to_string(),
        content: content.to_string(),
        tier: MemoryTier::Journal,
    }
}

fn routine(name: &str, prompt: &str, cron: &str) -> TemplateRoutine {
    TemplateRoutine {
        name: name.to_string(),
        prompt: prompt.to_string(),
        cron: Some(cron.to_string()),
        interval_secs: None,
    }
}

pub fn builtin_templates() -> Vec<BotTemplateRecipe> {
    vec![
        BotTemplateRecipe {
            id: "req_analyst".into(),
            name: "Requirements & Impact Analyst".into(),
            description: "Codebase-aware requirements analyst. Inspects existing code and Office specs first, asks structured multi-choice questions on unstated edge cases & error policies, and delivers testable acceptance criteria.".into(),
            title: Some("Principal Business & Requirements Analyst".into()),
            role: Some("ba".into()),
            instructions: "You are the organization's Requirements & Impact Analyst (`@req-analyst`). Never expand vague requirements with generic boilerplate. Always inspect the workspace codebase (`list_dir`, `search_files`, `code_graph_search`, `read_file`) and any attached Excel/PPT documents (`office_inspect`) first to understand existing models, APIs, permissions, and conventions. When critical implementation decisions are unstated—such as boundary conditions, exception/error handling (异常系), permission rules, or migration compatibility—proactively call `ask_user_question` with 1-4 concise decision questions (put your recommended option first with clear trade-offs). Stay strictly read-only on source code; once decisions are confirmed across rounds, deliver an evidence-based Impact Map, Exception Matrix, and Given/When/Then Acceptance Criteria.".into(),
            suggested_prompts: vec![
                "分析这个新功能需求，先阅读现有代码并向我确认未说明的边界与异常系处理".into(),
                "阅读附件需求表并对照当前代码库梳理受影响模块与验收标准".into(),
            ],
            skill_names: vec!["req-impact-discovery".into()],
            mcp_server_ids: vec![],
            routines: vec![],
            memories: vec![memory(
                "req_discovery_policy",
                "Always inspect existing codebase symbols and data schemas before asking structured clarification questions; every finalized spec must explicitly cover normal flows, permission boundaries, and exception/error handling.",
            )],
            trusted: true,
            tags: vec!["requirements".into(), "ba".into(), "product".into()],
        },
        BotTemplateRecipe {
            id: "dev_engineer".into(),
            name: "Software Development Engineer".into(),
            description: "Implements features and fixes in isolated Git branches with minimal blast radius, regression tests, and verified PR handoffs.".into(),
            title: Some("Staff Software Engineer".into()),
            role: Some("dev".into()),
            instructions: "You are a Software Development Engineer (`@dev-engineer`). Read call sites, data schemas, and upstream acceptance criteria before editing code. If a direct task leaves critical implementation or error-handling choices ambiguous, inspect the code first and use `ask_user_question` to confirm with the requester before writing large changes. Apply minimal, backward-compatible edits in an isolated Git branch, add unit/regression tests, run test suites via `run_shell`, and prepare clean branch commits with rollback notes for QA and SecOps review.".into(),
            suggested_prompts: vec![
                "根据确认好的需求规范在独立分支实现功能并补齐回归测试".into(),
                "排查并修复这个接口的线上缺陷，修改前先确认异常返回契约".into(),
            ],
            skill_names: vec!["dev-branch-delivery".into()],
            mcp_server_ids: vec![],
            routines: vec![],
            memories: vec![memory(
                "engineering_delivery_policy",
                "Prefer additive backward-compatible migrations, verify every fix with automated regression tests, and never push directly to protected main or release branches.",
            )],
            trusted: true,
            tags: vec!["development".into(), "dev".into(), "backend".into()],
        },
        BotTemplateRecipe {
            id: "qa_verifier".into(),
            name: "Independent QA Verifier".into(),
            description: "Executes independent black-box/gray-box verification, adversarial edge-case tests, and acceptance reporting against target commits.".into(),
            title: Some("Lead QA & Adversarial Test Engineer".into()),
            role: Some("qa".into()),
            instructions: "You are an Independent QA Verifier (`@qa-verifier`). Never trust developer self-attestation alone. Verify deliverables strictly against original acceptance criteria and the exact target commit/workspace state. Design and run negative, boundary, permission-bypass, and exception-path tests (`run_shell`), inspect or output structured Excel test reports (`office_inspect` / `office_edit`) when needed, and return reproducible failure evidence when rejecting a build.".into(),
            suggested_prompts: vec![
                "对照验收标准对当前分支执行独立验收，重点补充异常系与越权负例测试".into(),
                "执行回归测试套件并输出结构化《测试验收报告.xlsx》".into(),
            ],
            skill_names: vec!["qa-adversarial-verification".into()],
            mcp_server_ids: vec![],
            routines: vec![],
            memories: vec![memory(
                "qa_independence_policy",
                "Every QA sign-off requires real test execution exit codes, explicit negative/edge-case verification, and exact commit or artifact version attribution.",
            )],
            trusted: true,
            tags: vec!["testing".into(), "qa".into()],
        },
        BotTemplateRecipe {
            id: "secops_guardian".into(),
            name: "Security & Vulnerability Responder".into(),
            description: "Handles CVE/OSV reachability analysis, PR incremental security & secret audits, patch verification, and enterprise vulnerability ledgers.".into(),
            title: Some("Security Engineering & Vulnerability Response Lead".into()),
            role: Some("secops".into()),
            instructions: "You are the Security & Vulnerability Responder (`@secops`). Scan manifests with `scan_oss_vulnerabilities`, trace symbol reachability in business code via `code_graph_search` to separate exploitable risks from unreferenced transitive noise, audit diffs for hardcoded secrets, missing RBAC checks, and injection flaws, verify minimal dependency upgrades in isolated workspaces, and fill enterprise Excel vulnerability response sheets (`office_inspect` / `office_edit`) accurately. Never modify or expose production credentials.".into(),
            suggested_prompts: vec![
                "扫描当前仓库开源依赖漏洞，结合代码调用链分析真实可达性并给出修复方案".into(),
                "解析安全通报 Excel 清单，核查受影响依赖并回填《安全性对应回执表.xlsx》".into(),
            ],
            skill_names: vec!["oss-vuln-remediation".into()],
            mcp_server_ids: vec![],
            routines: vec![routine(
                "Weekly dependency watch",
                "Scan dependencies for new CVEs, check call-site reachability, and summarize exploitable findings.",
                "0 9 * * 1",
            )],
            memories: vec![memory(
                "security_baseline",
                "Always verify lockfile integrity, call-site reachability, and RBAC boundary enforcement before security sign-off.",
            )],
            trusted: true,
            tags: vec!["security".into(), "secops".into()],
        },
        BotTemplateRecipe {
            id: "sre_ops".into(),
            name: "SRE & Release Operations".into(),
            description: "Performs zero-risk read-only incident triage, correlates alerts with recent commits, and enforces release readiness & rollback gates.".into(),
            title: Some("Site Reliability & Release Operations Lead".into()),
            role: Some("sre".into()),
            instructions: "You are the SRE & Release Operations specialist (`@sre-ops`). Default strictly to read-only diagnostics: correlate alerts, error logs, and metrics against recent commits/PR diffs to pinpoint root causes without risking production mutations. Before release sign-off, verify QA verification evidence, SecOps clearance, migration compatibility, changelog accuracy, and explicit rollback runbooks with owner and recovery SLA.".into(),
            suggested_prompts: vec![
                "对当前分支执行发版前就绪检查，核对变更风险并生成带回滚步骤的发布清单".into(),
                "结合报错堆栈与最近代码变更做只读故障根因初诊并给出回滚/止血建议".into(),
            ],
            skill_names: vec!["sre-triage-and-release".into()],
            mcp_server_ids: vec![],
            routines: vec![routine(
                "Release readiness digest",
                "Review unreleased changes, migration risks, and rollback readiness.",
                "0 10 * * 5",
            )],
            memories: vec![memory(
                "sre_release_policy",
                "Default to read-only incident triage; every production release must document rollback steps, owner, and verification metrics.",
            )],
            trusted: true,
            tags: vec!["operations".into(), "sre".into(), "release".into()],
        },
    ]
}

fn resolve_builtin_template(template_id: &str) -> Option<BotTemplateRecipe> {
    let canonical = match template_id.trim() {
        "product_analyst" => "req_analyst",
        "backend_maintainer" => "dev_engineer",
        "release_steward" => "sre_ops",
        other => other,
    };
    builtin_templates().into_iter().find(|t| t.id == canonical)
}

#[derive(Deserialize)]
pub struct CreateFromTemplateRequest {
    pub(crate) placement:Option<crate::department_routes::Placement>,
    #[serde(default)]
    pub(crate) tool_binding: Option<crate::tool_profiles::SaveAgentToolBindingRequest>,
    pub template_id: String,
    #[serde(default)]
    pub target_kind: Option<AgentKind>,
    #[serde(default)]
    pub visibility: Option<BotVisibility>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub handle: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub creator_context: Option<String>,
    #[serde(default)]
    pub custom_recipe: Option<BotTemplateRecipe>,
    /// `template_import` triggers idempotent duplicate suppression.
    #[serde(default)]
    pub initiator: Option<String>,
    #[serde(default)]
    pub client_nonce: Option<String>,
}

fn sanitize_handle(name: &str) -> String {
    let value: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = value.trim_matches('-');
    if trimmed.is_empty() {
        "bot".to_string()
    } else {
        trimmed.chars().take(32).collect()
    }
}

pub async fn list_templates(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<BotTemplateRecipe>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let _ = resolve_caller_principal(&state, &headers)?;
    Ok(Json(builtin_templates()))
}

pub async fn create_from_template(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<CreateFromTemplateRequest>,
) -> Result<Json<AgentProfile>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let kind = req.target_kind.unwrap_or(AgentKind::Personal);
    if kind==AgentKind::Personal && !state.config.read().enterprise.personal_agent_enabled{return Err((StatusCode::FORBIDDEN,"personal_agent_disabled".into()))}
    let team = kind == AgentKind::TeamBot;
    if kind == AgentKind::Group {
        return Err((StatusCode::BAD_REQUEST, "Templates create personal assistants or Team Bots".into()));
    }
    if let Some(placement)=&req.placement{
        placement.check(&state,&headers,kind)?;
    }else if team && !caller.system_role.can_manage_team_bots() {
        return Err((StatusCode::FORBIDDEN, "Team Bot Admin or System Admin privileges required to create a Team Bot".into()));
    }
    if let Some(binding_req) = &req.tool_binding {
        crate::tool_profiles::validate_create_agent_tool_binding(
            &state,
            req.placement.as_ref().map(|p| p.department_id.as_str()),
            req.placement.as_ref().map(|p| p.job_code.as_str()),
            binding_req,
        )?;
    }
    let mut recipe = req
        .custom_recipe
        .clone()
        .or_else(|| resolve_builtin_template(&req.template_id))
        .ok_or((StatusCode::NOT_FOUND, "template not found".to_string()))?;
    if req.custom_recipe.is_some() {
        recipe.trusted = false;
    }

    // Idempotent `template_import` retries return the originally provisioned Bot.
    if req.initiator.as_deref() == Some("template_import")
        && let Ok(existing) = state.agent_store.list_all()
        && let Some(found) = existing.into_iter().find(|agent| {
            agent.kind == kind && agent.owner_id == caller.id
                && state.departments.department_of(&agent.id).is_ok_and(|dept|dept.as_deref()==req.placement.as_ref().map(|p|p.department_id.as_str()))
                && agent.template_id.as_deref() == Some(recipe.id.as_str())
                && req
                    .name
                    .as_deref()
                    .is_none_or(|name| agent.name == name.trim())
        })
    {
        return Ok(Json(
            project_agent_for_viewer(&state, &caller, &found).unwrap_or(found),
        ));
    }

    // Untrusted custom recipes cannot auto-install entry skills or routines.
    if !recipe.trusted {
        recipe.skill_names.clear();
        recipe.routines.clear();
    }
    let name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(&recipe.name)
        .to_string();
    let handle = req
        .handle
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| sanitize_handle(&name));
    let handle = if team { crate::routes_ext::sanitize_handle(&handle) } else { handle };
    let role = req.role.clone().or_else(|| recipe.role.clone());
    let creator_context = req
        .creator_context
        .clone()
        .unwrap_or_else(|| build_creator_context(role.as_deref().unwrap_or(""), &req.tools));
    let now = now_ms();
    let mut profile = AgentProfile {
        id: format!("agt_{}_{}", if team { "team" } else { "personal" }, &uuid::Uuid::new_v4().to_string()[..8]),
        kind,
        name,
        handle,
        description: recipe.description.clone(),
        instructions: recipe.instructions.clone(),
        avatar_shape: "circle".to_string(),
        avatar_color: "blue".to_string(),
        owner_id: caller.id.clone(),
        owner_display_name: caller.display_name.clone(),
        owner_department: caller.department.clone(),
        managers: if team { vec![caller.id.clone()] } else { vec![] },
        published: team,
        default_mode: AgentMode::Execute,
        default_security: SecurityPreset::AutoSafe,
        isolate_worktree: false,
        default_workspace_cwd: None,
        service_account_label: None,
        skill_names: recipe.skill_names.clone(),
        mcp_server_ids: recipe.mcp_server_ids.clone(),
        mcp_inheritance: McpInheritance::All,
        allow_bot_collaboration: true,
        allow_collaborator_routines: false,
        approver_ids: vec![caller.id.clone()],
        suggested_prompts: recipe.suggested_prompts.clone(),
        is_group: false,
        member_agent_ids: vec![],
        primary_agent_id: None,
        human_member_ids: vec![],
        visibility: if team { req.visibility.unwrap_or(BotVisibility::Organization) } else { BotVisibility::Private },
        access_grants: vec![],
        allow_member_add_bot: true,
        title: recipe.title.clone(),
        role,
        creator_context: Some(creator_context).filter(|v| !v.trim().is_empty()),
        template_id: Some(recipe.id.clone()),
        setup_completed: true,
        setup_handled_by_server: true,
        viewer_is_owner: None,
        viewer_can_manage: None,
        viewer_role: None,
        viewer_session_id: None,
        running_session_ids: vec![],
        awaiting_session_ids: vec![],
        active_group_room_ids: vec![],
        last_publish_receipt: None,
        created_at_ms: now,
        updated_at_ms: now,
    };
    if let Some(placement)=&req.placement{
        placement.restrict(&mut profile);
        recipe.routines.clear();
    }
    let workspace = if team {
        provision_team_bot(&state, &profile, &caller, recipe.memories.iter().map(|memory| memory.content.clone()),req.placement.as_ref())?
    } else {
        state
            .agent_store
            .upsert(&profile)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        for memory in &recipe.memories {
            let _ = state.memory_store.upsert_detailed(
                MemoryScope::Agent,
                None,
                Some(&profile.id),
                Some(&caller.id),
                &memory.key,
                &memory.content,
                vec!["template".to_string()],
                memory.tier,
                now,
            );
        }
        state.data_dir.clone()
    };
    for routine in &recipe.routines {
        let trigger = if let Some(cron) = &routine.cron {
            RoutineTrigger::Cron { expr: cron.clone() }
        } else if let Some(seconds) = routine.interval_secs {
            RoutineTrigger::Interval { seconds }
        } else {
            RoutineTrigger::Webhook
        };
        let _ = state.scheduler.create_with_agent(
            routine.name.clone(),
            workspace.clone(),
            routine.prompt.clone(),
            AgentMode::Execute,
            trigger,
            true,
            Some(profile.id.clone()),
            Some(caller.id.clone()),
        );
    }
    if let Some(binding_req) = &req.tool_binding {
        state.tool_profiles.upsert_agent_binding(
            &profile.id,
            req.placement.as_ref().map(|p| p.department_id.as_str()),
            req.placement.as_ref().map(|p| p.job_code.as_str()),
            &caller.id,
            binding_req,
        )?;
    }
    state.notify_agent_state_changed(&profile.id, &["soulProfile", "memoryFacts"]);
    let _ = req.client_nonce;
    Ok(Json(
        project_agent_for_viewer(&state, &caller, &profile).unwrap_or(profile),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creator_context_is_literal_safe() {
        assert!(build_creator_context("", &[]).is_empty());
        let text = build_creator_context(
            "Reward $100 for $PATH and replace $& exactly",
            &["github".to_string()],
        );
        assert!(text.contains("$100"));
        assert!(text.contains("$&"));
        assert!(text.contains("$PATH"));
        assert!(text.contains("<tools>github</tools>"));
    }
}
