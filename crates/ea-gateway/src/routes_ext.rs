use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use ea_extensions::SkillRegistry;
use ea_protocol::{
    AgentKind, AttachmentRef, BotAccessGrant, BotAccessRole, BotVisibility, AgentMode, AgentProfile, AuthSessionInfo, BotSecretView, HookRuleRecord,
    InputAttachmentState, McpServerStatus, McpTransportSpec, MemoryRecord, MemoryScope, MemoryTier, PeerTaskSummary,
    PrincipalRecord, ProviderConfig, RoutineRecord, RoutineTrigger, SecurityPreset, SessionMeta,
    SkillDocument, SkillRecord, Submission, SystemRole, now_ms,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::GatewayState;
use crate::admin_routes::principal_profile_error;
use crate::agents::{ChangePasswordError, PrincipalProfilePatch};

pub fn session_read_allowed(
    state: &GatewayState,
    headers: &HeaderMap,
    caller: &PrincipalRecord,
    meta: &SessionMeta,
) -> bool {
    !meta.session_id.starts_with("bcw_")
        && (state.is_open_legacy_request(headers) || state.can_read_session(caller, meta))
}

pub(crate) fn actor_is_viewer(agent: &AgentProfile, caller: &PrincipalRecord) -> bool {
    agent.effective_role_for(caller) == Some(BotAccessRole::Viewer)
}

pub fn extract_caller_id(headers: &HeaderMap) -> String {
    headers
        .get("x-ea-principal")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("usr_alice")
        .to_string()
}

/// Resolves the authoritative authenticated principal from `X-EA-Session-Token` first,
/// falling back to `X-EA-Principal` when no session token header was supplied.
pub fn resolve_caller_principal(
    state: &GatewayState,
    headers: &HeaderMap,
) -> Result<PrincipalRecord, (StatusCode, String)> {
    if let Some(token) = headers
        .get("x-ea-session-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return state
            .agent_store
            .resolve_auth_session(token)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .map(|s| s.principal)
            .ok_or_else(|| (StatusCode::UNAUTHORIZED, "Invalid or expired session token".to_string()));
    }
    if headers.contains_key("x-ea-session-token") || state.mcp_hub.has_private_history() {
        return Err((StatusCode::UNAUTHORIZED, "Employee sign-in is required".into()));
    }
    let caller_id = extract_caller_id(headers);
    if caller_id.starts_with("service:") {
        return Err((StatusCode::UNAUTHORIZED, "Service principals are internal only".into()));
    }
    Ok(state.agent_store.resolve_principal(&caller_id))
}

// ===========================================================================
// Employee Directory Authentication (Local SQLite & External HR/SSO Directory Hook)
// ===========================================================================

#[derive(Deserialize)]
pub struct LoginRequest {
    pub employee_id: String,
    pub password: String,
    #[serde(default = "default_true")]
    pub remember_me: bool,
}

#[derive(Deserialize)]
struct ExternalDirectoryAuthResponse {
    #[serde(default)]
    pub ok: bool,
    pub id: Option<String>,
    pub employee_id: Option<String>,
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub role_title: Option<String>,
    pub department: Option<String>,
    pub location: Option<String>,
    pub manager_name: Option<String>,
    pub system_role: Option<SystemRole>,
}

fn external_directory_auth_url() -> Option<String> {
    std::env::var("EA_DIRECTORY_AUTH_URL").ok()
        .map(|url| url.trim().to_string()).filter(|url| !url.is_empty())
}

/// Authenticates an employee by Employee ID + password against `EA_DIRECTORY_AUTH_URL`
/// (if configured) or the local SQLite employee directory, provisions their personal Boro
/// assistant profile if missing, and returns an `AuthSessionInfo` with authoritative RBAC capabilities.
pub async fn login_handler(
    State(state): State<Arc<GatewayState>>,
    Json(req): Json<LoginRequest>,
) -> Result<Json<AuthSessionInfo>, (StatusCode, String)> {
    let account = req.employee_id.trim();
    if account.is_empty() || req.password.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Employee ID and password are required".to_string(),
        ));
    }

    let (principal, source) = if let Some(ext_url) = external_directory_auth_url() {
        let client = xai_grok_extra_ca::build_reqwest_client(|b| {
            b.timeout(std::time::Duration::from_secs(5))
        })
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
        let resp = client
            .post(&ext_url)
            .json(&json!({ "employee_id": account, "password": req.password }))
            .send()
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Directory service error: {e}")))?;
        if !resp.status().is_success() {
            return Err((
                StatusCode::UNAUTHORIZED,
                "Invalid employee ID or password".to_string(),
            ));
        }
        let ext: ExternalDirectoryAuthResponse = resp
            .json()
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Invalid directory response: {e}")))?;
        if !ext.ok {
            return Err((
                StatusCode::UNAUTHORIZED,
                "Invalid employee ID or password".to_string(),
            ));
        }
        let emp_id = ext.employee_id.unwrap_or_else(|| account.to_string());
        let id = ext
            .id
            .unwrap_or_else(|| format!("usr_{}", sanitize_handle(&emp_id)));
        let profile = PrincipalRecord {
            id,
            employee_id: emp_id.clone(),
            display_name: ext.display_name.unwrap_or_else(|| emp_id.clone()),
            email: ext
                .email
                .unwrap_or_else(|| format!("{}@enterprise.local", emp_id.to_ascii_lowercase())),
            role_title: ext.role_title.unwrap_or_else(|| "Employee".to_string()),
            department: ext.department.unwrap_or_default(),
            location: ext.location.unwrap_or_default(),
            manager_name: ext.manager_name.unwrap_or_default(),
            system_role: ext.system_role.unwrap_or(SystemRole::Member),
        };
        // Never turn a directory password into a reusable local credential.
        let local_secret = uuid::Uuid::new_v4().to_string();
        state
            .agent_store
            .upsert_principal_with_password(&profile, Some(&local_secret))
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        (profile, "external_directory")
    } else {
        let matched = state
            .agent_store
            .authenticate_local(account, &req.password)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or_else(|| {
                (
                    StatusCode::UNAUTHORIZED,
                    "工号或密码不正确".to_string(),
                )
            })?;
        (matched, "local_sqlite")
    };

    ensure_personal_assistant_for_principal(&state, &principal)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let session = if source == "external_directory" {
        state.agent_store.create_auth_session(&principal.id, req.remember_me, source)
            .map(Some)
    } else {
        state.agent_store.create_local_auth_session(&principal.id, req.remember_me, &req.password)
    }.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::UNAUTHORIZED, "工号或密码不正确".into()))?;
    Ok(Json(session))
}

pub(crate) fn ensure_personal_assistant_for_principal(
    state: &GatewayState,
    principal: &PrincipalRecord,
) -> anyhow::Result<()> {
    if !state.config.read().enterprise.personal_agent_enabled{return Ok(())}
    let existing = state.agent_store.list_visible_for(&principal.id)?;
    if existing.iter().any(|a| a.kind == AgentKind::Personal) {
        return Ok(());
    }
    let now = now_ms();
    let personal_id = if principal.id == "usr_alice" {
        "agt_personal_muse".to_string()
    } else {
        format!("agt_personal_{}", principal.id)
    };
    let profile = AgentProfile {
        id: personal_id,
        kind: AgentKind::Personal,
        name: "Boro · 波拉桑".to_string(),
        handle: "boro".to_string(),
        description: "你的贴身智能助手，像真人伙伴一样陪你自然交流、查阅资料、沉淀长期记忆与安排定时任务。".to_string(),
        instructions: "你是 Boro（波拉桑），用户的私人智能助手。请用自然、真诚、简练的语气像真人助手一样交流：在后台静默完成文件查阅、记忆检索与保存（memory_save）、定时任务编排（schedule_routine）与各类操作，不在正文中暴露底层工具调用细节。".to_string(),
        avatar_shape: "boro".to_string(),
        avatar_color: "cobalt".to_string(),
        owner_id: principal.id.clone(),
        owner_display_name: principal.display_name.clone(),
        owner_department: principal.department.clone(),
        managers: vec![],
        published: false,
        default_mode: AgentMode::Execute,
        default_security: SecurityPreset::AutoSafe,
        isolate_worktree: false,
        default_workspace_cwd: None,
        service_account_label: None,
        skill_names: std::iter::once("daily-workspace-briefing".to_string())
            .chain(ea_extensions::skills::office_skill_names(&state.data_dir,true,true)).collect(),
        mcp_server_ids: vec![],
        mcp_inheritance: ea_protocol::McpInheritance::default(),
        allow_bot_collaboration: true,
        allow_collaborator_routines: false,
        approver_ids: vec![principal.id.clone()],
        suggested_prompts: vec![
            "帮我整理今天的工作简报与待办事项".to_string(),
            "每天早上 9 点帮我汇总项目动态并提醒我".to_string(),
            "帮我查阅当前工作区的核心架构并总结要点".to_string(),
        ],
        is_group: false,
        member_agent_ids: vec![],
        primary_agent_id: None,
        human_member_ids: vec![],
        visibility: BotVisibility::Private,
        access_grants: vec![],
        allow_member_add_bot: true,
        title: None,
        role: None,
        creator_context: None,
        template_id: None,
        setup_completed: false,
        setup_handled_by_server: false,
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
    state.agent_store.upsert(&profile)
}

pub async fn auth_me_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<AuthSessionInfo>, (StatusCode, String)> {
    let token = headers
        .get("x-ea-session-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(tok) = token {
        let mut info = state
            .agent_store
            .resolve_auth_session(tok)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or_else(|| (StatusCode::UNAUTHORIZED, "Session expired".to_string()))?;
        if info.source == "session_token" && external_directory_auth_url().is_some() {
            info.source = "external_directory".into();
        }
        return Ok(Json(info));
    }

    if let Some(pid) = headers
        .get("x-ea-principal")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let principal = state.agent_store.resolve_principal(pid);
        let capabilities = state.agent_store.compute_capabilities(&principal);
        let now = now_ms();
        return Ok(Json(AuthSessionInfo {
            session_token: String::new(),
            principal,
            capabilities,
            remember_me: false,
            issued_at_ms: now,
            expires_at_ms: now,
            source: "header_principal".to_string(),
        }));
    }

    Err((
        StatusCode::UNAUTHORIZED,
        "Authentication required".to_string(),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatchMyProfileRequest {
    pub email: Option<String>,
    pub display_name: Option<String>,
    pub location: Option<String>,
}

pub async fn patch_my_profile(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<PatchMyProfileRequest>,
) -> Result<Json<PrincipalRecord>, (StatusCode, String)> {
    // The legacy caller header cannot authorize a change to an employee's mailbox identity.
    let signed_in = headers.get("x-ea-session-token")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|token| !token.trim().is_empty());
    if !state.is_authorized(&headers, None) || !signed_in {
        return Err((StatusCode::UNAUTHORIZED, "Employee sign-in is required".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let (updated, _) = state.agent_store.patch_principal(
        &caller.id,
        PrincipalProfilePatch {
            email: req.email,
            display_name: req.display_name,
            location: req.location,
            ..Default::default()
        }
    ).map_err(principal_profile_error)?;
    state.notify_permissions_updated(&updated.id, "profile_updated");
    Ok(Json(updated))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeMyPasswordRequest {
    current_password: String,
    new_password: String,
}

pub(crate) fn signed_in_token(headers: &HeaderMap) -> Option<&str> {
    headers.get("x-ea-session-token").and_then(|value| value.to_str().ok())
        .map(str::trim).filter(|token| !token.is_empty())
}

pub async fn change_my_password(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<ChangeMyPasswordRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let token = signed_in_token(&headers).filter(|_| state.is_authorized(&headers, None))
        .ok_or((StatusCode::UNAUTHORIZED, "Employee sign-in is required".into()))?;
    let session = state.agent_store.resolve_auth_session(token)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Could not verify sign-in".into()))?
        .ok_or((StatusCode::UNAUTHORIZED, "Invalid or expired session token".into()))?;
    if session.source == "external_directory"
        || external_directory_auth_url().is_some()
    {
        return Err((StatusCode::CONFLICT, "Password is managed by external enterprise directory".into()));
    }
    let revoked = state.agent_store.change_own_password(
        &session.principal.id, token, &req.current_password, &req.new_password,
    ).map_err(|error| {
        let status = match error {
            ChangePasswordError::NotFound => StatusCode::NOT_FOUND,
            ChangePasswordError::InvalidSession => StatusCode::UNAUTHORIZED,
            ChangePasswordError::Storage(_) => return (StatusCode::INTERNAL_SERVER_ERROR, "Could not update password".into()),
            _ => StatusCode::BAD_REQUEST,
        };
        (status, error.to_string())
    })?;
    if let Err(error) = state.audit_store.record(
        "auth", &session.principal.id, "auth", &session.principal.id, "change_own_password", "self-service credential update",
    ) {
        tracing::error!(%error, "Could not record password change audit event");
    }
    state.notify_permissions_updated(&session.principal.id, "password_changed");
    Ok(Json(json!({ "ok": true, "revoked_other_sessions": revoked })))
}

pub async fn logout_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    if let Some(token) = headers
        .get("x-ea-session-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = state.agent_store.revoke_auth_session(token);
    }
    Ok(Json(json!({ "ok": true })))
}

// ===========================================================================
// Routines & Inbound Webhooks
// ===========================================================================

#[derive(Deserialize)]
pub struct RoutineQuery {
    pub agent_id: Option<String>,
}

#[derive(Deserialize)]
pub struct CreateRoutineRequest {
    pub name: String,
    pub cwd: PathBuf,
    pub prompt: String,
    #[serde(default)]
    pub mode: AgentMode,
    pub trigger: RoutineTrigger,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub agent_id: Option<String>,
    #[serde(default)]
    pub origin_session_id: Option<String>,
    #[serde(default)]
    pub notify_on_complete: Option<bool>,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
pub struct ToggleRoutineRequest {
    pub enabled: bool,
}

#[derive(Serialize)]
pub struct TriggerRoutineResponse {
    pub routine_id: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cooldown_or_running: bool,
}

/// Read-only projection of the next scheduled execution. Never claims a trigger.
#[derive(Serialize)]
pub struct RoutinePreview {
    #[serde(flatten)]
    record: RoutineRecord,
    timezone: String,
    budget: RoutineBudget,
    dry_run: RoutinePlan,
}

#[derive(Serialize)]
struct RoutineBudget {
    context_tokens: u64,
    output_tokens: u32,
}

#[derive(Serialize)]
struct RoutinePlan {
    workflow: Option<String>,
    draining: bool,
    manual_allowed: bool,
}

pub async fn list_routines(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<RoutineQuery>,
) -> Result<Json<Vec<RoutinePreview>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let mut list = state
        .scheduler
        .list_for_agent(q.agent_id.as_deref())
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    list.retain(|routine| {
        if routine.created_by.as_deref() == Some(caller.id.as_str())
            || caller.system_role.can_configure_system()
        {
            return true;
        }
        match routine.agent_id.as_deref() {
            Some(aid) => state
                .agent_store
                .get(aid)
                .ok()
                .flatten()
                .is_some_and(|agent| agent.is_visible_to_principal(&caller)),
            None => false,
        }
    });
    for routine in &mut list {
        let creator = routine
            .created_by
            .as_deref()
            .map(|id| state.agent_store.resolve_principal(id));
        routine.run_as_display_name = creator.as_ref().map(|p| p.display_name.clone());
        routine.run_as_is_viewer = Some(
            routine.created_by.as_deref() == Some(caller.id.as_str()),
        );
        let agent = routine
            .agent_id
            .as_deref()
            .and_then(|aid| state.agent_store.get(aid).ok().flatten());
        let role = agent.as_ref().and_then(|a| a.effective_role_for(&caller));
        let manager = role == Some(BotAccessRole::Owner)
            || role == Some(BotAccessRole::Manager);
        let collaborator_routine_access = agent.as_ref().is_some_and(|a| {
            a.allow_collaborator_routines && role == Some(BotAccessRole::Collaborator)
        });
        let creator_self = routine.created_by.as_deref() == Some(caller.id.as_str());
        routine.viewer_can_trigger = Some(
            role != Some(BotAccessRole::Viewer)
                && (manager || collaborator_routine_access || creator_self),
        );
        routine.viewer_can_toggle = Some(manager || creator_self);
        routine.viewer_can_delete = Some(manager || creator_self);
    }
    let config = state.config.read();
    let mut previews = Vec::with_capacity(list.len());
    for record in list {
        let when = record
            .next_run_ms
            .and_then(chrono::DateTime::from_timestamp_millis)
            .unwrap_or_else(chrono::Utc::now)
            .with_timezone(&chrono::Local);
        let binding = state
            .workflows
            .get_routine_binding(&record.id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let draining = state.is_draining();
        previews.push(RoutinePreview {
            timezone: format!("UTC{}", when.format("%:z")),
            budget: RoutineBudget {
                context_tokens: config
                    .provider
                    .context_window
                    .min(config.inference.task_context_tokens.into()),
                output_tokens: config
                    .provider
                    .max_output_tokens
                    .min(config.inference.task_output_tokens),
            },
            dry_run: RoutinePlan {
                workflow: binding.map(|b| format!("{} v{}", b.definition_id, b.definition_version)),
                draining,
                manual_allowed: record.viewer_can_trigger == Some(true) && !draining,
            },
            record,
        });
    }
    Ok(Json(previews))
}

pub async fn create_routine(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<CreateRoutineRequest>,
) -> Result<Json<RoutineRecord>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let caller_id = caller.id.clone();
    if let Some(aid) = &req.agent_id
        && let Ok(Some(agent)) = state.agent_store.get(aid)
        && agent.kind == AgentKind::TeamBot
        && !agent.allow_collaborator_routines
        && !agent.can_manage_by(&caller)
    {
        return Err((
            StatusCode::FORBIDDEN,
            "Collaborator automation creation is disabled for this Team Bot".to_string(),
        ));
    }
    let rec = state
        .scheduler
        .create_full(
            req.name,
            req.cwd,
            req.prompt,
            req.mode,
            req.trigger,
            req.enabled,
            req.agent_id,
            Some(caller_id),
            req.origin_session_id,
            req.notify_on_complete.unwrap_or(true),
        )
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    state.notify_agent_state_changed(rec.agent_id.as_deref().unwrap_or("*"), &["routines"]);
    Ok(Json(rec))
}

fn can_manage_routine(
    state: &GatewayState,
    caller: &PrincipalRecord,
    routine: &RoutineRecord,
) -> bool {
    if caller.system_role.can_configure_system() {
        return true;
    }
    if routine.created_by.as_deref() == Some(caller.id.as_str()) {
        return true;
    }
    if let Some(aid) = routine.agent_id.as_deref()
        && let Ok(Some(agent)) = state.agent_store.get(aid)
    {
        return matches!(
            agent.effective_role_for(caller),
            Some(BotAccessRole::Owner | BotAccessRole::Manager)
        );
    }
    false
}

pub async fn patch_routine(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ToggleRoutineRequest>,
) -> Result<Json<RoutineRecord>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let routine = state
        .scheduler
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "routine not found".to_string()))?;
    if !can_manage_routine(&state, &caller, &routine) {
        return Err((StatusCode::FORBIDDEN, "not permitted to toggle this routine".to_string()));
    }
    let updated = state
        .scheduler
        .set_enabled(&id, req.enabled)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "routine not found".to_string()))?;
    state.notify_agent_state_changed(updated.agent_id.as_deref().unwrap_or("*"), &["routines"]);
    Ok(Json(updated))
}

pub async fn delete_routine(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let routine = state
        .scheduler
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "routine not found".to_string()))?;
    if !can_manage_routine(&state, &caller, &routine) {
        return Err((StatusCode::FORBIDDEN, "not permitted to delete this routine".to_string()));
    }
    let deleted = state
        .scheduler
        .delete(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.notify_agent_state_changed(routine.agent_id.as_deref().unwrap_or("*"), &["routines"]);
    Ok(Json(json!({ "deleted": deleted })))
}

pub async fn run_routine_now(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<TriggerRoutineResponse>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let routine = state
        .scheduler
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "routine not found".to_string()))?;
    if routine.agent_id.is_none() && !can_manage_routine(&state, &caller, &routine) {
        return Err((StatusCode::FORBIDDEN, "not permitted to trigger this routine".to_string()));
    }
    if let Some(aid) = routine.agent_id.as_deref()
        && let Some(agent) = state
            .agent_store
            .get(aid)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    {
        let role = agent.effective_role_for(&caller);
        let manager = matches!(role, Some(BotAccessRole::Owner | BotAccessRole::Manager));
        let collaborator_ok = matches!(role, Some(BotAccessRole::Collaborator))
            && agent.allow_collaborator_routines;
        if role == Some(BotAccessRole::Viewer)
            || (!manager
                && !collaborator_ok
                && routine.created_by.as_deref() != Some(caller.id.as_str()))
        {
            return Err((
                StatusCode::FORBIDDEN,
                "not permitted to trigger this routine".to_string(),
            ));
        }
    }

    let key = (
        routine.agent_id.clone().unwrap_or_else(|| "global".to_string()),
        id.clone(),
    );
    let now = now_ms();
    if let Some(entry) = state.routine_manual_runs.get(&key) {
        let (last_ms, active_sid) = (entry.0, entry.1.clone());
        let still_running = active_sid
            .as_deref()
            .and_then(|sid| state.sessions.get(sid).map(|h| h.is_turn_active()))
            .unwrap_or(false);
        if now - last_ms < 3_000 || still_running {
            return Ok(Json(TriggerRoutineResponse {
                routine_id: id,
                session_id: active_sid.unwrap_or_default(),
                cooldown_or_running: true,
            }));
        }
    }
    state.routine_manual_runs.insert(key.clone(), (now, None));

    let exec: Arc<dyn ea_scheduler::RoutineExecutor> = state.clone();
    let session_id = state
        .scheduler
        .trigger_now(&id, &exec, "manual", None)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    state
        .routine_manual_runs
        .insert(key, (now_ms(), Some(session_id.clone())));
    Ok(Json(TriggerRoutineResponse {
        routine_id: id,
        session_id,
        cooldown_or_running: false,
    }))
}

/// Public inbound webhook endpoint authenticated via per-routine `webhook_secret`
/// (`Authorization: Bearer <secret>` or `X-Webhook-Secret: <secret>`).
pub async fn inbound_webhook(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Bytes,
) -> Result<Json<TriggerRoutineResponse>, (StatusCode, String)> {
    let routine = state
        .scheduler
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "routine not found".to_string()))?;

    let presented = headers
        .get("x-webhook-secret")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .or_else(|| {
            headers
                .get(axum::http::header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.strip_prefix("Bearer "))
                .map(str::trim)
        });

    if presented != Some(routine.webhook_secret.as_str()) {
        return Err((StatusCode::UNAUTHORIZED, "invalid webhook secret".to_string()));
    }

    let payload_text = String::from_utf8_lossy(&body).trim().to_string();
    let prompt_override = if payload_text.is_empty() {
        None
    } else {
        Some(format!(
            "{}\n\n<webhook_payload>\n{}\n</webhook_payload>",
            routine.prompt, payload_text
        ))
    };

    let exec: Arc<dyn ea_scheduler::RoutineExecutor> = state.clone();
    let session_id = state
        .scheduler
        .trigger_now(&id, &exec, "webhook", prompt_override)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(TriggerRoutineResponse {
        routine_id: id,
        session_id,
        cooldown_or_running: false,
    }))
}

// ===========================================================================
// MCP Connectors
// ===========================================================================

#[derive(Deserialize)]
pub struct UpsertMcpRequest {
    pub id: Option<String>,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub spec: McpTransportSpec,
}

pub async fn list_mcp_servers(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<McpServerStatus>>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let list = state
        .mcp_hub
        .list_statuses()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(list.into_iter().map(|mut status| {
        status.server = status.server.redacted();
        status
    }).collect()))
}

pub async fn upsert_mcp_server(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<UpsertMcpRequest>,
) -> Result<Json<McpServerStatus>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required to modify MCP servers".to_string(),
        ));
    }
    let mut status = state
        .mcp_hub
        .upsert_and_connect(req.id, req.name, req.enabled, req.spec)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    state.notify_agent_state_changed("*", &["integrations"]);
    status.server = status.server.redacted();
    Ok(Json(status))
}

pub async fn refresh_mcp_server(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<McpServerStatus>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required".to_string(),
        ));
    }
    let mut status = state
        .mcp_hub
        .refresh_server(&id)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    state.notify_agent_state_changed("*", &["integrations"]);
    status.server = status.server.redacted();
    Ok(Json(status))
}

/// Runs a live connectivity probe, handshake latency measurement, and OAuth status check.
pub async fn doctor_mcp_server(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<ea_protocol::McpDoctorReport>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required".to_string(),
        ));
    }
    let report = state
        .mcp_hub
        .doctor(&id)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(report))
}

/// Returns OAuth / Bearer credential connection status for an MCP server.
pub async fn oauth_mcp_server(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let report = state
        .mcp_hub
        .oauth_status(&id)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(report))
}

pub async fn delete_mcp_server(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required to delete MCP servers".to_string(),
        ));
    }
    let deleted = state
        .mcp_hub
        .remove_server(&id)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.notify_agent_state_changed("*", &["integrations"]);
    Ok(Json(json!({ "deleted": deleted })))
}

// ===========================================================================
// Active Memory, Skills & Lifecycle Hooks
// ===========================================================================

#[derive(Deserialize)]
pub struct MemoryQuery {
    pub exact: Option<String>,
    pub workspace_cwd: Option<PathBuf>,
    pub agent_id: Option<String>,
    pub q: Option<String>,
}

#[derive(Deserialize)]
pub struct UpsertMemoryRequest {
    #[serde(default)]
    pub scope: MemoryScope,
    pub workspace_cwd: Option<PathBuf>,
    pub agent_id: Option<String>,
    pub key: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub tier: MemoryTier,
    #[serde(default)]
    pub learned_at_ms: i64,
}

fn require_memory_scope(state: &GatewayState, caller: &PrincipalRecord, agent: Option<&str>, cwd: Option<&Path>)
    -> Result<(), StatusCode> {
    if !state.departments.has_jobs() { return Ok(()); }
    if let Some(id) = agent
        && let Some(dept) = state.departments.department_of(id).map_err(|_|StatusCode::FORBIDDEN)?
        && !state.departments.active_member(&dept,id,&caller.id)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if let Some(root)=cwd {
        let meta=crate::WorkspaceResolver(state).readable(caller,None,Some(root)).ok_or(StatusCode::FORBIDDEN)?;
        if agent.is_some() && meta.agent_id.as_deref()!=agent { return Err(StatusCode::FORBIDDEN); }
    }
    Ok(())
}

pub async fn list_memories(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<MemoryQuery>,
) -> Result<Json<Vec<MemoryRecord>>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let caller = resolve_caller_principal(&state, &headers).map_err(|(status, _)| status)?;
    require_memory_scope(&state,&caller,q.agent_id.as_deref(),q.workspace_cwd.as_deref())?;
    if let Some(agent_id) = q.agent_id.as_deref() {
        let visible = state
            .agent_store
            .get(agent_id)
            .ok()
            .flatten()
            .is_some_and(|agent| agent.is_visible_to_principal(&caller));
        if !visible {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let rows = if let Some(exact) = q.exact.as_deref() {
        if exact.trim().is_empty() || exact.len() > 1024 {
            return Err(StatusCode::BAD_REQUEST);
        }
        state.memory_store.lookup_for_context_scoped(
            q.workspace_cwd.as_deref(), q.agent_id.as_deref(), &caller.id, exact,
        )
    } else if let Some(query_str) = q.q.as_deref().filter(|s| !s.trim().is_empty()) {
        state.memory_store.search_for_context_scoped(
            query_str,
            q.workspace_cwd.as_deref(),
            q.agent_id.as_deref(),
            Some(&caller.id),
            100,
        )
    } else {
        state.memory_store.list_for_context_scoped(
            q.workspace_cwd.as_deref(),
            q.agent_id.as_deref(),
            Some(&caller.id),
            100,
        )
    }
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(rows))
}

pub async fn upsert_memory(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<UpsertMemoryRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    require_memory_scope(&state,&caller,req.agent_id.as_deref(),req.workspace_cwd.as_deref())
        .map_err(|status|(status,"Memory access denied".to_string()))?;
    let mut req = req;
    if let Some(aid) = req.agent_id.clone()
        && let Ok(Some(target_agent)) = state.agent_store.get(&aid)
    {
        if matches!(target_agent.kind, AgentKind::TeamBot | AgentKind::Group)
            && !target_agent.can_manage_by(&caller)
        {
            return Err((
                StatusCode::FORBIDDEN,
                "Only System Administrators or designated Team Bot / Group Managers may edit shared memory".to_string(),
            ));
        }
        if target_agent.kind == AgentKind::Group {
            req.scope = MemoryScope::Agent;
            req.agent_id = Some(crate::group_room::group_boro_scope_id(&target_agent.id));
        }
    }
    if req.scope == MemoryScope::Agent
        && let Some(aid) = req.agent_id.as_deref()
    {
        let agent = state
            .agent_store
            .get(aid)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or((StatusCode::NOT_FOUND, "target agent not found".to_string()))?;
        if actor_is_viewer(&agent, &caller) {
            return Err((StatusCode::FORBIDDEN, "Viewer access is read-only".to_string()));
        }
        if !agent.can_manage_by(&caller) {
            if agent.kind != AgentKind::TeamBot {
                return Err((StatusCode::FORBIDDEN, "no access to target agent memory".to_string()));
            }
            let proposal = crate::review_routes::enqueue_memory_proposal(
                &state,
                aid,
                &caller,
                &req.key,
                &req.content,
                req.tags.clone(),
                None,
            )
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
            return Ok(Json(json!({
                "pending_review": proposal,
                "message": "Shared memory proposal submitted for Owner/Manager review"
            })));
        }
    }
    let rec = state
        .memory_store
        .upsert_detailed(
            req.scope,
            if req.scope == MemoryScope::User {
                None
            } else {
                req.workspace_cwd.as_deref()
            },
            req.agent_id.as_deref(),
            Some(&caller.id),
            &req.key,
            &req.content,
            req.tags,
            req.tier,
            req.learned_at_ms,
        )
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    if let Some(agent_id) = req.agent_id.as_deref() {
        if req.scope == MemoryScope::Agent {
            let _ = state.memory_store.bump_team_context_summary(agent_id);
        }
        state.notify_agent_state_changed(agent_id, &["memoryFacts", "teamSummary", "memoryDoc"]);
    } else {
        state.notify_agent_state_changed("*", &["memoryFacts", "teamSummary", "memoryDoc"]);
    }
    Ok(Json(json!(rec)))
}

#[derive(Deserialize)]
pub struct PromoteMemoryRequest {
    pub agent_id: String,
}

/// Promotes a Personal or Workspace memory entry into a shared Team Bot's operational memory.
pub async fn promote_memory(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PromoteMemoryRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&req.agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "target agent not found".to_string()))?;
    if !agent.is_visible_to_principal(&caller) {
        return Err((StatusCode::FORBIDDEN, "no access to target agent".to_string()));
    }
    if actor_is_viewer(&agent, &caller) {
        return Err((StatusCode::FORBIDDEN, "Viewer access is read-only".to_string()));
    }
    let source = state
        .memory_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "memory not found".to_string()))?;
    if ea_extensions::memory::contains_credential_pattern(&source.content)
        || source.tags.iter().any(|tag| {
            matches!(
                tag.trim().to_ascii_lowercase().as_str(),
                "personal" | "private"
            )
        })
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "credential-like or private memories cannot be promoted".to_string(),
        ));
    }
    if source.scope == MemoryScope::User
        && source.author_id.as_deref() != Some(caller.id.as_str())
    {
        return Err((StatusCode::FORBIDDEN, "cannot promote another employee's private memory".to_string()));
    }
    if !agent.can_manage_by(&caller) {
        if agent.kind != AgentKind::TeamBot {
            return Err((StatusCode::FORBIDDEN, "only Team Bot collaborators can propose shared memory".to_string()));
        }
        let proposal = crate::review_routes::enqueue_memory_proposal(
            &state,
            &req.agent_id,
            &caller,
            &source.key,
            &source.content,
            source.tags.clone(),
            None,
        )
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        return Ok(Json(json!({
            "pending_review": proposal,
            "message": "Shared memory proposal submitted for Owner/Manager review"
        })));
    }
    let rec = state
        .memory_store
        .promote_to_agent(&id, &req.agent_id, Some(&caller.id))
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let _ = state
        .memory_store
        .bump_team_context_summary(&req.agent_id);
    state.notify_agent_state_changed(&req.agent_id, &["memoryFacts", "teamSummary", "memoryDoc", "reviews"]);
    Ok(Json(json!(rec)))
}

#[derive(Deserialize)]
pub struct ForgetMemoryQuery {
    pub private_revision: Option<i64>,
}

pub async fn delete_memory(
    Query(query): Query<ForgetMemoryQuery>,
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let caller = resolve_caller_principal(&state, &headers).map_err(|(status, _)| status)?;
    let existing = state.memory_store.get(&id).ok().flatten();
    if let Some(record) = existing.as_ref() {
        if record.scope == MemoryScope::User
            && record.author_id.as_deref() != Some(caller.id.as_str())
        {
            return Err(StatusCode::FORBIDDEN);
        }
        if record.scope == MemoryScope::Agent
            && let Some(agent_id) = record.agent_id.as_deref()
        {
            let managed = state
                .agent_store
                .get(agent_id)
                .ok()
                .flatten()
                .is_some_and(|agent| agent.can_manage_by(&caller));
            let group_managed = agent_id
                .strip_prefix(crate::group_room::GROUP_BORO_PREFIX)
                .and_then(|gid| state.agent_store.get(gid).ok().flatten())
                .is_some_and(|group| group.can_manage_by(&caller));
            if !managed && !group_managed {
                return Err(StatusCode::FORBIDDEN);
            }
        }
    }
    let deleted = if let Some(revision) = query.private_revision {
        state.memory_store.forget_private_revision(&caller.id, &id, revision)
    } else {
        state.memory_store.delete(&id)
    }.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if deleted && let Some(record) = existing {
        if record.scope == MemoryScope::User {
            state.notify_agent_state_changed(record.agent_id.as_deref().unwrap_or("*"), &["memoryFacts"]);
            return Ok(Json(json!({ "deleted": true })));
        }
        if let Some(agent_id) = record.agent_id.as_deref() {
            let prose = state
                .memory_store
                .render_deterministic_summary(agent_id)
                .unwrap_or_default();
            let model = state.config.read().provider.model.clone();
            let _ = state
                .memory_store
                .upsert_team_context_summary(agent_id, &prose, &model);
            let target = agent_id
                .strip_prefix(crate::group_room::GROUP_BORO_PREFIX)
                .unwrap_or(agent_id);
            state.notify_agent_state_changed(target, &["memoryFacts", "teamSummary", "memoryDoc"]);
        } else {
            state.notify_agent_state_changed("*", &["memoryFacts", "teamSummary", "memoryDoc"]);
        }
    }
    Ok(Json(json!({ "deleted": deleted })))
}

#[derive(Deserialize)]
pub struct SkillQuery {
    pub workspace_cwd: Option<PathBuf>,
}

#[derive(Deserialize)]
pub struct SaveSkillRequest {
    pub name: String,
    pub title: Option<String>,
    pub description: String,
    pub instructions: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub allowed_job_codes: Vec<String>,
    #[serde(default)]
    pub required_tools: Vec<String>,
    #[serde(default)]
    pub create_only: bool,
}

#[derive(Deserialize)]
pub struct PreviewSkillRequest {
    pub filename: String,
    pub content: String,
}

pub async fn list_skills(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<SkillQuery>,
) -> Result<Json<Vec<SkillRecord>>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(Json(SkillRegistry::list_skills(
        &state.data_dir,
        q.workspace_cwd.as_deref(),
    )))
}

fn require_skill_admin(state: &GatewayState, headers: &HeaderMap) -> Result<(), (StatusCode, String)> {
    if !state.is_authorized(headers, None)
        || headers.get("x-ea-session-token")
            .and_then(|value| value.to_str().ok())
            .is_none_or(|token| token.trim().is_empty())
    {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(state, headers)?;
    if !caller.system_role.can_manage_skills() && !state.agent_store.manages_any_team_bot(&caller) {
        return Err((
            StatusCode::FORBIDDEN,
            "Only Bot administrators and System Admins may manage skills".to_string(),
        ));
    }
    Ok(())
}

pub async fn preview_skill(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<PreviewSkillRequest>,
) -> Result<Json<SkillDocument>, (StatusCode, String)> {
    require_skill_admin(&state, &headers)?;
    SkillRegistry::preview_upload(&req.filename, &req.content)
        .map(Json)
        .map_err(|err| (StatusCode::BAD_REQUEST, err.to_string()))
}

pub async fn save_skill(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<SaveSkillRequest>,
) -> Result<Json<SkillRecord>, (StatusCode, String)> {
    require_skill_admin(&state, &headers)?;
    if req.name.trim().is_empty() || req.instructions.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "A skill ID and instructions are required".into()));
    }
    let _guard = state.team_bot_profile_write.lock();
    if !req.required_tools.is_empty() {
        crate::tool_profiles::validate_tool_ids(&req.required_tools, &[])?;
    }
    let rec = SkillRegistry::write_skill_with_metadata(
        &state.data_dir,
        &req.name,
        req.title.as_deref(),
        &req.description,
        &req.instructions,
        req.version.as_deref(),
        &req.allowed_job_codes,
        &req.required_tools,
        req.create_only,
    ).map_err(|err| {
        if err.downcast_ref::<std::io::Error>()
            .is_some_and(|err| err.kind() == std::io::ErrorKind::AlreadyExists)
        {
            (StatusCode::CONFLICT, "A skill with this ID already exists".into())
        } else {
            tracing::warn!(%err, "could not save skill");
            (StatusCode::INTERNAL_SERVER_ERROR, "Could not save the skill".into())
        }
    })?;
    state.notify_agent_state_changed("*", &["skills"]);
    Ok(Json(rec))
}

pub async fn delete_skill(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_skill_admin(&state, &headers)?;
    let _guard = state.team_bot_profile_write.lock();
    let mut changed = Vec::new();
    let deleted = SkillRegistry::delete_skill(&state.data_dir, &name, || {
        changed = state.agent_store.remove_skill_assignments(&name)?;
        Ok(())
    }).map_err(|err| {
        tracing::warn!(%err, "could not delete skill");
        (StatusCode::INTERNAL_SERVER_ERROR, "Could not delete the skill".into())
    })?;
    if deleted {
        for agent in &changed {
            state.sync_agent_profile_to_live_sessions(agent);
        }
        state.notify_agent_state_changed("*", &["skills", "soulProfile"]);
    }
    Ok(Json(json!({ "deleted": deleted })))
}

pub async fn revoke_skill(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_skill_admin(&state, &headers)?;
    let _guard = state.team_bot_profile_write.lock();
    SkillRegistry::revoke_skill(&state.data_dir, &name)
        .map_err(|err| (StatusCode::BAD_REQUEST, err.to_string()))?;
    state.notify_agent_state_changed("*", &["skills", "soulProfile"]);
    Ok(Json(json!({ "revoked": true, "name": name })))
}

pub async fn restore_skill(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    require_skill_admin(&state, &headers)?;
    let _guard = state.team_bot_profile_write.lock();
    let restored = SkillRegistry::restore_skill(&state.data_dir, &name)
        .map_err(|err| (StatusCode::BAD_REQUEST, err.to_string()))?;
    state.notify_agent_state_changed("*", &["skills", "soulProfile"]);
    Ok(Json(json!({ "restored": restored, "name": name })))
}

#[derive(Deserialize)]
pub struct CreateHookRequest {
    pub name: String,
    pub event: String,
    pub tool_matcher: Option<String>,
    pub command: Option<String>,
    pub webhook_url: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

pub async fn list_hooks(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<HookRuleRecord>>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let rows = state
        .hooks
        .list_rules()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(rows))
}

pub async fn create_hook(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<CreateHookRequest>,
) -> Result<Json<HookRuleRecord>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required to add lifecycle hooks".to_string(),
        ));
    }
    let rec = state
        .hooks
        .add_rule(
            req.name,
            req.event,
            req.tool_matcher,
            req.command,
            req.webhook_url,
            req.enabled,
        )
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    state.notify_agent_state_changed("*", &["integrations"]);
    Ok(Json(rec))
}

pub async fn delete_hook(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required to delete lifecycle hooks".to_string(),
        ));
    }
    let deleted = state
        .hooks
        .delete_rule(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!({ "deleted": deleted })))
}


// ===========================================================================
// Dual Agent Archetypes (Personal & Team Bots), RBAC, Secrets & Worktree Diff
// ===========================================================================

pub async fn list_principals(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<PrincipalRecord>>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let list = state
        .agent_store
        .list_principals()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(list))
}

#[derive(Deserialize)]
pub struct UpsertPrincipalRequest {
    pub id: String,
    #[serde(default)]
    pub employee_id: Option<String>,
    pub display_name: String,
    pub email: String,
    pub role_title: String,
    #[serde(default)]
    pub department: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub manager_name: Option<String>,
    #[serde(default)]
    pub system_role: Option<SystemRole>,
    #[serde(default)]
    pub password: Option<String>,
}

pub async fn upsert_principal(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<UpsertPrincipalRequest>,
) -> Result<Json<PrincipalRecord>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required to manage directory principals".to_string(),
        ));
    }
    if req.id.trim().is_empty() || req.display_name.trim().is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "principal id and display_name are required".to_string(),
        ));
    }
    let emp_id = req
        .employee_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(req.id.trim())
        .to_string();
    let rec = PrincipalRecord {
        id: req.id.trim().to_string(),
        employee_id: emp_id,
        display_name: req.display_name.trim().to_string(),
        email: req.email.trim().to_string(),
        role_title: req.role_title.trim().to_string(),
        department: req.department.unwrap_or_default().trim().to_string(),
        location: req.location.unwrap_or_default().trim().to_string(),
        manager_name: req.manager_name.unwrap_or_default().trim().to_string(),
        system_role: req.system_role.unwrap_or(SystemRole::Member),
    };
    state
        .agent_store
        .upsert_principal_with_password(&rec, req.password.as_deref())
        .map_err(principal_profile_error)?;
    Ok(Json(rec))
}

pub async fn delete_principal(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required to delete directory principals".to_string(),
        ));
    }
    if id == caller.id {
        return Err((
            StatusCode::BAD_REQUEST,
            "Cannot delete the currently signed-in principal".to_string(),
        ));
    }
    let principals = state
        .agent_store
        .list_principals()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let Some(target) = principals
        .iter()
        .find(|p| p.id == id || p.employee_id.eq_ignore_ascii_case(&id))
        && target.system_role == ea_protocol::SystemRole::SystemAdmin
        && principals
            .iter()
            .filter(|p| p.system_role == ea_protocol::SystemRole::SystemAdmin)
            .count()
            <= 1
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "Cannot delete the last System Administrator".to_string(),
        ));
    }
    let deleted = state
        .agent_store
        .delete_principal(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!({ "deleted": deleted })))
}

/// Projects dynamic viewer-specific fields onto an agent profile without persisting them.
pub fn project_agent_for_viewer(
    state: &GatewayState,
    caller: &PrincipalRecord,
    agent: &AgentProfile,
) -> Option<AgentProfile> {
    let role = agent.effective_role_for(caller)?;
    let mut out = agent.clone();
    out.viewer_is_owner = Some(role == BotAccessRole::Owner);
    out.viewer_can_manage = Some(matches!(role, BotAccessRole::Owner | BotAccessRole::Manager));
    out.viewer_role = Some(role);

    let sessions = state.session_store.list().unwrap_or_default();
    let visible_meta = |meta: &SessionMeta| {
        meta.agent_id.as_deref() == Some(agent.id.as_str())
            && state.can_read_session(caller, meta)
            && !meta.title.starts_with("[Routine]")
            && !meta.session_id.starts_with("gw_")
    };

    let viewer_session_id = sessions
        .iter()
        .filter(|meta| {
            visible_meta(meta)
                && if agent.kind == AgentKind::Group {
                    true
                } else {
                    meta.parent_session_id.is_none()
                        && meta.task_id.is_none()
                        && meta.caller_id.as_deref() == Some(caller.id.as_str())
                }
        })
        .max_by_key(|meta| meta.updated_at_ms)
        .map(|meta| meta.session_id.clone());
    out.viewer_session_id = viewer_session_id;

    let mut running = Vec::new();
    let mut awaiting = Vec::new();
    for entry in state.sessions.iter() {
        let meta = entry.value().meta.lock().clone();
        if !visible_meta(&meta) {
            continue;
        }
        if entry.value().has_any_pending_approval() {
            awaiting.push(meta.session_id);
        } else if entry.value().is_turn_active() {
            running.push(meta.session_id);
        }
    }
    running.sort();
    awaiting.sort();
    out.running_session_ids = running;
    out.awaiting_session_ids = awaiting;

    let mut active_group_room_ids = Vec::new();
    if let Ok(all_agents) = state.agent_store.list_all() {
        for group in all_agents
            .into_iter()
            .filter(|a| a.kind == AgentKind::Group)
        {
            if !group.member_agent_ids.iter().any(|m| m == &agent.id)
                || !group.is_visible_to_principal(caller)
            {
                continue;
            }
            let active = state.sessions.iter().any(|entry| {
                let meta = entry.value().meta.lock().clone();
                meta.agent_id.as_deref() == Some(group.id.as_str())
                    && entry.value().is_turn_active()
            });
            if active {
                active_group_room_ids.push(group.id);
            }
        }
    }
    active_group_room_ids.sort();
    out.active_group_room_ids = active_group_room_ids;
    Some(out)
}

pub async fn list_agents(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<AgentProfile>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let list = state
        .agent_store
        .list_visible_for_principal(&caller)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        list.iter()
            .filter_map(|agent| project_agent_for_viewer(&state, &caller, agent))
            .collect(),
    ))
}

#[derive(Deserialize)]
pub struct CreateAgentRequest {
    pub(crate) placement: Option<crate::department_routes::Placement>,
    #[serde(default)]
    pub(crate) tool_binding: Option<crate::tool_profiles::SaveAgentToolBindingRequest>,
    #[serde(default)]
    pub initial_directives: Vec<String>,
    #[serde(default)]
    pub kind: AgentKind,
    pub name: String,
    pub handle: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub instructions: String,
    pub title: Option<String>,
    pub role: Option<String>,
    pub creator_context: Option<String>,
    #[serde(default)]
    pub setup_completed: bool,
    pub avatar_shape: Option<String>,
    pub avatar_color: Option<String>,
    #[serde(default)]
    pub managers: Vec<String>,
    #[serde(default)]
    pub published: Option<bool>,
    #[serde(default)]
    pub visibility: Option<BotVisibility>,
    #[serde(default)]
    pub access_grants: Vec<BotAccessGrant>,
    #[serde(default = "default_true")]
    pub allow_member_add_bot: bool,
    #[serde(default)]
    pub default_mode: AgentMode,
    #[serde(default)]
    pub default_security: SecurityPreset,
    #[serde(default)]
    pub isolate_worktree: bool,
    pub default_workspace_cwd: Option<String>,
    pub service_account_label: Option<String>,
    #[serde(default)]
    pub skill_names: Vec<String>,
    #[serde(default)]
    pub mcp_server_ids: Vec<String>,
    #[serde(default)]
    pub mcp_inheritance: ea_protocol::McpInheritance,
    #[serde(default = "default_true")]
    pub allow_bot_collaboration: bool,
    #[serde(default)]
    pub allow_collaborator_routines: bool,
    #[serde(default)]
    pub approver_ids: Vec<String>,
    #[serde(default)]
    pub suggested_prompts: Vec<String>,
}

pub(crate) fn validate_team_bot_handle(
    state: &GatewayState,
    profile: &AgentProfile,
) -> Result<(), (StatusCode, String)> {
    let in_use = state.agent_store.list_all()
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .iter().any(|agent| agent.kind == AgentKind::TeamBot && agent.id != profile.id
            && agent.handle.eq_ignore_ascii_case(&profile.handle));
    if profile.handle.eq_ignore_ascii_case("boro") || in_use {
        return Err((StatusCode::CONFLICT, format!("Team Bot handle @{} is already in use", profile.handle)));
    }
    Ok(())
}

pub(crate) fn provision_team_bot(
    state: &GatewayState,
    profile: &AgentProfile,
    caller: &PrincipalRecord,
    directives: impl IntoIterator<Item = String>,
    placement:Option<&crate::department_routes::Placement>,
) -> Result<PathBuf, (StatusCode, String)> {
    let _guard = state.team_bot_profile_write.lock();
    validate_team_bot_handle(state, profile)?;
    let directives: Vec<_> = directives.into_iter().map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty()).collect();
    if directives.iter().any(|line| ea_extensions::memory::contains_credential_pattern(line)) {
        return Err((StatusCode::BAD_REQUEST, "credential_like_directive".into()));
    }
    let internal = |error: anyhow::Error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
    let (workspace, _) = state.resolve_team_bot_shared_workspace(profile).map_err(internal)?;
    for (index, line) in directives.iter().enumerate() {
        state.memory_store.upsert_detailed(
            MemoryScope::Agent, None, Some(&profile.id), Some(&caller.id),
            &format!("initial_directive_{}", index + 1), line, vec!["directive".into()],
            MemoryTier::Profile, profile.created_at_ms,
        ).map_err(internal)?;
    }
    let summary = state.memory_store.render_deterministic_summary(&profile.id).map_err(internal)?;
    let model = if directives.is_empty() { state.config.read().provider.model.clone() }
        else { "deterministic-v1".into() };
    state.memory_store.reset_team_context_summary(&profile.id, &summary, &model).map_err(internal)?;
    if let Some(placement)=placement{
        placement.provision(state,caller,profile)?;
    }else{
        state.agent_store.upsert(profile).map_err(internal)?;
    }
    state.notify_agent_state_changed(&profile.id, &["agentCatalog", "soulProfile", "soulDoc", "memoryDoc"]);
    Ok(workspace)
}

pub async fn create_agent(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<CreateAgentRequest>,
) -> Result<Json<AgentProfile>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if req.kind==AgentKind::Personal && !state.config.read().enterprise.personal_agent_enabled{return Err((StatusCode::FORBIDDEN,"personal_agent_disabled".into()))}
    if let Some(placement)=&req.placement{
        placement.check(&state,&headers,req.kind)?;
        if req.default_workspace_cwd.is_some(){return Err((StatusCode::BAD_REQUEST,"Department workspaces are managed".into()))}
    }else if req.kind == AgentKind::TeamBot && !caller.system_role.can_manage_team_bots() {
        return Err((
            StatusCode::FORBIDDEN,
            "Team Bot Admin or System Admin privileges required to create a Team Bot".to_string(),
        ));
    }
    if let Some(binding_req) = &req.tool_binding {
        crate::tool_profiles::validate_create_agent_tool_binding(
            &state,
            req.placement.as_ref().map(|p| p.department_id.as_str()),
            req.placement.as_ref().map(|p| p.job_code.as_str()),
            binding_req,
        )?;
    }
    if req.name.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "Agent name is required".into()));
    }
    let now = now_ms();
    let prefix = match req.kind {
        AgentKind::Personal => "agt_personal",
        AgentKind::TeamBot => "agt_team",
        AgentKind::Group => "agt_group",
    };
    let id = format!("{prefix}_{}", &Uuid::new_v4().to_string()[..8]);
    let handle = req
        .handle
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| sanitize_handle(&req.name));
    let handle = if req.kind == AgentKind::TeamBot { sanitize_handle(&handle) } else { handle };

    let default_workspace_cwd = validated_team_bot_workspace(&state, req.kind, req.default_workspace_cwd)?;
    let mut managers = req.managers;
    if req.kind == AgentKind::TeamBot && !managers.contains(&caller.id) {
        managers.push(caller.id.clone());
    }
    let approver_ids = if req.approver_ids.is_empty() {
        vec![caller.id.clone()]
    } else {
        req.approver_ids
    };

    let mut skill_names = req.skill_names;
    if req.kind == AgentKind::TeamBot {
        let role = format!("{} {} {} {} {}", req.name, req.description, req.instructions,
            req.title.as_deref().unwrap_or_default(), req.role.as_deref().unwrap_or_default()).to_lowercase();
        let excel = ["excel", "spreadsheet", "财务", "分析", "表計算"].iter().any(|tag| role.contains(tag));
        let ppt = ["ppt", "powerpoint", "presentation", "汇报", "演示", "プレゼン"].iter().any(|tag| role.contains(tag));
        for skill in ea_extensions::skills::office_skill_names(&state.data_dir, excel, ppt) {
            if !skill_names.contains(&skill) { skill_names.push(skill); }
        }
    }

    let profile = AgentProfile {
        id,
        kind: req.kind,
        name: req.name.trim().to_string(),
        handle,
        description: req.description,
        instructions: req.instructions,
        avatar_shape: req.avatar_shape.unwrap_or_else(|| {
            if req.kind == AgentKind::TeamBot {
                "shield".to_string()
            } else {
                "circle".to_string()
            }
        }),
        avatar_color: req.avatar_color.unwrap_or_else(|| {
            if req.kind == AgentKind::TeamBot {
                "purple".to_string()
            } else {
                "blue".to_string()
            }
        }),
        owner_id: caller.id.clone(),
        owner_display_name: caller.display_name.clone(),
        managers,
        published: req.published.unwrap_or(req.kind == AgentKind::TeamBot),
        owner_department: caller.department.clone(),
        visibility: if req.kind == AgentKind::Personal {
            BotVisibility::Private
        } else {
            req.visibility.unwrap_or(BotVisibility::Organization)
        },
        access_grants: req.access_grants,
        allow_member_add_bot: req.allow_member_add_bot,
        title: req.title,
        role: req.role,
        creator_context: req.creator_context,
        template_id: None,
        setup_completed: req.setup_completed,
        setup_handled_by_server: false,
        memory_migration_receipt: None,
        default_mode: req.default_mode,
        default_security: req.default_security,
        isolate_worktree: req.isolate_worktree,
        default_workspace_cwd,
        service_account_label: req.service_account_label,
        skill_names,
        mcp_server_ids: req.mcp_server_ids,
        mcp_inheritance: req.mcp_inheritance,
        allow_bot_collaboration: req.allow_bot_collaboration,
        allow_collaborator_routines: req.allow_collaborator_routines,
        approver_ids,
        suggested_prompts: req.suggested_prompts,
        is_group: req.kind == AgentKind::Group,
        member_agent_ids: Vec::new(),
        primary_agent_id: None,
        human_member_ids: Vec::new(),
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
    let mut profile=profile;
    if let Some(placement)=&req.placement{placement.restrict(&mut profile);}
    if profile.kind == AgentKind::TeamBot {
        provision_team_bot(&state, &profile, &caller, req.initial_directives,req.placement.as_ref())?;
    } else {
        state.agent_store.upsert(&profile)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let _ = state.memory_store.reset_team_context_summary(
            &format!("group_boro:{}", profile.id), "", &state.config.read().provider.model,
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
    Ok(Json(
        project_agent_for_viewer(&state, &caller, &profile).unwrap_or(profile),
    ))
}

/// Default persona for a group's dedicated Boro seat.
pub fn default_group_boro_soul(group_name: &str, group_desc: &str) -> (String, String, String) {
    (
        format!("{group_name} · 群聊协调助手与记忆官"),
        "group-coordinator".to_string(),
        format!(
            "你是「{group_name}」群聊专属的 Boro（@boro）。\n1. 专属身份：你只服务于本群聊房间（群简介：{group_desc}），拥有独立于任何个人私聊的群聊人设与群聊专属记忆（MEMORY.md）。严禁引用或泄露任何成员在 1v1 私聊中的私人记忆。\n2. 多人识别：始终查看每条消息头部的 `<current_speaker>` 与 `<room_shared_context>` 中的发言人姓名/部门，精准回应当前提问的同事。\n3. 职责与协作：承接群内日常讨论、梳理阶段结论与待办；遇到需要专项 Team Bot 处理的任务时，通过 `bot_send_prompt` 点名群内专员协作。\n4. 持续演进记忆：紧跟 `<group_living_memory>` 中的本群最新共识、架构决策、规范与负责人变动；当群内达成新决定或推翻旧约定时，主动以最新群聊事实为准。"
        ),
    )
}

#[derive(Deserialize)]
pub struct CreateGroupRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub member_agent_ids: Vec<String>,
    pub primary_agent_id: Option<String>,
    #[serde(default)]
    pub human_member_ids: Vec<String>,
    #[serde(default)]
    pub default_mode: AgentMode,
    #[serde(default)]
    pub default_security: SecurityPreset,
    pub avatar_color: Option<String>,
    #[serde(default)]
    pub client_nonce: Option<String>,
    #[serde(default)]
    pub visibility: Option<BotVisibility>,
    #[serde(default)]
    pub access_grants: Vec<BotAccessGrant>,
    #[serde(default = "default_true")]
    pub allow_member_add_bot: bool,
}

/// Creates a Composite Group Chat Room (`AgentKind::Group`) aggregating >= 2 bots + human principals.
pub async fn create_group(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<CreateGroupRequest>,
) -> Result<Json<AgentProfile>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let name = req.name.trim();
    if name.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "group name cannot be empty".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if let Some(nonce) = req
        .client_nonce
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        && let Some(existing_id) = state
            .group_create_nonces
            .get(&(caller.id.clone(), nonce.to_string()))
            .map(|v| v.clone())
        && let Ok(Some(existing)) = state.agent_store.get(&existing_id)
    {
        return Ok(Json(
            project_agent_for_viewer(&state, &caller, &existing).unwrap_or(existing),
        ));
    }
    let mut member_ids: Vec<String> = Vec::new();
    for raw in req.member_agent_ids {
        let id = raw.trim().to_string();
        if !id.is_empty() && !member_ids.contains(&id) {
            let member = state
                .agent_store
                .get(&id)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
                .ok_or_else(|| (StatusCode::BAD_REQUEST, format!("member agent `{id}` not found")))?;
            if member.kind == AgentKind::Group {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("cannot nest group `{id}` inside another group"),
                ));
            }
            let is_group_boro = member.kind == AgentKind::Personal
                && (member.handle.eq_ignore_ascii_case("boro")
                    || member.avatar_shape.eq_ignore_ascii_case("boro"));
            if !member.is_visible_to_principal(&caller) && !is_group_boro {
                return Err((
                    StatusCode::FORBIDDEN,
                    format!("member agent `{id}` is not visible to the caller"),
                ));
            }
            member_ids.push(id);
        }
    }
    if member_ids.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Group chat room requires at least 1 member bot".to_string(),
        ));
    }
    if member_ids.len() > 8 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Group chat room supports at most 8 member bots".to_string(),
        ));
    }

    let primary_id = req
        .primary_agent_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| member_ids[0].clone());
    if !member_ids.contains(&primary_id) {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("primary_agent_id `{primary_id}` must be in member_agent_ids"),
        ));
    }

    let known_principals = state
        .agent_store
        .list_principals()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let known_principal_ids: std::collections::HashSet<&str> =
        known_principals.iter().map(|p| p.id.as_str()).collect();
    let mut human_members: Vec<String> = Vec::new();
    for uid in req.human_member_ids {
        let uid = uid.trim().to_string();
        if uid.is_empty() || human_members.iter().any(|existing| existing == &uid) {
            continue;
        }
        if !known_principal_ids.contains(uid.as_str()) {
            return Err((StatusCode::BAD_REQUEST, format!("human member `{uid}` not found")));
        }
        human_members.push(uid);
    }
    if !human_members.contains(&caller.id) {
        human_members.push(caller.id.clone());
    }
    if human_members.len() > 200 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Group chat room supports at most 200 human members".to_string(),
        ));
    }
    let now = now_ms();
    let id = format!("agt_group_{}", &Uuid::new_v4().to_string()[..8]);
    let description = if req.description.trim().is_empty() {
        format!("Composite team group room led by @{}", primary_id)
    } else {
        req.description.trim().to_string()
    };
    let (group_title, group_role, group_instructions) =
        default_group_boro_soul(name, &description);
    let profile = AgentProfile {
        id,
        kind: AgentKind::Group,
        name: name.to_string(),
        handle: sanitize_handle(name),
        description,
        instructions: group_instructions,
        avatar_shape: "group".to_string(),
        avatar_color: req.avatar_color.unwrap_or_else(|| "emerald".to_string()),
        owner_id: caller.id.clone(),
        owner_display_name: caller.display_name.clone(),
        owner_department: caller.department.clone(),
        managers: vec![caller.id.clone()],
        published: true,
        visibility: req.visibility.unwrap_or(BotVisibility::Organization),
        access_grants: req.access_grants,
        allow_member_add_bot: req.allow_member_add_bot,
        title: Some(group_title),
        role: Some(group_role),
        creator_context: None,
        template_id: None,
        setup_completed: false,
        setup_handled_by_server: false,
        memory_migration_receipt: None,
        default_mode: req.default_mode,
        default_security: req.default_security,
        isolate_worktree: false,
        default_workspace_cwd: None,
        service_account_label: None,
        skill_names: Vec::new(),
        mcp_server_ids: Vec::new(),
        mcp_inheritance: ea_protocol::McpInheritance::All,
        allow_bot_collaboration: true,
        allow_collaborator_routines: false,
        approver_ids: human_members.clone(),
        suggested_prompts: vec![
            "请团队协作检查当前项目代码与安全依赖".to_string(),
        ],
        is_group: true,
        member_agent_ids: member_ids,
        primary_agent_id: Some(primary_id),
        human_member_ids: human_members,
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

    state
        .agent_store
        .upsert(&profile)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let Some(nonce) = req
        .client_nonce
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        state
            .group_create_nonces
            .insert((caller.id.clone(), nonce.to_string()), profile.id.clone());
    }
    for uid in profile
        .human_member_ids
        .iter()
        .filter(|uid| uid.as_str() != caller.id)
    {
        state.notify_permissions_updated(uid, "invited_to_group");
        state.create_user_notification(
            uid,
            "system",
            ea_protocol::NotificationPriority::Info,
            &format!("{} 邀请你加入群聊「{}」", caller.display_name, profile.name),
            &profile.description,
            Some(&profile.id),
            Some(&profile.name),
            None,
            None,
            None,
        );
    }
    Ok(Json(
        project_agent_for_viewer(&state, &caller, &profile).unwrap_or(profile),
    ))
}

#[derive(Deserialize)]
pub struct UpdateGroupMembersRequest {
    pub member_agent_ids: Vec<String>,
    pub primary_agent_id: Option<String>,
    pub human_member_ids: Option<Vec<String>>,
    #[serde(default)]
    pub managers: Option<Vec<String>>,
    #[serde(default)]
    pub visibility: Option<ea_protocol::BotVisibility>,
}

/// Updates member bots, Primary Lead selection, and human members on an existing group room.
pub async fn update_group_members(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateGroupMembersRequest>,
) -> Result<Json<AgentProfile>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let mut group = state
        .agent_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "group not found".to_string()))?;
    if group.kind != AgentKind::Group && !group.is_group {
        return Err((StatusCode::BAD_REQUEST, "target agent is not a group".to_string()));
    }
    let existing_members = group.member_agent_ids.clone();
    let can_manage = group.can_manage_by(&caller);
    let is_human_member = group.human_member_ids.iter().any(|h| h == &caller.id);
    if !can_manage
        && (!group.allow_member_add_bot
            || !is_human_member
            || req.primary_agent_id.is_some()
            || req.human_member_ids.is_some()
            || req.managers.is_some()
            || req.visibility.is_some())
    {
        return Err((
            StatusCode::FORBIDDEN,
            "Only group managers may edit membership (non-owners may only add Bots when enabled)"
                .to_string(),
        ));
    }

    let mut member_ids: Vec<String> = Vec::new();
    for raw in req.member_agent_ids {
        let mid = raw.trim().to_string();
        if !mid.is_empty() && !member_ids.contains(&mid) {
            let member = crate::group_room::member_for_room(&state,&group,&mid)
                .ok_or_else(|| (StatusCode::BAD_REQUEST, format!("member `{mid}` not found")))?;
            if member.kind == AgentKind::Group {
                return Err((StatusCode::BAD_REQUEST, "cannot add group as member".to_string()));
            }
            let is_group_boro = member.kind == AgentKind::Personal
                && (member.handle.eq_ignore_ascii_case("boro")
                    || member.avatar_shape.eq_ignore_ascii_case("boro"));
            if !member.is_visible_to_principal(&caller)
                && !is_group_boro
                && !existing_members.contains(&mid)
            {
                return Err((
                    StatusCode::FORBIDDEN,
                    format!("member agent `{mid}` is not visible to the caller"),
                ));
            }
            member_ids.push(mid);
        }
    }
    if member_ids.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "Group must keep at least 1 member bot".to_string(),
        ));
    }
    if member_ids.len() > 8 {
        return Err((
            StatusCode::BAD_REQUEST,
            "Group supports at most 8 member bots".to_string(),
        ));
    }
    if !can_manage && existing_members.iter().any(|m| !member_ids.contains(m)) {
        return Err((
            StatusCode::FORBIDDEN,
            "Non-owner members may add Bots but cannot remove existing seats".to_string(),
        ));
    }

    let known_principals = state
        .agent_store
        .list_principals()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let known_principal_ids: std::collections::HashSet<&str> =
        known_principals.iter().map(|p| p.id.as_str()).collect();
    if let Some(humans) = &req.human_member_ids {
        if humans.len() > 200 {
            return Err((
                StatusCode::BAD_REQUEST,
                "Group chat room supports at most 200 human members".to_string(),
            ));
        }
        for uid in humans {
            if !known_principal_ids.contains(uid.trim()) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("human member `{uid}` not found"),
                ));
            }
        }
    }
    if let Some(managers) = &req.managers {
        for uid in managers {
            if !known_principal_ids.contains(uid.trim()) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("group manager `{uid}` not found"),
                ));
            }
        }
    }

    let primary_id = req
        .primary_agent_id
        .or_else(|| group.primary_agent_id.clone())
        .filter(|p| member_ids.contains(p))
        .unwrap_or_else(|| member_ids[0].clone());

    let previous_humans = group.human_member_ids.clone();
    let mut next_humans = req
        .human_member_ids
        .unwrap_or_else(|| group.human_member_ids.clone());
    if let Some(managers) = req.managers {
        // A group manager always belongs to the room's human membership.
        for manager in &managers {
            if !next_humans.iter().any(|m| m == manager) {
                next_humans.push(manager.clone());
            }
        }
        group.managers = managers;
    }
    group.member_agent_ids = member_ids;
    group.primary_agent_id = Some(primary_id);
    group.human_member_ids = next_humans;
    if let Some(visibility) = req.visibility {
        group.visibility = visibility;
    }
    group.updated_at_ms = now_ms();

    state
        .agent_store
        .upsert(&group)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.sync_agent_profile_to_live_sessions(&group);
    state.notify_agent_state_changed(&group.id, &["soulProfile", "soulDoc"]);
    let added: Vec<String> = group
        .human_member_ids
        .iter()
        .filter(|id| !previous_humans.contains(id))
        .cloned()
        .collect();
    let removed: Vec<String> = previous_humans
        .iter()
        .filter(|id| !group.human_member_ids.contains(id))
        .cloned()
        .collect();
    let session_id = state
        .session_store
        .list()
        .ok()
        .and_then(|sessions| {
            sessions
                .into_iter()
                .filter(|s| s.agent_id.as_deref() == Some(group.id.as_str()))
                .max_by_key(|s| s.updated_at_ms)
                .map(|s| s.session_id)
        });
    for uid in &added {
        state.notify_permissions_updated(uid, "added_to_group");
        state.create_user_notification(
            uid,
            "system",
            ea_protocol::NotificationPriority::Info,
            &format!("已加入群组：{}", group.name),
            "你已被加入该群组，可进入群聊查看历史并参与协作。",
            Some(&group.id),
            Some(&group.name),
            session_id.as_deref(),
            None,
            None,
        );
    }
    for uid in &removed {
        state.notify_permissions_updated(uid, "removed_from_group");
    }
    Ok(Json(
        project_agent_for_viewer(&state, &caller, &group).unwrap_or(group),
    ))
}

pub async fn get_agent(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<AgentProfile>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    project_agent_for_viewer(&state, &caller, &agent)
        .map(Json)
        .ok_or((StatusCode::FORBIDDEN, "agent is private".to_string()))
}

#[derive(Deserialize)]
pub struct UpdateAgentRequest {
    pub name: Option<String>,
    pub handle: Option<String>,
    pub description: Option<String>,
    pub instructions: Option<String>,
    pub title: Option<String>,
    pub role: Option<String>,
    pub avatar_shape: Option<String>,
    pub avatar_color: Option<String>,
    pub managers: Option<Vec<String>>,
    pub published: Option<bool>,
    pub visibility: Option<BotVisibility>,
    pub access_grants: Option<Vec<BotAccessGrant>>,
    pub allow_member_add_bot: Option<bool>,
    pub default_mode: Option<AgentMode>,
    pub default_security: Option<SecurityPreset>,
    pub isolate_worktree: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_workspace_update")]
    pub default_workspace_cwd: Option<Option<String>>,
    pub service_account_label: Option<String>,
    pub skill_names: Option<Vec<String>>,
    pub mcp_server_ids: Option<Vec<String>>,
    pub mcp_inheritance: Option<ea_protocol::McpInheritance>,
    pub allow_bot_collaboration: Option<bool>,
    pub allow_collaborator_routines: Option<bool>,
    pub approver_ids: Option<Vec<String>>,
    pub suggested_prompts: Option<Vec<String>>,
}

fn deserialize_workspace_update<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

fn validated_team_bot_workspace(
    state: &GatewayState,
    kind: AgentKind,
    value: Option<String>,
) -> Result<Option<String>, (StatusCode, String)> {
    let Some(value) = value.as_deref().map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if kind != AgentKind::TeamBot {
        return Err((StatusCode::BAD_REQUEST, "Shared workspaces are only available for Team Bots".into()));
    }
    state.validate_team_bot_workspace(Path::new(value))
        .map(|path| Some(path.to_string_lossy().into_owned()))
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))
}

pub async fn update_agent(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateAgentRequest>,
) -> Result<Json<AgentProfile>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let _guard = state.team_bot_profile_write.lock();
    let mut agent = state
        .agent_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if !agent.can_manage_by(&caller) {
        return Err((
            StatusCode::FORBIDDEN,
            format!("Principal `{}` is not an owner or Team Bot administrator for `{}`", caller.id, agent.name),
        ));
    }

    if let Some(v) = req.name {
        agent.name = v;
    }
    if let Some(v) = req.handle {
        let handle = sanitize_handle(&v);
        if handle != agent.handle {
            agent.handle = handle;
            if agent.kind == AgentKind::TeamBot { validate_team_bot_handle(&state, &agent)?; }
        }
    }
    if let Some(v) = req.description {
        agent.description = v;
    }
    if let Some(v) = req.instructions {
        agent.instructions = v;
    }
    if let Some(v) = req.title {
        agent.title = Some(v.trim().to_string()).filter(|v| !v.is_empty());
    }
    if let Some(v) = req.role {
        agent.role = Some(v.trim().to_string()).filter(|v| !v.is_empty());
    }
    if let Some(v) = req.avatar_shape {
        agent.avatar_shape = v;
    }
    if let Some(v) = req.avatar_color {
        agent.avatar_color = v;
    }
    if let Some(v) = req.managers {
        agent.managers = v;
    }
    if let Some(v) = req.published {
        agent.published = v;
    }
    if let Some(v) = req.visibility {
        agent.visibility = v;
    }
    if let Some(v) = req.access_grants {
        agent.access_grants = v;
    }
    if let Some(v) = req.allow_member_add_bot {
        agent.allow_member_add_bot = v;
    }
    agent.normalize_visibility();
    if let Some(v) = req.default_mode {
        agent.default_mode = v;
    }
    if let Some(v) = req.default_security {
        agent.default_security = v;
    }
    let workspace_updated = req.default_workspace_cwd.is_some();
    if let Some(value) = req.default_workspace_cwd {
        agent.default_workspace_cwd = validated_team_bot_workspace(&state, agent.kind, value)?;
    }
    if let Some(v) = req.isolate_worktree {
        agent.isolate_worktree = v;
    }
    if let Some(v) = req.service_account_label {
        agent.service_account_label = if v.trim().is_empty() { None } else { Some(v) };
    }
    if let Some(v) = req.skill_names {
        agent.skill_names = v;
    }
    if let Some(v) = req.mcp_server_ids {
        agent.mcp_server_ids = v;
    }
    if let Some(v) = req.mcp_inheritance {
        agent.mcp_inheritance = v;
    }
    if let Some(v) = req.allow_bot_collaboration {
        agent.allow_bot_collaboration = v;
    }
    if let Some(v) = req.allow_collaborator_routines {
        agent.allow_collaborator_routines = v;
    }
    if let Some(v) = req.approver_ids {
        agent.approver_ids = v;
    }
    if let Some(v) = req.suggested_prompts {
        agent.suggested_prompts = v;
    }
    agent.updated_at_ms = now_ms();
    state
        .agent_store
        .upsert(&agent)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.sync_agent_profile_to_live_sessions(&agent);
    if workspace_updated {
        state.notify_agent_state_changed(&agent.id, &["work", "queue"]);
    }
    state.notify_agent_state_changed(&agent.id, &["soulProfile", "soulDoc", "skills"]);
    Ok(Json(
        project_agent_for_viewer(&state, &caller, &agent).unwrap_or(agent),
    ))
}

#[derive(Deserialize)]
pub struct CloneAgentRequest {
    pub(crate) placement:Option<crate::department_routes::Placement>,
    pub name: Option<String>,
    pub handle: Option<String>,
    pub as_personal: Option<bool>,
}

#[derive(Serialize)]
pub struct CloneAgentResponse {
    pub agent: AgentProfile,
    pub clone_receipt_id: String,
}

/// Duplicates a visible Team Bot blueprint as a private draft owned by the caller.
/// Bot secrets/service credentials are intentionally never copied.
pub async fn clone_agent(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<CloneAgentRequest>,
) -> Result<Json<CloneAgentResponse>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let source = state
        .agent_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if !source.is_visible_to_principal(&caller) {
        return Err((StatusCode::FORBIDDEN, "source agent is not visible".to_string()));
    }

    let now = now_ms();
    let as_personal = req
        .as_personal
        .unwrap_or(source.kind == AgentKind::Personal);
    let kind = if as_personal {
        AgentKind::Personal
    } else {
        AgentKind::TeamBot
    };
    if as_personal && !state.config.read().enterprise.personal_agent_enabled{return Err((StatusCode::FORBIDDEN,"personal_agent_disabled".into()))}
    let base_name = req
        .name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| format!("{} (Copy)", source.name));
    let base_handle = req
        .handle
        .filter(|h| !h.trim().is_empty())
        .map(|h| sanitize_handle(&h))
        .unwrap_or_else(|| sanitize_handle(&format!("{}-copy", source.handle)));
    let mut clone = AgentProfile {
        id: format!("agt_clone_{}", &Uuid::new_v4().to_string()[..10]),
        kind,
        name: base_name.trim().to_string(),
        handle: base_handle,
        description: source.description,
        instructions: source.instructions,
        avatar_shape: source.avatar_shape,
        avatar_color: source.avatar_color,
        owner_id: caller.id.clone(),
        owner_display_name: caller.display_name.clone(),
        owner_department: caller.department.clone(),
        managers: vec![caller.id.clone()],
        published: false,
        default_mode: source.default_mode,
        default_security: source.default_security,
        isolate_worktree: source.isolate_worktree,
        default_workspace_cwd: None,
        service_account_label: None,
        skill_names: source.skill_names,
        mcp_server_ids: source.mcp_server_ids,
        mcp_inheritance: source.mcp_inheritance,
        allow_bot_collaboration: source.allow_bot_collaboration,
        allow_collaborator_routines: source.allow_collaborator_routines,
        approver_ids: vec![caller.id.clone()],
        suggested_prompts: source.suggested_prompts,
        is_group: false,
        member_agent_ids: Vec::new(),
        primary_agent_id: None,
        human_member_ids: Vec::new(),
        visibility: if kind == AgentKind::Personal {
            BotVisibility::Private
        } else {
            BotVisibility::Organization
        },
        access_grants: Vec::new(),
        allow_member_add_bot: true,
        title: None,
        role: None,
        creator_context: None,
        template_id: None,
        setup_completed: false,
        setup_handled_by_server: false,
        memory_migration_receipt: None,
        viewer_is_owner: None,
        viewer_can_manage: None,
        viewer_role: None,
        viewer_session_id: None,
        running_session_ids: Vec::new(),
        awaiting_session_ids: Vec::new(),
        active_group_room_ids: Vec::new(),
        last_publish_receipt: None,
        created_at_ms: now,
        updated_at_ms: now,
    };
    clone.normalize_visibility();
    if let Some(placement)=&req.placement{
        placement.check(&state,&headers,clone.kind)?;
        placement.restrict(&mut clone);
        provision_team_bot(&state,&clone,&caller,Vec::new(),Some(placement))?;
    }else{
        state.agent_store.upsert(&clone)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }
    let projected = project_agent_for_viewer(&state, &caller, &clone).unwrap_or(clone);
    Ok(Json(CloneAgentResponse {
        agent: projected,
        clone_receipt_id: format!("clone-receipt-{}", Uuid::new_v4()),
    }))
}

#[derive(Deserialize)]
pub struct PublishAgentRequest {
    pub published: bool,
    pub promote_to_team: Option<bool>,
    /// `filter_and_share` (default) or `keep_all_private`.
    #[serde(default)]
    pub memory_migration_mode: Option<String>,
}

pub async fn publish_agent(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PublishAgentRequest>,
) -> Result<Json<AgentProfile>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let _guard = state.team_bot_profile_write.lock();
    let mut agent = state
        .agent_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if !agent.can_manage_by(&caller) {
        return Err((StatusCode::FORBIDDEN, "Only owner/Team Bot administrators may publish or unpublish".to_string()));
    }
    let was_personal = agent.kind == AgentKind::Personal;
    if req.promote_to_team.unwrap_or(false) {
        if !caller.system_role.can_manage_team_bots() {
            return Err((
                StatusCode::FORBIDDEN,
                "Team Bot Admin privileges required to promote an agent to Team Bot".to_string(),
            ));
        }
        agent.kind = AgentKind::TeamBot;
        if agent.visibility == BotVisibility::Private {
            agent.visibility = BotVisibility::Organization;
        }
        if !agent.managers.contains(&agent.owner_id) {
            agent.managers.push(agent.owner_id.clone());
        }
        if was_personal {
            let keep_all_private = req.memory_migration_mode.as_deref()
                == Some("keep_all_private");
            let memories = state
                .memory_store
                .list_all_for_agent(&agent.id)
                .unwrap_or_default();
            let mut shared_count = 0usize;
            let mut retained_private_count = 0usize;
            for memory in memories {
                let is_private = keep_all_private
                    || memory.scope == MemoryScope::User
                    || ea_extensions::memory::contains_credential_pattern(&memory.content)
                    || memory.tags.iter().any(|tag| {
                        matches!(
                            tag.trim().to_ascii_lowercase().as_str(),
                            "personal" | "private"
                        )
                    });
                if is_private {
                    if memory.scope != MemoryScope::User {
                        let _ = state.memory_store.delete(&memory.id);
                        let _ = state.memory_store.upsert_detailed(
                            MemoryScope::User,
                            None,
                            Some(&agent.id),
                            Some(&agent.owner_id),
                            &memory.key,
                            &memory.content,
                            memory.tags.clone(),
                            memory.tier,
                            memory.learned_at_ms,
                        );
                    }
                    retained_private_count += 1;
                } else {
                    if memory.scope != MemoryScope::Agent {
                        let _ = state.memory_store.delete(&memory.id);
                        let _ = state.memory_store.upsert_detailed(
                            MemoryScope::Agent,
                            None,
                            Some(&agent.id),
                            Some(&caller.id),
                            &memory.key,
                            &memory.content,
                            memory.tags.clone(),
                            memory.tier,
                            memory.learned_at_ms,
                        );
                    }
                    shared_count += 1;
                }
            }
            let prose = state
                .memory_store
                .render_deterministic_summary(&agent.id)
                .unwrap_or_default();
            let _ = state.memory_store.reset_team_context_summary(
                &agent.id,
                &prose,
                &state.config.read().provider.model,
            );
            agent.memory_migration_receipt = Some(ea_protocol::MemoryMigrationReceipt {
                stage: "completed".to_string(),
                shared_count,
                retained_private_count,
            });
            state.notify_agent_state_changed(
                &agent.id,
                &["memoryFacts", "teamSummary", "soulProfile"],
            );
        }
    }
    agent.published = req.published;
    agent.last_publish_receipt = if req.published {
        Some(format!("publish-receipt-{}", Uuid::new_v4()))
    } else {
        None
    };
    agent.updated_at_ms = now_ms();
    state
        .agent_store
        .upsert(&agent)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.sync_agent_profile_to_live_sessions(&agent);
    state.notify_agent_state_changed(&agent.id, &["soulProfile", "soulDoc", "skills"]);
    Ok(Json(
        project_agent_for_viewer(&state, &caller, &agent).unwrap_or(agent),
    ))
}

pub async fn delete_agent(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let _guard = state.team_bot_profile_write.lock();
    let agent = state
        .agent_store
        .get(&id)
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if agent.kind == AgentKind::TeamBot {
        if !headers
            .get("x-ea-session-token")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|token| !token.trim().is_empty())
        {
            return Err((StatusCode::UNAUTHORIZED, "Employee sign-in is required".into()));
        }
        if !caller.system_role.can_configure_system() {
            return Err((StatusCode::FORBIDDEN, "Only system administrators may delete a Team Bot".into()));
        }
    } else if !agent.can_manage_by(&caller) {
        return Err((StatusCode::FORBIDDEN, "Only owner/managers may delete this agent".into()));
    }
    if state.departments.department_of(&id).map_err(|e|(StatusCode::INTERNAL_SERVER_ERROR,e.to_string()))?.is_some(){
        return Err((StatusCode::CONFLICT,"Retire department bots through the department lifecycle".into()));
    }
    let deleted = state.agent_store.delete(&agent).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    if deleted && agent.kind == AgentKind::TeamBot {
        state.retire_team_bot(&id);
        state.notify_agent_state_changed("*", &["agentCatalog"]);
    }
    Ok(Json(json!({ "deleted": deleted })))
}

// --- Bot Secrets / Service Accounts ---

#[derive(Deserialize)]
pub struct PutSecretRequest {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub target_host: String,
    pub header_name: String,
    pub value: String,
}

pub async fn list_agent_secrets(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<BotSecretView>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if !agent.is_visible_to(&caller.id) {
        return Err((StatusCode::FORBIDDEN, "forbidden".to_string()));
    }
    let rows = state
        .agent_store
        .list_secrets_redacted(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(rows))
}

pub async fn put_agent_secret(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PutSecretRequest>,
) -> Result<Json<BotSecretView>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if !agent.can_manage_by(&caller) {
        return Err((StatusCode::FORBIDDEN, "Only owner/managers may modify Team Bot secrets".to_string()));
    }
    let rec = state
        .agent_store
        .put_secret(
            &id,
            &req.name,
            &req.description,
            &req.target_host,
            &req.header_name,
            &req.value,
        )
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    state.notify_agent_state_changed(&id, &["secrets"]);
    Ok(Json(rec))
}

pub async fn delete_agent_secret(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((id, name)): AxumPath<(String, String)>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if !agent.can_manage_by(&caller) {
        return Err((StatusCode::FORBIDDEN, "Only owner/managers may delete Team Bot secrets".to_string()));
    }
    let deleted = state
        .agent_store
        .delete_secret(&id, &name)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.notify_agent_state_changed(&id, &["secrets"]);
    Ok(Json(json!({ "deleted": deleted })))
}

// --- Server Workspace Discovery (remote desktop clients) ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerWorkspaceEntry {
    /// Empty string `""` denotes the daemon-managed per-session isolated sandbox.
    pub path: String,
    pub name: String,
    /// `"managed_sandbox"` | `"git_repo"` | `"directory"`
    pub kind: String,
    pub is_git_repo: bool,
}

fn workspace_entry(path: &Path) -> Option<ServerWorkspaceEntry> {
    let canonical = dunce::canonicalize(path).ok()?;
    if !canonical.is_dir() {
        return None;
    }
    let name = canonical
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| canonical.to_string_lossy().to_string());
    let is_git_repo = canonical.join(".git").exists();
    Some(ServerWorkspaceEntry {
        path: canonical.to_string_lossy().to_string(),
        name,
        kind: if is_git_repo { "git_repo" } else { "directory" }.to_string(),
        is_git_repo,
    })
}

fn collect_server_workspaces(state: &GatewayState) -> Vec<ServerWorkspaceEntry> {
    let mut roots = state.config.read().workspace_roots.clone();
    if let Some(raw) = std::env::var_os("EA_WORKSPACE_ROOTS") {
        roots.extend(std::env::split_paths(&raw));
    }

    let mut seen = HashSet::new();
    let mut discovered = Vec::new();
    for root in roots {
        let Ok(canonical_root) = dunce::canonicalize(&root) else {
            continue;
        };
        if !canonical_root.is_dir() {
            continue;
        }

        let mut candidates = vec![canonical_root.clone()];
        if let Ok(children) = std::fs::read_dir(&canonical_root) {
            for child in children.flatten() {
                let path = child.path();
                let is_hidden = path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'));
                if is_hidden {
                    continue;
                }
                if child.file_type().is_ok_and(|ft| ft.is_dir()) {
                    candidates.push(path);
                }
            }
        }

        for candidate in candidates {
            let Some(entry) = workspace_entry(&candidate) else {
                continue;
            };
            if seen.insert(entry.path.clone()) {
                discovered.push(entry);
            }
        }
    }

    // Local single-host development convenience: expose the daemon's own Git repo only when no
    // server-managed roots produced anything (never the forced default for personal chat).
    if discovered.is_empty()
        && let Ok(cwd) = std::env::current_dir()
        && cwd.join(".git").exists()
        && let Some(entry) = workspace_entry(&cwd)
    {
        discovered.push(entry);
    }

    discovered.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });

    let mut entries = vec![ServerWorkspaceEntry {
        path: String::new(),
        name: "Managed Sandbox (服务端隔离沙箱 · 日常对话/文档分析)".to_string(),
        kind: "managed_sandbox".to_string(),
        is_git_repo: false,
    }];
    entries.extend(discovered);
    entries
}

/// `GET /api/workspaces`: lists the daemon-managed sandbox plus server-hosted Git repositories /
/// project directories so remote Electron clients never send their own local `cwd`.
pub async fn list_server_workspaces(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<ServerWorkspaceEntry>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    if state.departments.has_jobs() {
        return Ok(Json(Vec::new()));
    }
    Ok(Json(collect_server_workspaces(&state)))
}

#[derive(Deserialize)]
pub struct WorkspaceFileSearchQuery {
    pub session_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub dirs_only: Option<bool>,
}

/// `GET /api/workspaces/files`: fast `@file` fuzzy search powered by `xai-fuzzy-file-search`.
pub async fn search_workspace_files_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(query): Query<WorkspaceFileSearchQuery>,
) -> Result<Json<Vec<ea_workspace::fuzzy::WorkspaceFuzzyMatch>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let scoped = state.departments.has_jobs();
    let denied = || (StatusCode::FORBIDDEN, "Workspace access denied".to_string());
    let authorized_root = || -> Result<PathBuf,(StatusCode,String)> {
        let caller = crate::authz::signed(&state,&headers)?;
        let meta = crate::WorkspaceResolver(&state).readable(&caller,query.session_id.as_deref(),query.cwd.as_deref().map(Path::new))
            .ok_or_else(denied)?;
        Ok(meta.cwd.clone())
    };
    let root = if scoped {
        authorized_root()?
    } else if let Some(raw) = query.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let candidate = PathBuf::from(raw);
        let canonical = dunce::canonicalize(&candidate)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("Invalid workspace path: {e}")))?;
        let data = dunce::canonicalize(&state.data_dir).unwrap_or_else(|_| state.data_dir.clone());
        let allowed_managed = canonical.starts_with(data.join("workspaces"));
        if !allowed_managed && canonical.starts_with(&data) {
            return Err((
                StatusCode::FORBIDDEN,
                "Cannot search daemon-private data directory".to_string(),
            ));
        }
        canonical
    } else {
        let managed = state.data_dir.join("workspaces");
        let _ = std::fs::create_dir_all(&managed);
        dunce::canonicalize(&managed).unwrap_or(managed)
    };

    let q = query.q;
    let limit = query.limit.unwrap_or(40).clamp(1, 200);
    let dirs_only = query.dirs_only.unwrap_or(false);
    let expected = root.clone();
    let hits = tokio::task::spawn_blocking(move || {
        let mut hits = ea_workspace::fuzzy::search_workspace_files(&root, &q, limit, dirs_only);
        if scoped {
            hits.retain(|hit| dunce::canonicalize(root.join(&hit.path))
                .is_ok_and(|path| path.starts_with(&root)));
        }
        hits
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if scoped && authorized_root()? != expected { return Err(denied()); }
    Ok(Json(hits))
}

// --- Agent Session Spawning, Worktree Diff & Submission RBAC ---

#[derive(Deserialize)]
pub struct CreateAgentSessionRequest {
    pub project_id: Option<String>,
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<PathBuf>,
    pub mode: Option<AgentMode>,
    pub provider: Option<ProviderConfig>,
    pub security: Option<SecurityPreset>,
    pub use_worktree: Option<bool>,
}

pub async fn create_agent_session(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
    Json(req): Json<CreateAgentSessionRequest>,
) -> Result<Json<SessionMeta>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let meta = state
        .create_session_for_agent_with_prefix(
            req.title,
            req.cwd,
            req.mode,
            req.provider,
            req.security,
            Some(agent_id),
            Some(caller.id),
            req.use_worktree,
            None,
            req.project_id,
        )
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(meta))
}

#[derive(Serialize)]
pub struct WorktreeDiffResponse {
    pub session_id: String,
    pub isolated: bool,
    pub cwd: PathBuf,
    pub source_repo_cwd: Option<PathBuf>,
    pub diff: String,
}

pub async fn get_session_worktree_diff(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<WorktreeDiffResponse>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let Some(handle) = state.ensure_session_loaded(&id).await else {
        return Err((StatusCode::NOT_FOUND, "session not found".to_string()));
    };
    let meta = handle.meta.lock().clone();
    if !session_read_allowed(&state, &headers, &caller, &meta) {
        return Err((StatusCode::FORBIDDEN, "access denied to session".to_string()));
    }
    let diff = ea_workspace::checkpoint::diff_worktree_status(&meta.cwd)
        .unwrap_or_else(|e| format!("Failed to inspect worktree diff: {e}"));
    Ok(Json(WorktreeDiffResponse {
        session_id: meta.session_id,
        isolated: meta.source_repo_cwd.is_some(),
        cwd: meta.cwd,
        source_repo_cwd: meta.source_repo_cwd,
        diff,
    }))
}

#[derive(Deserialize)]
pub struct ActiveClaimsQuery {
    pub repo_cwd: String,
    pub exclude_session_id: Option<String>,
}

/// Lists active or unmerged teammate session claims against `repo_cwd`.
pub async fn list_repo_active_claims(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<ActiveClaimsQuery>,
) -> Result<Json<Vec<PeerTaskSummary>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let trimmed = q.repo_cwd.trim();
    if trimmed.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "repo_cwd is required".to_string()));
    }
    let owner = if state.departments.has_jobs() {
        let caller = crate::authz::signed(&state,&headers)?;
        crate::WorkspaceResolver(&state).readable(&caller,None,Some(Path::new(trimmed)))
            .ok_or((StatusCode::FORBIDDEN,"Workspace access denied".to_string()))?;
        Some(caller.id)
    } else { None };
    let mut list = state.repo_ledger.list_for_repo(
        std::path::Path::new(trimmed),
        q.exclude_session_id.as_deref(),
    );
    if let Some(id)=owner { list.retain(|claim|claim.caller_id.as_ref()==Some(&id)); }
    Ok(Json(list))
}

#[derive(Deserialize, Default)]
pub struct WorktreeApplyRequest {
    #[serde(default)]
    pub dry_run: bool,
}

/// Previews (`dry_run: true`) or applies an isolated worktree's changes (`git apply --3way`)
/// back onto its `source_repo_cwd` while holding the repository `RawDirWriteLock`.
pub async fn apply_session_worktree(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<WorktreeApplyRequest>>,
) -> Result<Json<ea_workspace::checkpoint::WorktreeApplyOutcome>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let dry_run = body.map(|b| b.0.dry_run).unwrap_or(false);

    let meta = if let Some(handle) = state.sessions.get(&id) {
        if handle.is_turn_active() {
            return Err((
                StatusCode::CONFLICT,
                "Cannot apply worktree while a turn is currently running in this session."
                    .to_string(),
            ));
        }
        handle.meta.lock().clone()
    } else {
        state
            .session_store
            .get(&id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or((StatusCode::NOT_FOUND, "session not found".to_string()))?
    };

    let Some(source_repo_cwd) = meta.source_repo_cwd.clone() else {
        return Err((
            StatusCode::BAD_REQUEST,
            "Session is not backed by an isolated Git worktree.".to_string(),
        ));
    };

    let is_owner = meta.caller_id.as_deref() == Some(caller.id.as_str());
    let is_sys_admin = caller.system_role.can_configure_system();
    let is_team_approver = meta
        .agent_id
        .as_deref()
        .and_then(|aid| state.agent_store.get(aid).ok().flatten())
        .is_some_and(|a| a.kind == AgentKind::TeamBot && a.can_approve(&caller.id));

    if !is_sys_admin && !is_owner && !is_team_approver {
        return Err((
            StatusCode::FORBIDDEN,
            "Only the session owner, Team Bot approver, or System Admin may apply this worktree."
                .to_string(),
        ));
    }

    let _raw_guard = state
        .repo_ledger
        .raw_dir_mutex(&source_repo_cwd)
        .lock_owned()
        .await;
    let wt_cwd = meta.cwd.clone();
    let src_cwd = source_repo_cwd.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        ea_workspace::checkpoint::apply_worktree_to_source_repo(&wt_cwd, &src_cwd, dry_run)
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if outcome.applied && !outcome.conflict {
        state.repo_ledger.remove_session(&id);
    }

    Ok(Json(outcome))
}

pub async fn submit_session_op(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(sub): Json<Submission>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let Some(handle) = state.ensure_session_loaded(&id).await else {
        return Err((StatusCode::NOT_FOUND, "session not found".to_string()));
    };
    let is_approval = matches!(sub.op, ea_protocol::Op::ApprovalDecision { .. });
    let meta = handle.meta.lock().clone();
    if !is_approval && !session_read_allowed(&state, &headers, &caller, &meta) {
        return Err((StatusCode::FORBIDDEN, "access denied to session".to_string()));
    }
    let key=crate::execution_store::request_key(&sub);
    let mut receipt = state
        .submit_with_rbac_receipt_async(&handle, &caller.id, sub)
        .await
        .map_err(|rej| (rej.status, rej.message))?;
    if receipt.run_id.is_none()
        && meta.department_id.is_some()
        && let Some(key) = key
        && let Some(run) = state.executions.lookup(&id, &caller.id, &key)
    {
        receipt.run_id = Some(run);
    }
    Ok(Json(serde_json::to_value(&receipt).unwrap_or_else(|_| json!({ "accepted": true }))))
}

#[derive(Deserialize)]
pub struct AttachmentReadyRequest {
    pub state: InputAttachmentState,
    #[serde(default)]
    pub attachment: Option<AttachmentRef>,
    #[serde(default)]
    pub error: Option<String>,
}

pub async fn get_session_input_status(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((id, message_id)): AxumPath<(String, String)>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let Some(meta) = state
        .session_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    else {
        return Err((StatusCode::NOT_FOUND, "session not found".to_string()));
    };
    if !session_read_allowed(&state, &headers, &caller, &meta) {
        return Err((StatusCode::FORBIDDEN, "access denied to session".to_string()));
    }
    let Some(rec) = state
        .executions
        .get_session_input(&caller.id, &id, &message_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    else {
        return Err((StatusCode::NOT_FOUND, "session input not found".to_string()));
    };
    Ok(Json(serde_json::to_value(
        crate::continuous_chat::receipt_from_record(&rec),
    ).unwrap_or_else(|_| json!({ "accepted": true }))))
}

pub async fn mark_session_input_attachment_ready(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((id, message_id, attachment_id)): AxumPath<(String, String, String)>,
    Json(req): Json<AttachmentReadyRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let Some(handle) = state.ensure_session_loaded(&id).await else {
        return Err((StatusCode::NOT_FOUND, "session not found".to_string()));
    };
    let meta = handle.meta.lock().clone();
    if !session_read_allowed(&state, &headers, &caller, &meta) {
        return Err((StatusCode::FORBIDDEN, "access denied to session".to_string()));
    }
    let is_group = meta.agent_kind == Some(AgentKind::Group) || handle.is_group_session();
    if !is_group
        && !(meta.caller_id.as_deref() == Some(caller.id.as_str())
            || (meta.agent_id.is_none() && meta.caller_id.is_none()))
    {
        return Err((StatusCode::FORBIDDEN, "Session belongs to another employee".to_string()));
    }
    state
        .handle_attachment_ready(
            &handle,
            &caller,
            &meta,
            &message_id,
            &attachment_id,
            req.state,
            req.attachment,
            req.error,
        )
        .map_err(|rej| (rej.status, rej.message))?;
    Ok(Json(json!({
        "ok": true,
        "client_turn_id": message_id,
        "attachment_id": attachment_id,
        "state": req.state,
    })))
}

#[derive(Deserialize)]
pub struct RenameSessionRequest {
    pub title: String,
}

/// Renames an existing session cleanly in SQLite and broadcasts `SessionConfigured`.
pub async fn rename_session(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<RenameSessionRequest>,
) -> Result<Json<SessionMeta>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let title = req.title.trim();
    if title.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "title cannot be empty".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let existing_meta = state
        .session_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "session not found".to_string()))?;
    if !session_read_allowed(&state, &headers, &caller, &existing_meta) {
        return Err((StatusCode::FORBIDDEN, "access denied to session".to_string()));
    }
    if let Some((_, handle)) = state
        .sessions
        .get(&id)
        .map(|h| (id.clone(), h.clone()))
    {
        let mut updated = {
            let mut m = handle.meta.lock();
            m.title = title.to_string();
            m.updated_at_ms = now_ms();
            m.clone()
        };
        state
            .session_store
            .upsert(&updated)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        updated.provider = updated.provider.redacted();
        return Ok(Json(updated));
    }
    let mut stored = state
        .session_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "session not found".to_string()))?;
    stored.title = title.to_string();
    stored.updated_at_ms = now_ms();
    state
        .session_store
        .upsert(&stored)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    stored.provider = stored.provider.redacted();
    Ok(Json(stored))
}

/// Terminates any live session actor, deletes persisted state, and cleans up isolated worktrees.
pub async fn delete_session(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if let Some(meta) = state
        .session_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        && !session_read_allowed(&state, &headers, &caller, &meta)
    {
        return Err((StatusCode::FORBIDDEN, "access denied to session".to_string()));
    }
    if let Some((_, handle)) = state.sessions.remove(&id) {
        handle.shutdown();
    }
    state.repo_ledger.remove_session(&id);
    let meta_opt = state
        .session_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let deleted = state
        .session_store
        .delete(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let sess_dir = state.data_dir.join("sessions").join(&id);
    if sess_dir.exists() {
        let _ = std::fs::remove_dir_all(&sess_dir);
    }

    if let Some(meta) = meta_opt
        && let Some(source_repo) = meta.source_repo_cwd
    {
        if source_repo.join(".git").exists() {
            let _ = std::process::Command::new("git")
                .current_dir(&source_repo)
                .args(["worktree", "remove", "--force"])
                .arg(&meta.cwd)
                .output();
        }
        if meta.cwd.exists() {
            let _ = std::fs::remove_dir_all(&meta.cwd);
        }
    }

    Ok(Json(json!({ "deleted": deleted })))
}

#[derive(Deserialize)]
pub struct PtyWsQuery {
    pub token: Option<String>,
}

/// WebSocket bidirectional stream for an active `ptyctl` PTY session inside `session_id`.
pub async fn pty_ws_handler(
    ws: axum::extract::WebSocketUpgrade,
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((session_id, pty_id)): AxumPath<(String, String)>,
    Query(q): Query<PtyWsQuery>,
) -> Result<axum::response::Response, StatusCode> {
    // Terminal input is an execution capability. Transcript access alone
    // (including group membership and read-only roles) must never grant it.
    if q.token.is_some() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let principal = crate::authz::signed(&state, &headers).map_err(|e| e.0)?;
    let token = signed_in_token(&headers).ok_or(StatusCode::UNAUTHORIZED)?.to_owned();
    let meta = state.session_store.get(&session_id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?.ok_or(StatusCode::NOT_FOUND)?;
    let allowed = move |state: &GatewayState, meta: &SessionMeta| {
        state.agent_store.is_auth_session_active(&token, &principal.id)
            && meta.caller_id.as_deref() == Some(&principal.id)
            && meta.agent_kind != Some(AgentKind::Group)
            && state.can_read_session(&principal, meta)
            && meta.agent_id.as_ref().is_none_or(|id| {
                state.agent_store.get(id).ok().flatten()
                    .and_then(|agent| agent.effective_role_for(&state.agent_store.resolve_principal(&principal.id)))
                    .is_some_and(|role| matches!(role, ea_protocol::BotAccessRole::Owner | ea_protocol::BotAccessRole::Manager))
            })
    };
    if !allowed(&state, &meta) { return Err(StatusCode::FORBIDDEN); }
    let Some(handle) = state.ensure_session_loaded(&session_id).await else {
        return Err(StatusCode::NOT_FOUND);
    };
    let pty_mgr = handle.pty_manager();
    let Some(mut rx) = pty_mgr.subscribe(&pty_id) else {
        return Err(StatusCode::NOT_FOUND);
    };
    Ok(ws.on_upgrade(move |socket| async move {
        use axum::extract::ws::Message;
        use futures_util::{SinkExt, StreamExt};
        let (mut sender, mut receiver) = socket.split();
        let mut refresh = tokio::time::interval(std::time::Duration::from_secs(15));
        loop {
            tokio::select! {
                _ = refresh.tick() => {
                    if !allowed(&state, &handle.meta.lock().clone()) { break; }
                }
                bytes = rx.recv() => {
                    let Ok(bytes) = bytes else { break; };
                    if !allowed(&state, &handle.meta.lock().clone()) { break; }
                    if sender.send(Message::Binary(bytes.into())).await.is_err() { break; }
                }
                incoming = receiver.next() => {
                    let Some(Ok(msg)) = incoming else { break; };
                    if !allowed(&state, &handle.meta.lock().clone()) { break; }
                    let bytes = match &msg {
                        Message::Text(txt) => txt.as_bytes(),
                        Message::Binary(bin) => bin.as_ref(),
                        Message::Close(_) => break,
                        _ => continue,
                    };
                    if pty_mgr.send_raw_bytes(&pty_id, bytes).await.is_err() { break; }
                }
            }
        }
    }))
}

pub(crate) fn sanitize_handle(name: &str) -> String {
    let s: String = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
        .collect();
    let trimmed = s.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "bot".to_string()
    } else {
        trimmed
    }
}

#[derive(Deserialize)]
pub struct SessionSearchQuery {
    pub q: String,
    pub cwd: Option<String>,
    pub limit: Option<usize>,
}

/// Full-text BM25 search across sessions backed by `xai-grok-session-search`,
/// enforcing strict multi-tenant RBAC session visibility for the authenticated caller.
pub async fn search_sessions_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(query): Query<SessionSearchQuery>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let q = query.q.trim();
    if q.is_empty() {
        return Ok(Json(json!({ "query": "", "results": [] })));
    }
    // Lazily ensure caller-visible sessions are indexed in FTS5 before querying.
    let all_sessions = state
        .session_store
        .list()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut visible_ids = std::collections::HashSet::new();
    for meta in &all_sessions {
        if state.can_read_session(&caller, meta) {
            visible_ids.insert(meta.session_id.clone());
            let rollout_path = state
                .data_dir
                .join("sessions")
                .join(&meta.session_id)
                .join("rollout.jsonl");
            let body = std::fs::read_to_string(&rollout_path).unwrap_or_default();
            let redacted = xai_grok_secrets::redact_secrets(&body);
            let _ = state.session_search.upsert_session(
                &meta.session_id,
                &meta.cwd.to_string_lossy(),
                &meta.title,
                meta.updated_at_ms / 1000,
                &redacted,
            );
        }
    }

    let limit = query.limit.unwrap_or(20).clamp(1, 50);
    let hits = state
        .session_search
        .search_visible(q, query.cwd.as_deref(), limit, |sid| {
            visible_ids.contains(sid)
        })
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(json!({
        "query": q,
        "count": hits.len(),
        "results": hits,
    })))
}

#[derive(Deserialize)]
pub struct ExportDiagnosticsRequest {
    pub session_id: String,
    #[serde(default)]
    pub include_base64: bool,
}

/// Exports a secret-redacted session trace archive (`.tar.gz`) using `xai-grok-feedback::build_session_archive`
/// + `xai-grok-secrets::redact_secrets` for enterprise IT support diagnostics.
pub async fn export_diagnostics_archive_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<ExportDiagnosticsRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let meta = state
        .session_store
        .get(&req.session_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "session not found".to_string()))?;
    if !state.can_read_session(&caller, &meta) {
        return Err((StatusCode::FORBIDDEN, "session access denied".to_string()));
    }

    let session_dir = state.data_dir.join("sessions").join(&meta.session_id);
    // Stage a secret-redacted copy into an isolated temp directory before archiving.
    let staging = tempfile::tempdir()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if session_dir.is_dir() {
        for entry in std::fs::read_dir(&session_dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_file()
                && let Some(name) = path.file_name()
                && let Ok(text) = std::fs::read_to_string(&path)
            {
                let redacted = xai_grok_secrets::redact_secrets(&text);
                let _ = std::fs::write(staging.path().join(name), redacted.as_bytes());
            }
        }
    }
    let archive_bytes = xai_grok_feedback::build_session_archive(staging.path(), &meta.session_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut payload = json!({
        "session_id": meta.session_id,
        "archive_bytes": archive_bytes.len(),
        "format": "tar.gz",
        "redacted": true,
    });
    if req.include_base64 {
        use base64::Engine;
        payload["archive_base64"] =
            json!(base64::engine::general_purpose::STANDARD.encode(&archive_bytes));
    }
    Ok(Json(payload))
}

#[derive(Deserialize)]
pub struct PluginScanQuery {
    pub dir: PathBuf,
}

/// Scans an enterprise plugin marketplace directory via `xai-grok-plugin-marketplace`.
pub async fn scan_plugin_marketplace_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(query): Query<PluginScanQuery>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "admin permission required to scan plugin marketplaces".to_string(),
        ));
    }
    let entries = ea_extensions::scan_enterprise_plugin_marketplace(&query.dir);
    Ok(Json(json!({
        "dir": query.dir.to_string_lossy(),
        "count": entries.len(),
        "plugins": entries,
    })))
}
