//! Group room cancellation and shared-artifact APIs.

use std::path::Path;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use ea_protocol::{GroupSharedArtifact, Op, Submission, now_ms};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::GatewayState;
use crate::routes_ext::resolve_caller_principal;

#[derive(Deserialize)]
pub struct CancelGroupTurnRequest {
    pub reason: Option<String>,
}

pub async fn cancel_group_member_turn(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((room_session_id, agent_id)): AxumPath<(String, String)>,
    body: Option<Json<CancelGroupTurnRequest>>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let Some(room_handle) = state.ensure_session_loaded(&room_session_id).await else {
        return Err((StatusCode::NOT_FOUND, "group room session not found".to_string()));
    };
    if !state.can_read_session(&caller, &room_handle.meta.lock().clone()) {
        return Err((StatusCode::FORBIDDEN, "access denied to group room".to_string()));
    }
    let key = (format!("room_worker:{room_session_id}"), agent_id.clone());
    let Some(worker_sid) = state
        .bot_router
        .worker_session_id(&(format!("room_active:{room_session_id}"), agent_id.clone()))
        .or_else(|| state.bot_router.worker_session_id(&key))
    else {
        return Err((
            StatusCode::NOT_FOUND,
            "member has no active worker session in this room".to_string(),
        ));
    };
    let Some(worker) = state.ensure_session_loaded(&worker_sid).await else {
        return Err((StatusCode::NOT_FOUND, "worker session not found".to_string()));
    };
    worker
        .submit(Submission {
            id: format!("cancel_group_{}", uuid::Uuid::new_v4()),
            session_id: worker_sid.clone(),
            op: Op::Interrupt,
        })
        .map_err(|e| (StatusCode::CONFLICT, e.to_string()))?;
    room_handle.emit_event_msg(ea_protocol::EventMsg::GroupMemberSettlement {
        agent_id: agent_id.clone(),
        handle: String::new(),
        name: String::new(),
        status: "cancelled".to_string(),
        detail: body
            .and_then(|b| b.0.reason)
            .filter(|r| !r.trim().is_empty())
            .or_else(|| Some("cancelled by user".to_string())),
    });
    Ok(Json(json!({
        "delivered": true,
        "agent_id": agent_id,
        "session_id": worker_sid
    })))
}

pub async fn list_session_artifacts(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(session_id): AxumPath<String>,
) -> Result<Json<Vec<GroupSharedArtifact>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let meta = state
        .session_store
        .get(&session_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "session not found".to_string()))?;
    if !state.can_read_session(&caller, &meta) {
        return Err((StatusCode::FORBIDDEN, "access denied to session".to_string()));
    }
    let mut rows = Vec::new();
    collect_artifacts(&meta.cwd, &meta.cwd, 0, &mut rows);
    rows.sort_by_key(|r| std::cmp::Reverse(r.updated_at_ms));
    rows.truncate(200);
    Ok(Json(rows))
}

fn collect_artifacts(root: &Path, dir: &Path, depth: usize, out: &mut Vec<GroupSharedArtifact>) {
    if depth > 4 || out.len() > 500 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if matches!(
                name.as_str(),
                ".git" | ".hg" | ".svn" | "node_modules" | "target" | "dist" | "build"
                    | ".next" | ".venv" | "venv" | "__pycache__" | ".cache" | "vendor"
            ) || name.starts_with('.')
            {
                continue;
            }
            collect_artifacts(root, &path, depth + 1, out);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let kind = match ext.as_str() {
            "md" | "markdown" => "markdown",
            "html" | "htm" => "html",
            "svg" => "svg",
            "json" => "json",
            "csv" => "csv",
            _ => continue,
        };
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let updated_at_ms = metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| i64::try_from(d.as_millis()).unwrap_or(now_ms()))
            .unwrap_or_else(now_ms);
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .to_string();
        out.push(GroupSharedArtifact {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or(name),
            path: rel,
            kind: kind.to_string(),
            byte_size: metadata.len(),
            updated_at_ms,
        });
    }
}


#[derive(Deserialize)]
pub struct ArtifactContentQuery {
    pub path: String,
}

pub async fn read_session_artifact(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(session_id): AxumPath<String>,
    Query(q): Query<ArtifactContentQuery>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let meta = state
        .session_store
        .get(&session_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "session not found".to_string()))?;
    if !crate::routes_ext::session_read_allowed(&state, &headers, &caller, &meta) {
        return Err((StatusCode::FORBIDDEN, "access denied to session".to_string()));
    }
    let rel = std::path::Path::new(q.path.trim());
    if rel.is_absolute() || rel.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err((StatusCode::BAD_REQUEST, "invalid artifact path".to_string()));
    }
    let root = dunce::canonicalize(&meta.cwd)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let target = dunce::canonicalize(root.join(rel))
        .map_err(|_| (StatusCode::NOT_FOUND, "artifact not found".to_string()))?;
    if !target.starts_with(&root) {
        return Err((StatusCode::FORBIDDEN, "artifact escapes workspace".to_string()));
    }
    let ext = target
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let kind = match ext.as_str() {
        "md" | "markdown" => "markdown",
        "html" | "htm" => "html",
        "svg" => "svg",
        "json" => "json",
        "csv" => "csv",
        _ => return Err((StatusCode::BAD_REQUEST, "unsupported artifact type".to_string())),
    };
    let bytes = std::fs::read(&target)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if bytes.len() > 512 * 1024 {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "artifact exceeds 512 KB preview limit".to_string()));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| (StatusCode::BAD_REQUEST, "artifact is not UTF-8 text".to_string()))?;
    Ok(Json(json!({
        "name": target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        "path": rel.to_string_lossy(),
        "kind": kind,
        "text": text,
        "truncated": false
    })))
}
