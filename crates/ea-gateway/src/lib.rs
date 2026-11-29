pub mod routes_ext;
pub mod store;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Path as AxumPath, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use dashmap::DashMap;
use ea_core::{SessionHandle, SessionRuntimeConfig, read_rollout_events_after};
use ea_extensions::{HookManager, MemoryStore};
use ea_llm::{LlmClient, RouterLlmClient};
use ea_mcp::McpHub;
use ea_policy::AuditStore;
use ea_protocol::{
    AgentMode, AuditRecord, CheckpointRecord, DaemonConfig, Event, Op, ProviderConfig,
    RoutineRecord, SecurityPreset, SessionMeta, Submission, now_ms,
};
use ea_scheduler::{RoutineExecutor, RoutineScheduler};
use futures_util::{SinkExt, StreamExt};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use tower_http::cors::CorsLayer;
use uuid::Uuid;

use crate::store::SessionStore;

pub struct GatewayState {
    pub data_dir: PathBuf,
    pub auth_token: Option<String>,
    pub config: RwLock<DaemonConfig>,
    pub sessions: DashMap<String, SessionHandle>,
    pub session_store: Arc<SessionStore>,
    pub audit_store: Arc<AuditStore>,
    pub mcp_hub: Arc<McpHub>,
    pub memory_store: Arc<MemoryStore>,
    pub hooks: Arc<HookManager>,
    pub scheduler: Arc<RoutineScheduler>,
    pub llm: Arc<dyn LlmClient>,
}

impl GatewayState {
    pub fn initialize(data_dir: PathBuf, auth_token: Option<String>) -> anyhow::Result<Arc<Self>> {
        std::fs::create_dir_all(&data_dir)?;
        let config = load_or_init_config(&data_dir)?;
        let db_path = data_dir.join("enterprise_agent.db");
        let session_store = Arc::new(SessionStore::open(&db_path)?);
        let audit_store = Arc::new(AuditStore::open(&db_path)?);
        let mcp_hub = Arc::new(McpHub::open(&db_path)?);
        let memory_store = Arc::new(MemoryStore::open(&db_path)?);
        let hooks = Arc::new(HookManager::open(&db_path)?);
        let scheduler = Arc::new(RoutineScheduler::open(&db_path)?);
        let llm = RouterLlmClient::arc();

        let state = Arc::new(Self {
            data_dir,
            auth_token: auth_token.filter(|t| !t.trim().is_empty()),
            config: RwLock::new(config),
            sessions: DashMap::new(),
            session_store,
            audit_store,
            mcp_hub,
            memory_store,
            hooks,
            scheduler,
            llm,
        });

        Ok(state)
    }

    /// Starts the background Cron/Interval routine loop and connects enabled MCP servers.
    pub fn start_background_services(self: &Arc<Self>) {
        let exec: Arc<dyn RoutineExecutor> = self.clone();
        self.scheduler.clone().start_loop(exec);

        let hub = self.mcp_hub.clone();
        tokio::spawn(async move {
            hub.refresh_all_enabled().await;
        });
    }

    pub fn is_authorized(&self, headers: &HeaderMap, query_token: Option<&str>) -> bool {
        let Some(expected) = &self.auth_token else {
            return true;
        };
        if let Some(t) = query_token
            && t == expected
        {
            return true;
        }
        if let Some(auth) = headers.get(axum::http::header::AUTHORIZATION)
            && let Ok(s) = auth.to_str()
            && let Some(token) = s.strip_prefix("Bearer ")
        {
            return token.trim() == expected;
        }
        false
    }

    pub async fn create_session_internal(
        &self,
        title: Option<String>,
        cwd: PathBuf,
        mode: AgentMode,
        provider_override: Option<ProviderConfig>,
        security_override: Option<SecurityPreset>,
    ) -> anyhow::Result<SessionMeta> {
        let canonical_cwd = dunce::canonicalize(&cwd)?;
        if !canonical_cwd.is_dir() {
            anyhow::bail!("workspace cwd is not a directory: {}", canonical_cwd.display());
        }

        let cfg = self.config.read().clone();
        let session_id = format!("sess_{}", &Uuid::new_v4().to_string()[..12]);
        let now = now_ms();
        let default_title = canonical_cwd
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Workspace".to_string());

        let meta = SessionMeta {
            session_id: session_id.clone(),
            title: title.filter(|t| !t.trim().is_empty()).unwrap_or(default_title),
            cwd: canonical_cwd,
            mode,
            security: security_override.unwrap_or(cfg.security),
            provider: provider_override.unwrap_or(cfg.provider),
            created_at_ms: now,
            updated_at_ms: now,
            last_seq: 0,
        };

        self.session_store.upsert(&meta)?;

        let store_ref = self.session_store.clone();
        let handle = SessionHandle::spawn(
            meta.clone(),
            SessionRuntimeConfig {
                data_dir: self.data_dir.clone(),
                allowed_egress_hosts: cfg.allowed_egress_hosts,
                allow_private_egress_ips: cfg.allow_private_egress_ips,
                audit_store: Some(self.audit_store.clone()),
                mcp_hub: Some(self.mcp_hub.clone()),
                memory_store: Some(self.memory_store.clone()),
                hooks: Some(self.hooks.clone()),
                scheduler: Some(self.scheduler.clone()),
                notification_webhook_url: cfg.notification_webhook_url,
            },
            self.llm.clone(),
            Arc::new(move |updated| {
                let _ = store_ref.upsert(updated);
            }),
        )
        .await?;

        self.sessions.insert(session_id, handle);
        let mut redacted = meta;
        redacted.provider = redacted.provider.redacted();
        Ok(redacted)
    }

    /// Rehydrates a stored session lazily if the daemon restarted.
    pub async fn ensure_session_loaded(self: &Arc<Self>, session_id: &str) -> Option<SessionHandle> {
        if let Some(h) = self.sessions.get(session_id) {
            return Some(h.clone());
        }
        let list = self.session_store.list().ok()?;
        let mut meta = list.into_iter().find(|s| s.session_id == session_id)?;
        let cfg = self.config.read().clone();
        // Re-apply active unredacted provider credentials if same kind/model.
        if meta.provider.kind == cfg.provider.kind && cfg.provider.api_key.is_some() {
            meta.provider.api_key = cfg.provider.api_key.clone();
        }
        let store_ref = self.session_store.clone();
        let handle = SessionHandle::spawn(
            meta,
            SessionRuntimeConfig {
                data_dir: self.data_dir.clone(),
                allowed_egress_hosts: cfg.allowed_egress_hosts,
                allow_private_egress_ips: cfg.allow_private_egress_ips,
                audit_store: Some(self.audit_store.clone()),
                mcp_hub: Some(self.mcp_hub.clone()),
                memory_store: Some(self.memory_store.clone()),
                hooks: Some(self.hooks.clone()),
                scheduler: Some(self.scheduler.clone()),
                notification_webhook_url: cfg.notification_webhook_url,
            },
            self.llm.clone(),
            Arc::new(move |updated| {
                let _ = store_ref.upsert(updated);
            }),
        )
        .await
        .ok()?;
        self.sessions.insert(session_id.to_string(), handle.clone());
        Some(handle)
    }
}

#[async_trait]
impl RoutineExecutor for GatewayState {
    async fn execute_routine(
        &self,
        routine: RoutineRecord,
        prompt_override: Option<String>,
        trigger_source: &str,
    ) -> anyhow::Result<String> {
        let title = format!("[Routine] {} ({trigger_source})", routine.name);
        let meta = self
            .create_session_internal(
                Some(title),
                routine.cwd.clone(),
                routine.mode,
                None,
                None,
            )
            .await?;

        let prompt = prompt_override.unwrap_or(routine.prompt);
        if let Some(handle) = self.sessions.get(&meta.session_id) {
            handle.submit(Submission {
                id: format!("rtn_sub_{}", Uuid::new_v4()),
                session_id: meta.session_id.clone(),
                op: Op::UserTurn { prompt },
            })?;
        }
        Ok(meta.session_id)
    }
}

pub fn build_router(state: Arc<GatewayState>) -> Router {
    Router::new()
        .route("/api/health", get(health_handler))
        .route("/api/config", get(get_config_handler).put(put_config_handler))
        .route(
            "/api/sessions",
            get(list_sessions_handler).post(create_session_handler),
        )
        .route(
            "/api/sessions/{id}/checkpoints",
            get(list_checkpoints_handler),
        )
        .route("/api/audit", get(list_audit_handler))
        .route(
            "/api/routines",
            get(routes_ext::list_routines).post(routes_ext::create_routine),
        )
        .route(
            "/api/routines/{id}",
            patch(routes_ext::patch_routine).delete(routes_ext::delete_routine),
        )
        .route("/api/routines/{id}/run", post(routes_ext::run_routine_now))
        .route("/api/webhooks/{id}", post(routes_ext::inbound_webhook))
        .route(
            "/api/mcp/servers",
            get(routes_ext::list_mcp_servers).post(routes_ext::upsert_mcp_server),
        )
        .route("/api/mcp/servers/{id}", delete(routes_ext::delete_mcp_server))
        .route(
            "/api/mcp/servers/{id}/refresh",
            post(routes_ext::refresh_mcp_server),
        )
        .route(
            "/api/memories",
            get(routes_ext::list_memories).post(routes_ext::upsert_memory),
        )
        .route("/api/memories/{id}", delete(routes_ext::delete_memory))
        .route(
            "/api/skills",
            get(routes_ext::list_skills).post(routes_ext::save_skill),
        )
        .route(
            "/api/hooks",
            get(routes_ext::list_hooks).post(routes_ext::create_hook),
        )
        .route("/api/hooks/{id}", delete(routes_ext::delete_hook))
        .route("/ws", get(ws_handler))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

#[derive(Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
    active_sessions: usize,
    default_provider: ProviderConfig,
    auth_required: bool,
}

async fn health_handler(State(state): State<Arc<GatewayState>>) -> Json<HealthResponse> {
    let cfg = state.config.read().clone();
    Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        active_sessions: state.sessions.len(),
        default_provider: cfg.provider.redacted(),
        auth_required: state.auth_token.is_some(),
    })
}

async fn get_config_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<DaemonConfig>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let mut cfg = state.config.read().clone();
    cfg.provider = cfg.provider.redacted();
    Ok(Json(cfg))
}

async fn put_config_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(mut incoming): Json<DaemonConfig>,
) -> Result<Json<DaemonConfig>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }

    let existing_key = state.config.read().provider.api_key.clone();
    // Preserve existing secret if UI sends back redacted `sk-1...abcd` or empty placeholder.
    if let Some(k) = &incoming.provider.api_key {
        let trimmed = k.trim();
        if trimmed.is_empty() || trimmed.contains("...") || trimmed == "***" {
            incoming.provider.api_key = existing_key;
        }
    } else if incoming.provider.kind == state.config.read().provider.kind {
        incoming.provider.api_key = existing_key;
    }

    save_config(&state.data_dir, &incoming)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    *state.config.write() = incoming.clone();

    // Propagate updated default provider/security to live sessions if desired?
    // Sessions retain their own provider unless configured via Op::ConfigureSession.
    let mut redacted = incoming;
    redacted.provider = redacted.provider.redacted();
    Ok(Json(redacted))
}

#[derive(Deserialize)]
struct CreateSessionRequest {
    title: Option<String>,
    cwd: PathBuf,
    #[serde(default)]
    mode: AgentMode,
    provider: Option<ProviderConfig>,
    security: Option<SecurityPreset>,
}

async fn list_sessions_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<SessionMeta>>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let list = state
        .session_store
        .list()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(list))
}

async fn create_session_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<CreateSessionRequest>,
) -> Result<Json<SessionMeta>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let meta = state
        .create_session_internal(req.title, req.cwd, req.mode, req.provider, req.security)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(meta))
}

async fn list_checkpoints_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<CheckpointRecord>>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let Some(handle) = state.ensure_session_loaded(&id).await else {
        return Err(StatusCode::NOT_FOUND);
    };
    Ok(Json(handle.list_checkpoints()))
}

#[derive(Deserialize)]
struct AuditQuery {
    session_id: Option<String>,
    limit: Option<usize>,
}

async fn list_audit_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<AuditQuery>,
) -> Result<Json<Vec<AuditRecord>>, StatusCode> {
    if !state.is_authorized(&headers, None) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let rows = state
        .audit_store
        .list_recent(q.session_id.as_deref(), q.limit.unwrap_or(100))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
struct WsQuery {
    session_id: String,
    #[serde(default)]
    after_seq: u64,
    token: Option<String>,
}

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<WsQuery>,
) -> Response {
    if !state.is_authorized(&headers, q.token.as_deref()) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Some(handle) = state.ensure_session_loaded(&q.session_id).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let after_seq = q.after_seq;
    ws.on_upgrade(move |socket| handle_ws_connection(socket, state, handle, after_seq))
}

async fn handle_ws_connection(
    socket: WebSocket,
    state: Arc<GatewayState>,
    handle: SessionHandle,
    after_seq: u64,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();

    // Subscribe BEFORE reading rollout.jsonl so no event falls in the gap.
    let mut live_rx = handle.subscribe();
    let replay = read_rollout_events_after(handle.rollout_path(), after_seq);

    let mut last_sent_seq = after_seq;
    for ev in replay {
        if ev.seq > last_sent_seq {
            last_sent_seq = ev.seq;
            if let Ok(txt) = serde_json::to_string(&ev)
                && ws_tx.send(Message::Text(txt.into())).await.is_err()
            {
                return;
            }
        }
    }

    // Send current session snapshot as seq=0 synthetic sync if connecting fresh (after_seq == 0)
    if after_seq == 0 {
        let mut meta = handle.meta.lock().clone();
        meta.provider = meta.provider.redacted();
        let sync_ev = Event {
            seq: 0,
            timestamp_ms: now_ms(),
            session_id: meta.session_id.clone(),
            turn_id: None,
            msg: ea_protocol::EventMsg::SessionConfigured { session: meta },
        };
        if let Ok(txt) = serde_json::to_string(&sync_ev) {
            let _ = ws_tx.send(Message::Text(txt.into())).await;
        }
    }

    let send_task = tokio::spawn(async move {
        loop {
            match live_rx.recv().await {
                Ok(ev) => {
                    if ev.seq <= last_sent_seq {
                        continue;
                    }
                    last_sent_seq = ev.seq;
                    if let Ok(txt) = serde_json::to_string(&ev)
                        && ws_tx.send(Message::Text(txt.into())).await.is_err()
                    {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    while let Some(Ok(msg)) = ws_rx.next().await {
        match msg {
            Message::Text(text) => {
                if let Ok(mut sub) = serde_json::from_str::<Submission>(&text) {
                    // Hydrate redacted API key when client updates only non-key provider fields.
                    if let Op::ConfigureSession {
                        provider: Some(ref mut prov),
                        ..
                    } = sub.op
                    {
                        let cfg_key = state.config.read().provider.api_key.clone();
                        if prov
                            .api_key
                            .as_deref()
                            .is_some_and(|k| k.trim().is_empty() || k.contains("...") || k == "***")
                        {
                            prov.api_key = cfg_key;
                        }
                    }
                    let _ = handle.submit(sub);
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    send_task.abort();
}

fn load_or_init_config(data_dir: &Path) -> anyhow::Result<DaemonConfig> {
    let cfg_path = data_dir.join("config.toml");
    if cfg_path.is_file() {
        let raw = std::fs::read_to_string(&cfg_path)?;
        let mut parsed: DaemonConfig = toml::from_str(&raw)?;
        if parsed.provider.api_key.is_none()
            && parsed.provider.kind == ea_protocol::ProviderKind::DeepSeek
        {
            parsed.provider.api_key = std::env::var("DEEPSEEK_API_KEY")
                .ok()
                .filter(|v| !v.trim().is_empty());
        }
        return Ok(parsed);
    }
    let cfg = DaemonConfig::default();
    save_config(data_dir, &cfg)?;
    Ok(cfg)
}

fn save_config(data_dir: &Path, cfg: &DaemonConfig) -> anyhow::Result<()> {
    let cfg_path = data_dir.join("config.toml");
    let toml_str = toml::to_string_pretty(cfg)?;
    std::fs::write(&cfg_path, toml_str)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&cfg_path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ea_protocol::{DecisionKind, EventMsg, ProviderConfig, SecurityPreset};
    use tokio_tungstenite::tungstenite::Message as WsMsg;

    #[tokio::test]
    async fn websocket_e2e_mock_turn_approval_replay_and_undo() {
        let data = tempfile::tempdir().unwrap();
        let ws_dir = tempfile::tempdir().unwrap();
        std::fs::write(ws_dir.path().join("README.md"), "# Test Repo\n").unwrap();

        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        let meta = state
            .create_session_internal(
                Some("E2E".into()),
                ws_dir.path().to_path_buf(),
                AgentMode::Execute,
                Some(ProviderConfig::mock_default()),
                Some(SecurityPreset::AutoSafe),
            )
            .await
            .unwrap();

        let app = build_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let ws_url = format!("ws://{addr}/ws?session_id={}&after_seq=0", meta.session_id);
        let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();

        // Trigger a mock multi-step turn
        let sub = Submission {
            id: "s1".into(),
            session_id: meta.session_id.clone(),
            op: Op::UserTurn {
                prompt: "Create demo file and run shell check".into(),
            },
        };
        socket
            .send(WsMsg::Text(serde_json::to_string(&sub).unwrap().into()))
            .await
            .unwrap();

        let mut max_seq_seen = 0u64;
        let mut saw_diff = false;
        let mut saw_approval = false;
        let mut saw_complete = false;
        let mut baseline_cp: Option<String> = None;

        while let Some(Ok(frame)) = socket.next().await {
            let WsMsg::Text(txt) = frame else { continue };
            let ev: Event = serde_json::from_str(&txt).unwrap();
            if ev.seq > 0 {
                assert!(ev.seq > max_seq_seen, "duplicate or out-of-order seq");
                max_seq_seen = ev.seq;
            }
            match &ev.msg {
                EventMsg::CheckpointCreated {
                    checkpoint_id,
                    label,
                    ..
                } => {
                    if label.contains("Initial") {
                        baseline_cp = Some(checkpoint_id.clone());
                    }
                }
                EventMsg::FileDiffApplied { path, .. } => {
                    assert_eq!(path, "ea_demo.txt");
                    saw_diff = true;
                }
                EventMsg::ApprovalRequired { approval_id, .. } => {
                    saw_approval = true;
                    let dec = Submission {
                        id: "apr_resp".into(),
                        session_id: meta.session_id.clone(),
                        op: Op::ApprovalDecision {
                            approval_id: approval_id.clone(),
                            decision: DecisionKind::ApproveOnce,
                        },
                    };
                    socket
                        .send(WsMsg::Text(serde_json::to_string(&dec).unwrap().into()))
                        .await
                        .unwrap();
                }
                EventMsg::TurnCompleted { .. } => {
                    saw_complete = true;
                    break;
                }
                _ => {}
            }
        }

        assert!(saw_diff);
        assert!(saw_approval);
        assert!(saw_complete);
        assert!(ws_dir.path().join("ea_demo.txt").exists());

        // Disconnect and reconnect with after_seq=1 to verify incremental replay without duplicates.
        drop(socket);
        let replay_url = format!("ws://{addr}/ws?session_id={}&after_seq=1", meta.session_id);
        let (mut socket2, _) = tokio_tungstenite::connect_async(&replay_url).await.unwrap();

        let mut replayed_seqs = Vec::new();
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_millis(300), socket2.next()).await
        {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                assert!(ev.seq > 1);
                replayed_seqs.push(ev.seq);
            }
        }
        assert_eq!(
            *replayed_seqs.last().unwrap(),
            max_seq_seen,
            "replay must reach the exact last emitted seq"
        );

        // Undo back to initial baseline checkpoint -> ea_demo.txt disappears!
        let undo_sub = Submission {
            id: "undo_1".into(),
            session_id: meta.session_id.clone(),
            op: Op::UndoToCheckpoint {
                checkpoint_id: baseline_cp.unwrap(),
            },
        };
        socket2
            .send(WsMsg::Text(serde_json::to_string(&undo_sub).unwrap().into()))
            .await
            .unwrap();

        while let Some(Ok(frame)) = socket2.next().await {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                if matches!(ev.msg, EventMsg::CheckpointRestored { .. }) {
                    break;
                }
            }
        }
        assert!(!ws_dir.path().join("ea_demo.txt").exists());
    }

    #[tokio::test]
    async fn webhook_routine_and_extensions_api_e2e() {
        let data = tempfile::tempdir().unwrap();
        let ws_dir = tempfile::tempdir().unwrap();
        std::fs::write(ws_dir.path().join("README.md"), "# Hooked Repo\n").unwrap();

        let state = GatewayState::initialize(data.path().to_path_buf(), Some("admin-tok".into())).unwrap();
        // Configure Mock provider so background webhook routine completes deterministically
        {
            let mut cfg = state.config.write();
            cfg.provider = ProviderConfig::mock_default();
        }
        state.start_background_services();

        let app = build_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::new();

        // 1. Save Active Memory via REST
        let mem_resp = client
            .post(format!("http://{addr}/api/memories"))
            .bearer_auth("admin-tok")
            .json(&serde_json::json!({
                "scope": "workspace",
                "workspace_cwd": ws_dir.path(),
                "key": "ci_rule",
                "content": "Always run cargo test",
                "tags": ["ci"]
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(mem_resp.status(), StatusCode::OK);

        // 2. Create Webhook Routine via REST
        let rtn_resp = client
            .post(format!("http://{addr}/api/routines"))
            .bearer_auth("admin-tok")
            .json(&serde_json::json!({
                "name": "PR Review Bot",
                "cwd": ws_dir.path(),
                "prompt": "Plan Mode review of incoming PR",
                "mode": "plan",
                "trigger": { "kind": "webhook" }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(rtn_resp.status(), StatusCode::OK);
        let routine: RoutineRecord = rtn_resp.json().await.unwrap();

        // 3. Wrong webhook secret -> 401
        let unauth_hook = client
            .post(format!("http://{addr}/api/webhooks/{}", routine.id))
            .header("X-Webhook-Secret", "wrong-secret")
            .body("{\"pr\": 42}")
            .send()
            .await
            .unwrap();
        assert_eq!(unauth_hook.status(), StatusCode::UNAUTHORIZED);

        // 4. Valid webhook secret -> spawns background [Routine] session!
        let ok_hook = client
            .post(format!("http://{addr}/api/webhooks/{}", routine.id))
            .header("X-Webhook-Secret", &routine.webhook_secret)
            .body("{\"pr\": 42}")
            .send()
            .await
            .unwrap();
        assert_eq!(ok_hook.status(), StatusCode::OK);
        let trig_json: serde_json::Value = ok_hook.json().await.unwrap();
        let spawned_sid = trig_json["session_id"].as_str().unwrap().to_string();

        // Verify spawned session completes via WebSocket replay
        let ws_url = format!(
            "ws://{addr}/ws?session_id={spawned_sid}&after_seq=0&token=admin-tok"
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        let mut completed = false;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(5), socket.next()).await
        {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                if matches!(ev.msg, EventMsg::TurnCompleted { .. }) {
                    completed = true;
                    break;
                }
            }
        }
        assert!(completed, "webhook-triggered routine session must complete");
    }
}
