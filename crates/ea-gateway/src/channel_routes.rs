//! Slack / Microsoft Teams installation and inbound message bridge APIs.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use ea_protocol::{
    AgentKind, ChannelIdentityLink, ChannelInboundEvent, ChannelInstallation, MessageAuthor, Op,
    PrincipalRecord, Submission,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::GatewayState;
use crate::routes_ext::{project_agent_for_viewer, resolve_caller_principal};

#[derive(Deserialize)]
pub struct ConnectChannelRequest {
    pub workspace_or_tenant_id: String,
    #[serde(default)]
    pub workspace_name: String,
    pub bot_token_secret_name: Option<String>,
    pub signing_secret: Option<String>,
}

#[derive(Deserialize)]
pub struct ApproveChannelRequest {
    pub workspace_or_tenant_id: String,
}

#[derive(Deserialize)]
pub struct DisconnectChannelQuery {
    pub workspace_id: Option<String>,
}

#[derive(Deserialize)]
pub struct IdentityLinkRequest {
    pub external_user_id: String,
    pub principal_id: String,
}

fn normalize_provider(provider: &str) -> Result<&str, (StatusCode, String)> {
    match provider {
        "slack" => Ok("slack"),
        "teams" => Ok("teams"),
        other => Err((
            StatusCode::BAD_REQUEST,
            format!("unsupported channel provider `{other}`; use slack or teams"),
        )),
    }
}

fn require_agent(
    state: &GatewayState,
    caller: &PrincipalRecord,
    agent_id: &str,
) -> Result<ea_protocol::AgentProfile, (StatusCode, String)> {
    let agent = state
        .agent_store
        .get(agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if project_agent_for_viewer(state, caller, &agent).is_none() {
        return Err((StatusCode::FORBIDDEN, "agent is not visible".to_string()));
    }
    if agent.kind != AgentKind::TeamBot {
        return Err((StatusCode::BAD_REQUEST, "channels are only supported for Team Bots".to_string()));
    }
    Ok(agent)
}

fn can_install(agent: &ea_protocol::AgentProfile, caller: &PrincipalRecord) -> bool {
    agent.can_manage_by(caller)
        || caller.system_role.can_manage_team_bots()
        || caller.system_role.can_configure_system()
}

pub async fn list_channels(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
) -> Result<Json<Vec<ChannelInstallation>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    require_agent(&state, &caller, &agent_id)?;
    let rows = state
        .channels
        .list(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(rows))
}

pub async fn connect_channel(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((agent_id, provider)): AxumPath<(String, String)>,
    Json(req): Json<ConnectChannelRequest>,
) -> Result<Json<ChannelInstallation>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let provider = normalize_provider(&provider)?;
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = require_agent(&state, &caller, &agent_id)?;
    if !can_install(&agent, &caller) {
        return Err((
            StatusCode::FORBIDDEN,
            "Only Bot managers / Team Bot administrators may connect channels".to_string(),
        ));
    }
    let workspace_id = req.workspace_or_tenant_id.trim();
    if workspace_id.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "workspace_or_tenant_id is required".to_string(),
        ));
    }
    let status = if caller.system_role.can_configure_system() {
        "connected"
    } else {
        "pending_admin_approval"
    };
    let row = state
        .channels
        .connect(
            &agent_id,
            provider,
            workspace_id,
            req.workspace_name.trim(),
            status,
            req.bot_token_secret_name.as_deref(),
            req.signing_secret.as_deref(),
            &caller.id,
        )
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(row))
}

pub async fn approve_channel(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((agent_id, provider)): AxumPath<(String, String)>,
    Json(req): Json<ApproveChannelRequest>,
) -> Result<Json<ChannelInstallation>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let provider = normalize_provider(&provider)?;
    let caller = resolve_caller_principal(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator approval is required".to_string(),
        ));
    }
    require_agent(&state, &caller, &agent_id)?;
    let row = state
        .channels
        .approve(
            &agent_id,
            provider,
            req.workspace_or_tenant_id.trim(),
            &caller.id,
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((
            StatusCode::NOT_FOUND,
            "no pending installation for this workspace".to_string(),
        ))?;
    Ok(Json(row))
}

pub async fn disconnect_channel(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((agent_id, provider)): AxumPath<(String, String)>,
    Query(q): Query<DisconnectChannelQuery>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let provider = normalize_provider(&provider)?;
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = require_agent(&state, &caller, &agent_id)?;
    if !can_install(&agent, &caller) {
        return Err((StatusCode::FORBIDDEN, "not permitted to uninstall channels".to_string()));
    }
    let workspace_id = q
        .workspace_id
        .as_deref()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .ok_or((StatusCode::BAD_REQUEST, "workspace_id is required".to_string()))?;
    let deleted = state
        .channels
        .disconnect(&agent_id, provider, workspace_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!({ "deleted": deleted })))
}

pub async fn link_identity(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(provider): AxumPath<String>,
    Json(req): Json<IdentityLinkRequest>,
) -> Result<Json<ChannelIdentityLink>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let provider = normalize_provider(&provider)?;
    let caller = resolve_caller_principal(&state, &headers)?;
    if !(caller.system_role.can_configure_system() || caller.system_role.can_manage_team_bots()) {
        return Err((
            StatusCode::FORBIDDEN,
            "Team Bot administrator privileges required".to_string(),
        ));
    }
    let principal_id = req.principal_id.trim();
    let known = state
        .agent_store
        .list_principals()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .iter()
        .any(|p| p.id == principal_id);
    if !known {
        return Err((StatusCode::BAD_REQUEST, "unknown enterprise principal".to_string()));
    }
    let principal = state.agent_store.resolve_principal(principal_id);
    let link = state
        .channels
        .upsert_identity(provider, req.external_user_id.trim(), &principal.id)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(link))
}

pub async fn inbound_channel_event(
    State(state): State<Arc<GatewayState>>,
    AxumPath((provider, agent_id)): AxumPath<(String, String)>,
    Json(event): Json<ChannelInboundEvent>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if state.is_draining() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "daemon_draining".to_string(),
        ));
    }
    let provider = normalize_provider(&provider)?;
    if event.workspace_id.trim().is_empty()
        || event.external_user_id.trim().is_empty()
        || event.text.trim().is_empty()
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "workspace_id, external_user_id and text are required".to_string(),
        ));
    }
    if !matches!(event.channel_type.as_str(), "dm" | "channel") {
        return Err((
            StatusCode::BAD_REQUEST,
            "channel_type must be `dm` or `channel`".to_string(),
        ));
    }
    let agent = state
        .agent_store
        .get(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if agent.kind != AgentKind::TeamBot {
        return Err((StatusCode::BAD_REQUEST, "channels are only supported for Team Bots".to_string()));
    }
    let installation = state
        .channels
        .get(&agent_id, provider, event.workspace_id.trim())
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "channel installation not found".to_string()))?;
    if installation.status != "connected" {
        return Err((
            StatusCode::CONFLICT,
            format!("channel installation is {}", installation.status),
        ));
    }
    let principal_id = state
        .channels
        .identity_principal(provider, event.external_user_id.trim())
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((
            StatusCode::FORBIDDEN,
            "external identity is not linked to an enterprise employee".to_string(),
        ))?;
    let principal = state.agent_store.resolve_principal(&principal_id);
    if !agent.is_visible_to_principal(&principal) {
        return Err((StatusCode::FORBIDDEN, "employee has no access to this Bot".to_string()));
    }

    let binding_key = if event.channel_type == "dm" {
        format!("dm:{}", principal.id)
    } else {
        format!(
            "thread:{}",
            event.external_thread_id.as_deref().unwrap_or("default")
        )
    };
    let mut session_id = state
        .channels
        .thread_session(&agent_id, provider, &binding_key)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if session_id.is_none()
        && event.channel_type == "dm"
        && let Some(existing) = state
            .session_store
            .list()
            .unwrap_or_default()
            .into_iter()
            .find(|meta| {
                meta.agent_id.as_deref() == Some(agent_id.as_str())
                    && meta.caller_id.as_deref() == Some(principal.id.as_str())
                    && meta.parent_session_id.is_none()
                    && meta.task_id.is_none()
                    && !meta.title.starts_with("[Routine]")
                    && !meta.session_id.starts_with("gw_")
            })
    {
        session_id = Some(existing.session_id);
    }
    if session_id.is_none() {
        let is_department_bot = state
            .departments
            .department_of(&agent_id)
            .ok()
            .flatten()
            .is_some();
        let meta = state
            .create_session_for_agent(
                Some(format!("{} · {}", agent.name, principal.display_name)),
                None,
                None,
                None,
                None,
                Some(agent_id.clone()),
                Some(principal.id.clone()),
                (!is_department_bot).then_some(false),
            )
            .await
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        state
            .channels
            .bind_thread_session(&agent_id, provider, &binding_key, &meta.session_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        session_id = Some(meta.session_id);
    }
    let sid = session_id.unwrap();
    let Some(handle) = state.ensure_session_loaded(&sid).await else {
        return Err((StatusCode::NOT_FOUND, "session not found".to_string()));
    };
    let client_turn_id = event
        .event_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| format!("chan_{provider}_{id}"))
        .unwrap_or_else(|| {
            format!(
                "chan_{provider}_{}_{}",
                event.external_user_id,
                uuid::Uuid::new_v4()
            )
        });
    let session_meta = handle.meta.lock().clone();
    let submission = Submission {
        id: format!("chan_sub_{}", uuid::Uuid::new_v4()),
        session_id: sid.clone(),
        op: Op::UserTurn {
            prompt: event.text.clone(),
            author: Some(MessageAuthor::from_principal(&principal)),
            mentioned_agent_ids: Vec::new(),
            reply_to_seq: None,
            attachments: Vec::new(),
            client_turn_id: Some(client_turn_id.clone()),
            display_text: None,
            initiator: Some("channel_message".to_string()),
            delivery_mode: None,
            in_reply_to_message_id: None,
            client_stream_id: None,
            client_seq: None,
            pending_attachments: Vec::new(),
        },
    };
    state
        .submit_with_rbac(&handle, &principal.id, submission)
        .map_err(|e| {
            let code = if e == "request_key_conflict" {
                StatusCode::CONFLICT
            } else {
                StatusCode::FORBIDDEN
            };
            (code, e)
        })?;
    let run_id = if session_meta.department_id.is_some() {
        state
            .executions
            .lookup(&sid, &principal.id, &client_turn_id)
    } else {
        None
    };
    Ok(Json(json!({
        "accepted": true,
        "session_id": sid,
        "principal_id": principal.id,
        "agent_id": agent_id,
        "provider": provider,
        "run_id": run_id,
    })))
}
