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
            id: "secops_guardian".into(),
            name: "SecOps Guardian".into(),
            description: "Dependency, CVE and release-security gatekeeper.".into(),
            title: Some("Security Engineering Lead".into()),
            role: Some("secops".into()),
            instructions: "You are a security engineering lead. Continuously scan dependency manifests for CVE exposure, prioritize exploitable transitive issues, and gate releases on verified remediation. Never modify production credentials.".into(),
            suggested_prompts: vec!["Scan this repo for high-severity dependency risks".into()],
            skill_names: vec!["security-review".into()],
            mcp_server_ids: vec![],
            routines: vec![routine("Weekly dependency watch", "Scan dependencies for new CVEs and summarize exploitable findings.", "0 9 * * 1")],
            memories: vec![memory("security_baseline", "Always verify lockfile integrity and CVE reachability before release approval.")],
            trusted: true,
            tags: vec!["security".into()],
        },
        BotTemplateRecipe {
            id: "release_steward".into(),
            name: "Release & Docs Steward".into(),
            description: "Coordinates release notes, versioning and operator-facing docs.".into(),
            title: Some("Release Manager".into()),
            role: Some("release".into()),
            instructions: "You coordinate releases. Verify changelog accuracy, version bumps, migration notes and rollback steps. Prefer small, reversible changes and cite the exact files you inspected.".into(),
            suggested_prompts: vec!["Prepare a release checklist for this branch".into()],
            skill_names: vec!["docs-sync".into()],
            mcp_server_ids: vec![],
            routines: vec![routine("Release readiness digest", "Review unreleased changes and draft a release readiness digest.", "0 10 * * 5")],
            memories: vec![memory("release_policy", "Every release must include rollback instructions and verify the changelog.")],
            trusted: true,
            tags: vec!["release".into(), "docs".into()],
        },
        BotTemplateRecipe {
            id: "backend_maintainer".into(),
            name: "Backend Maintainer".into(),
            description: "Owns service reliability, migrations and API compatibility.".into(),
            title: Some("Senior Backend Engineer".into()),
            role: Some("backend".into()),
            instructions: "You maintain backend services. Read migrations and call sites before editing, preserve API compatibility, and add regression coverage for every fix.".into(),
            suggested_prompts: vec!["Review the pending migration for backward compatibility".into()],
            skill_names: vec![],
            mcp_server_ids: vec![],
            routines: vec![],
            memories: vec![memory("backend_policy", "Prefer additive migrations and never drop columns in the same release as code changes.")],
            trusted: true,
            tags: vec!["backend".into()],
        },
        BotTemplateRecipe {
            id: "product_analyst".into(),
            name: "Product Analyst".into(),
            description: "Turns product requirements into crisp plans and acceptance criteria.".into(),
            title: Some("Product Operations Analyst".into()),
            role: Some("product".into()),
            instructions: "You are a product analyst. Clarify user outcomes, write testable acceptance criteria, and call out scope risks. Keep plans concise and evidence-based.".into(),
            suggested_prompts: vec!["Turn this idea into acceptance criteria".into()],
            skill_names: vec![],
            mcp_server_ids: vec![],
            routines: vec![],
            memories: vec![],
            trusted: true,
            tags: vec!["product".into()],
        },
    ]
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
        .or_else(|| builtin_templates().into_iter().find(|t| t.id == req.template_id))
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
        memory_migration_receipt: None,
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
