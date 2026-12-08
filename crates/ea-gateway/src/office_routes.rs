use std::sync::Arc;

use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use ea_core::office::templates::{self, Template};
use ea_protocol::PrincipalRecord;
use serde::Deserialize;

use crate::{GatewayState, routes_ext::resolve_caller_principal};

type ApiError = (StatusCode, String);

fn internal(error: impl std::fmt::Display) -> ApiError {
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

fn authenticated(state: &GatewayState, headers: &HeaderMap) -> Result<PrincipalRecord, ApiError> {
    if !state.is_authorized(headers, None)
        || !headers
            .get("x-ea-session-token")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|token| !token.trim().is_empty())
    {
        return Err((
            StatusCode::UNAUTHORIZED,
            "Employee sign-in is required".into(),
        ));
    }
    resolve_caller_principal(state, headers)
}

fn admin(state: &GatewayState, headers: &HeaderMap) -> Result<PrincipalRecord, ApiError> {
    let caller = authenticated(state, headers)?;
    if !caller.system_role.can_manage_team_bots() {
        return Err((
            StatusCode::FORBIDDEN,
            "Office template management requires an administrator".into(),
        ));
    }
    Ok(caller)
}

fn can_manage_scope(
    state: &GatewayState,
    caller: &PrincipalRecord,
    scope: Option<&str>,
) -> Result<(), ApiError> {
    if let Some(id) = scope {
        let agent = state
            .agent_store
            .get(id)
            .map_err(internal)?
            .ok_or_else(|| (StatusCode::NOT_FOUND, "Agent not found".into()))?;
        if !agent.can_manage_by(caller) {
            return Err((StatusCode::FORBIDDEN, "Access denied to this agent".into()));
        }
    }
    Ok(())
}

pub async fn list_templates(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<Template>>, ApiError> {
    let caller = authenticated(&state, &headers)?;
    let visible = state
        .agent_store
        .list_visible_for_principal(&caller)
        .map_err(internal)?;
    Ok(Json(
        templates::list(&state.data_dir)
            .into_iter()
            .filter(|t| {
                t.agent_id
                    .as_ref()
                    .is_none_or(|id| visible.iter().any(|a| &a.id == id))
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
pub struct UploadTemplate {
    name: String,
    #[serde(default)]
    description: String,
    agent_id: Option<String>,
    data_base64: String,
}

pub async fn upload_template(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<UploadTemplate>,
) -> Result<(StatusCode, Json<Template>), ApiError> {
    let caller = admin(&state, &headers)?;
    can_manage_scope(&state, &caller, req.agent_id.as_deref())?;
    if req.data_base64.len() > templates::MAX_TEMPLATE_BYTES.div_ceil(3) * 4 {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "Template exceeds 30 MB".into(),
        ));
    }
    let bytes = STANDARD
        .decode(req.data_base64.trim())
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid Base64 template".into()))?;
    if bytes.len() > templates::MAX_TEMPLATE_BYTES {
        return Err((
            StatusCode::PAYLOAD_TOO_LARGE,
            "Template exceeds 30 MB".into(),
        ));
    }
    let data_dir = state.data_dir.clone();
    let template = tokio::task::spawn_blocking(move || {
        templates::upload(&data_dir, &bytes, req.name, req.description, req.agent_id)
    })
    .await
    .map_err(internal)?
    .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    Ok((StatusCode::CREATED, Json(template)))
}

pub async fn delete_template(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let caller = admin(&state, &headers)?;
    if templates::is_builtin(&id) {
        return Err((
            StatusCode::FORBIDDEN,
            "Built-in templates cannot be removed".into(),
        ));
    }
    let item = templates::metadata(&state.data_dir, &id)
        .ok_or_else(|| (StatusCode::NOT_FOUND, "Template not found".into()))?;
    can_manage_scope(&state, &caller, item.agent_id.as_deref())?;
    if templates::delete(&state.data_dir, &id).map_err(internal)? {
        Ok(Json(serde_json::json!({"deleted":true})))
    } else {
        Err((StatusCode::NOT_FOUND, "Template not found".into()))
    }
}
