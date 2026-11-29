use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use ea_extensions::SkillRegistry;
use ea_protocol::{
    AgentMode, HookRuleRecord, McpServerStatus, McpTransportSpec, MemoryRecord, MemoryScope,
    RoutineRecord, RoutineTrigger, SkillRecord,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::GatewayState;

// ===========================================================================
// Routines & Inbound Webhooks
// ===========================================================================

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
}

pub async fn list_routines(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<RoutineRecord>>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let list = state
        .scheduler
        .list()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(list))
}

pub async fn create_routine(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<CreateRoutineRequest>,
) -> Result<Json<RoutineRecord>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let rec = state
        .scheduler
        .create(req.name, req.cwd, req.prompt, req.mode, req.trigger, req.enabled)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(rec))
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
    let updated = state
        .scheduler
        .set_enabled(&id, req.enabled)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "routine not found".to_string()))?;
    Ok(Json(updated))
}

pub async fn delete_routine(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let deleted = state
        .scheduler
        .delete(&id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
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
    let exec: Arc<dyn ea_scheduler::RoutineExecutor> = state.clone();
    let session_id = state
        .scheduler
        .trigger_now(&id, &exec, "manual", None)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(TriggerRoutineResponse {
        routine_id: id,
        session_id,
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
    Ok(Json(list))
}

pub async fn upsert_mcp_server(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<UpsertMcpRequest>,
) -> Result<Json<McpServerStatus>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let status = state
        .mcp_hub
        .upsert_and_connect(req.id, req.name, req.enabled, req.spec)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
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
    let status = state
        .mcp_hub
        .refresh_server(&id)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(status))
}

pub async fn delete_mcp_server(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let deleted = state
        .mcp_hub
        .remove_server(&id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({ "deleted": deleted })))
}

// ===========================================================================
// Active Memory, Skills & Lifecycle Hooks
// ===========================================================================

#[derive(Deserialize)]
pub struct MemoryQuery {
    pub workspace_cwd: Option<PathBuf>,
    pub q: Option<String>,
}

#[derive(Deserialize)]
pub struct UpsertMemoryRequest {
    #[serde(default)]
    pub scope: MemoryScope,
    pub workspace_cwd: Option<PathBuf>,
    pub key: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

pub async fn list_memories(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<MemoryQuery>,
) -> Result<Json<Vec<MemoryRecord>>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let rows = if let Some(query_str) = q.q.as_deref().filter(|s| !s.trim().is_empty()) {
        state
            .memory_store
            .search(query_str, q.workspace_cwd.as_deref(), 100)
    } else {
        state.memory_store.list(q.workspace_cwd.as_deref(), 100)
    }
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(rows))
}

pub async fn upsert_memory(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<UpsertMemoryRequest>,
) -> Result<Json<MemoryRecord>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let rec = state
        .memory_store
        .upsert(
            req.scope,
            req.workspace_cwd.as_deref(),
            &req.key,
            &req.content,
            req.tags,
        )
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(rec))
}

pub async fn delete_memory(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let deleted = state
        .memory_store
        .delete(&id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({ "deleted": deleted })))
}

#[derive(Deserialize)]
pub struct SkillQuery {
    pub workspace_cwd: Option<PathBuf>,
}

#[derive(Deserialize)]
pub struct SaveSkillRequest {
    pub name: String,
    pub description: String,
    pub instructions: String,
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

pub async fn save_skill(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<SaveSkillRequest>,
) -> Result<Json<SkillRecord>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let rec = SkillRegistry::save_skill(&state.data_dir, &req.name, &req.description, &req.instructions)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(rec))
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
    Ok(Json(rec))
}

pub async fn delete_hook(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let deleted = state
        .hooks
        .delete_rule(&id)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({ "deleted": deleted })))
}
