//! Notification inbox REST APIs and the per-employee `/ws/user` push stream.

use std::sync::Arc;

use axum::Json;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ea_protocol::{NotificationPriority, UserPushEvent};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::GatewayState;
use crate::routes_ext::resolve_caller_principal;

#[derive(Deserialize)]
pub struct NotificationListQuery {
    #[serde(default)]
    pub unread_only: bool,
    pub limit: Option<usize>,
}

pub async fn list_notifications(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<NotificationListQuery>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let rows = state
        .notifications
        .list_for_principal(&caller.id, q.unread_only, q.limit.unwrap_or(50))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let unread_count = state.notifications.count_unread(&caller.id);
    Ok(Json(json!({
        "notifications": rows,
        "unread_count": unread_count,
    })))
}

pub async fn mark_read(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let unread_count = state
        .notifications
        .mark_read(&caller.id, &id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = state.user_push_tx.send((
        caller.id.clone(),
        UserPushEvent::NotificationsSynced { unread_count },
    ));
    Ok(Json(json!({ "unread_count": unread_count })))
}

pub async fn mark_all_read(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    state
        .notifications
        .mark_all_read(&caller.id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let unread_count = state.notifications.count_unread(&caller.id);
    let _ = state.user_push_tx.send((
        caller.id.clone(),
        UserPushEvent::NotificationsSynced { unread_count },
    ));
    Ok(Json(json!({ "unread_count": unread_count })))
}

pub async fn clear_read(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let deleted = state
        .notifications
        .clear_read(&caller.id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!({ "deleted": deleted })))
}

#[derive(Deserialize, Default)]
pub struct TestNotificationRequest {
    pub locale: Option<String>,
}

pub async fn test_notification(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    payload: Option<Json<TestNotificationRequest>>,
) -> Result<Json<Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let locale = payload
        .as_ref()
        .and_then(|Json(req)| req.locale.as_deref())
        .unwrap_or("en-US");
    let (title, body) = match locale {
        "zh-CN" => (
            "EnterpriseAgent 通知已可用",
            "这是一条来自桌面工作区的测试通知。",
        ),
        "ja-JP" => (
            "EnterpriseAgent の通知が利用できます",
            "デスクトップワークスペースからのテスト通知です。",
        ),
        _ => (
            "EnterpriseAgent notifications are working",
            "This is a test notification from your desktop workspace.",
        ),
    };
    let notification = state
        .create_user_notification(
            &caller.id,
            "system",
            NotificationPriority::Info,
            title,
            body,
            None,
            None,
            None,
            None,
            None,
        )
        .ok_or((StatusCode::INTERNAL_SERVER_ERROR, "notification insert failed".to_string()))?;
    let unread_count = state.notifications.count_unread(&caller.id);
    Ok(Json(json!({
        "notification": notification,
        "unread_count": unread_count,
    })))
}

#[derive(Deserialize)]
pub struct UserWsQuery {
    token: Option<String>,
    principal_id: Option<String>,
    session_token: Option<String>,
}

pub async fn user_ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<UserWsQuery>,
) -> Response {
    if !state.is_authorized(&headers, q.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let session_token = q.session_token.as_deref().map(str::trim).filter(|token| !token.is_empty())
        .or_else(|| crate::routes_ext::signed_in_token(&headers)).map(str::to_string);
    let has_login = session_token.is_some();
    if !has_login && state.mcp_hub.has_private_history() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let caller_id = if let Some(st) = q
        .session_token
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let Some(info) = state.agent_store.resolve_auth_session(st).ok().flatten() else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        info.principal.id
    } else if headers.contains_key("x-ea-session-token") {
        let Ok(principal) = resolve_caller_principal(&state, &headers) else {
            return StatusCode::UNAUTHORIZED.into_response();
        };
        principal.id
    } else {
        q.principal_id
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| crate::routes_ext::extract_caller_id(&headers))
    };
    ws.on_upgrade(move |socket| user_ws_connection(socket, state, caller_id, session_token))
}

async fn user_ws_connection(socket: WebSocket, state: Arc<GatewayState>, caller_id: String, session_token: Option<String>) {
    let has_login = session_token.is_some();
    let mut push_rx = state.user_push_tx.subscribe();
    if session_token.as_deref().is_some_and(|token| !state.agent_store.is_auth_session_active(token, &caller_id)) {
        return;
    }
    let (mut tx, mut rx) = socket.split();
    let unread_count = state.notifications.count_unread(&caller_id);
    if let Ok(text) = serde_json::to_string(&UserPushEvent::Connected {
        principal_id: caller_id.clone(),
        unread_count,
    }) {
        let _ = tx.send(Message::Text(text.into())).await;
    }
    loop {
        tokio::select! {
            push = push_rx.recv() => {
                if !has_login && state.mcp_hub.has_private_history() { break; }
                match push {
                    Ok((target, event)) if target == caller_id || target == "*" => {
                        let revoked = session_token.as_deref().is_some_and(|token|
                            !state.agent_store.is_auth_session_active(token, &caller_id));
                        if revoked && !matches!(&event, UserPushEvent::PermissionsUpdated { reason, .. } if reason == "password_changed") {
                            let _ = tx.send(Message::Close(None)).await;
                            break;
                        }
                        if let UserPushEvent::AgentStateChanged { agent_id, families, .. } = &event
                            && families.iter().any(|family| matches!(family.as_str(), "connectors" | "work" | "queue" | "agentCatalog"))
                            && !state.can_receive_agent_work_change(&caller_id, agent_id)
                        {
                            continue;
                        }
                        if let Ok(text) = serde_json::to_string(&event)
                            && tx.send(Message::Text(text.into())).await.is_err()
                        {
                            break;
                        }
                        if revoked {
                            let _ = tx.send(Message::Close(None)).await;
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = rx.next() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Err(_)) => break,
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = tx.send(Message::Pong(payload)).await;
                    }
                    _ => {}
                }
            }
        }
    }
}
