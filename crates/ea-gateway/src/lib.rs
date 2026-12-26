mod desktop_routes;
pub mod desktop_artifacts;
mod desktop_tools;
mod desktop_native;
mod desktop_origin;
pub mod desktop_scheduler;
pub mod desktop_policy;
pub mod agents;
pub mod attachments;
mod office_routes;
pub mod tasks;
pub mod task_routes;
mod team_bot_queue;
mod continuous_chat;
mod execution_store;
mod execution_service;
mod recovery;
mod run_approvals;
mod run_deliveries;
mod run_verifiers;
pub mod review_routes;
pub mod group_routes;
pub mod channels;
pub mod channel_routes;
pub mod bot_router_impl;
pub mod group_room;
pub mod routes_ext;
pub mod session_search;
pub mod connector_routes;
mod memory_routes;
pub mod notifications;
pub mod proactive;
mod notification_routes;
pub use memory_routes::{MAX_MEMORY_IMPORT_UTF16_UNITS, resolve_memory_import_target};
mod soul;
mod soul_memory_docs;
pub mod admin_routes;
mod department_routes;
mod departments;
mod dispatch;
pub mod workflow_host;
pub mod rd_pipeline;
mod workspace_resolver;
mod project_workspace;
pub mod workspace_provisioner;
mod knowledge;
mod artifacts;
pub mod bot_conversations;
pub(crate) mod collaboration;
mod evidence;
mod bot_delivery_projection;
use workspace_resolver::WorkspaceResolver;
mod authz;
mod identities;
pub mod templates;
pub mod store;
pub mod tool_profiles;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{Path as AxumPath, Query, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use dashmap::DashMap;
use ea_core::{RepoTaskLedger, SessionHandle, SessionRuntimeConfig, read_rollout_events_after};
use ea_extensions::{HookManager, MemoryStore};
use ea_llm::{LlmClient, RouterLlmClient};
use ea_mcp::McpHub;
use ea_policy::AuditStore;
use ea_protocol::{
    AgentKind, AgentMode, AgentProfile, AuditRecord, CheckpointRecord, DaemonConfig, DecisionKind,
    DeliveryMode, Event, EventMsg, MessageAuthor, NotificationPriority, NotificationRecord, Op,
    ProviderConfig, RoutineRecord, SecurityPreset, SessionMeta, Submission, TurnEndStatus,
    UserPushEvent, now_ms,
};
use ea_scheduler::{RoutineExecutor, RoutineScheduler};
use futures_util::{SinkExt, StreamExt};
use parking_lot::RwLock;
use serde::Deserialize;
use tower_http::cors::CorsLayer;
use uuid::Uuid;

use crate::agents::{AgentStore, seed_default_agents_and_skills};
use crate::bot_router_impl::GatewayBotRouter;
use crate::store::SessionStore;

pub struct GatewayState {
    pub data_dir: PathBuf,
    /// Startup metadata for the running image. The path can point to a rebuilt binary later.
    binary_mtime_ms: Option<i64>,
    shell_sandbox: &'static str,
    pub auth_token: Option<String>,
    pub config: RwLock<DaemonConfig>,
    pub sessions: DashMap<String, SessionHandle>,
    pub session_store: Arc<SessionStore>,
    pub session_search: Arc<session_search::GatewaySessionSearch>,
    departments: departments::Departments,
    identities: identities::Identities,
    pub agent_store: Arc<AgentStore>,
    pub audit_store: Arc<AuditStore>,
    pub mcp_hub: Arc<McpHub>,
    connector_requests: connector_routes::ConnectorRequests,
    pub memory_store: Arc<MemoryStore>,
    pub hooks: Arc<HookManager>,
    pub scheduler: Arc<RoutineScheduler>,
    pub reviews: Arc<ea_extensions::TeamReviewStore>,
    pub channels: Arc<channels::ChannelStore>,
    pub tasks: Arc<tasks::AgentTaskStore>,
    pub workflows: Arc<workflow_host::WorkflowStore>,
    pub tool_profiles: Arc<tool_profiles::ToolProfileStore>,
    executions: execution_store::ExecutionStore,
    pub team_bot_queues: Arc<team_bot_queue::TeamBotWorkCoordinator>,
    pub(crate) session_hubs: DashMap<String, Arc<continuous_chat::ContinuousSessionHub>>,
    pub llm: Arc<dyn LlmClient>,
    pub heavy_test_runner_semaphore: Arc<tokio::sync::Semaphore>,
    pub inference_scheduler: Arc<ea_llm::scheduler::ScheduledLlmClient>,
    pub bot_router: Arc<GatewayBotRouter>,
    /// Tracks active and unmerged sessions per Git repo + per-repo `RawDirWriteLock` mutexes.
    pub repo_ledger: Arc<RepoTaskLedger>,
    /// Tracks `approval_id -> worker_session_id` for delegated group chat turns.
    pub group_pending_approvals: DashMap<String, String>,
    pub group_approval_requesters: DashMap<String, String>,
    /// Tracks `request_id -> (room_session_id, worker_session_id, requested_by_principal_id, agent_id)` for group `ask_user_question`.
    pub group_pending_questions: DashMap<String, (String, String, String, String)>,
    pub room_shared_messages: DashMap<String, Vec<group_room::RoomSharedMessage>>,
    pub room_member_cursors: DashMap<(String, String), u64>,
    pub room_message_counter: std::sync::atomic::AtomicU64,
    pub group_create_nonces: DashMap<(String, String), String>,
    pub group_message_nonces: DashMap<(String, String, String), ()>,
    pub(crate) team_bot_profile_write: parking_lot::Mutex<()>,
    /// `(agent_or_global, routine_id) -> (last_manual_trigger_ms, active_session_id)`
    pub routine_manual_runs: DashMap<(String, String), (i64, Option<String>)>,
    /// Process-wide lightweight AgentStateChanged fan-out (no memory text allowed).
    pub global_events_tx: tokio::sync::broadcast::Sender<Event>,
    pub global_event_seq: std::sync::atomic::AtomicU64,
    /// Per-agent Dream mutexes prevent concurrent summary rewrites.
    group_batches: DashMap<String, group_room::SummaryBatch>,
    pub dream_locks: DashMap<String, Arc<tokio::sync::Mutex<()>>>,
    /// Per-workspace filesystem provisioning mutexes serialize repo/worktree setup.
    pub workspace_locks: DashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>,
    pub self_weak: std::sync::Weak<GatewayState>,
    pub notifications: Arc<notifications::NotificationStore>,
    pub proactive: Arc<proactive::ProactiveDeliveryService>,
    pub user_push_tx: tokio::sync::broadcast::Sender<(String, UserPushEvent)>,
    accepting_work: std::sync::atomic::AtomicBool,
}

impl GatewayState {
    fn purge_legacy_routine_sessions(session_store: &SessionStore, data_dir: &Path, executions:&execution_store::ExecutionStore) {
        let Ok(sessions) = session_store.list() else {
            return;
        };
        for meta in sessions {
            if meta.session_id.starts_with("rtw_") || meta.title.starts_with("[Routine]") {
                if executions.retain_session(&meta.session_id) {continue;}
                let _ = session_store.delete(&meta.session_id);
                let _ = std::fs::remove_dir_all(data_dir.join("sessions").join(&meta.session_id));
            }
        }
    }

    pub(crate) fn validate_team_bot_workspace(&self, path: &Path) -> anyhow::Result<PathBuf> {
        let workspace = dunce::canonicalize(path)?;
        anyhow::ensure!(workspace.is_dir(), "Workspace is not a directory");
        let data = dunce::canonicalize(&self.data_dir)?;
        anyhow::ensure!(
            !workspace.starts_with(&data) && !data.starts_with(&workspace),
            "Workspace overlaps daemon-private storage"
        );
        Ok(workspace)
    }

    pub fn resolve_team_bot_shared_workspace(
        &self,
        agent: &AgentProfile,
    ) -> anyhow::Result<(PathBuf, bool)> {
        if let Some(path) = agent.default_workspace_cwd.as_deref().filter(|path| !path.is_empty()) {
            return Ok((self.validate_team_bot_workspace(Path::new(path))?, false));
        }
        let mut managed = dunce::canonicalize(&self.data_dir)?;
        for component in ["workspaces", "team_bots", &sanitize_workspace_component(&agent.id)] {
            managed.push(component);
            if let Err(error) = std::fs::create_dir(&managed)
                && error.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(error.into());
            }
            anyhow::ensure!(
                managed.is_dir() && dunce::canonicalize(&managed)? == managed,
                "Managed Team Bot workspace must be a directory without symlink components"
            );
        }
        Ok((managed, true))
    }

    pub fn initialize(data_dir: PathBuf, auth_token: Option<String>) -> anyhow::Result<Arc<Self>> {
        Self::initialize_with_llm(data_dir, auth_token, RouterLlmClient::arc())
    }

    pub fn initialize_with_llm(
        data_dir: PathBuf,
        auth_token: Option<String>,
        llm: Arc<dyn LlmClient>,
    ) -> anyhow::Result<Arc<Self>> {
        let binary_mtime_ms = std::env::current_exe()
            .ok()
            .and_then(|exe| std::fs::metadata(exe).ok())
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|duration| i64::try_from(duration.as_millis()).ok());
        std::fs::create_dir_all(&data_dir)?;
        let config = load_or_init_config(&data_dir)?;
        let shell_sandbox = ea_sandbox::shell_sandbox_status();
        validate_policy(&config)?;
        validate_enterprise_runtime(&config, auth_token.as_deref(), shell_sandbox)?;
        let heavy_test_runner_semaphore=Arc::new(tokio::sync::Semaphore::new(config.inference.max_heavy_test_runners.clamp(1,4) as usize));
        let inference_scheduler = Arc::new(ea_llm::scheduler::ScheduledLlmClient::new(llm,config.inference.clone()));
        let db_path = data_dir.join("enterprise_agent.db");
        let session_store = Arc::new(SessionStore::open(&db_path)?);
        let session_search = Arc::new(session_search::GatewaySessionSearch::open(&data_dir)?);
        let agent_store = Arc::new(AgentStore::open_with_policy(&db_path,config.enterprise.personal_agent_enabled)?);
        let departments = departments::Departments::open(&db_path)?;
        seed_default_agents_and_skills(&agent_store, &data_dir)?;
        ea_core::office::templates::seed(&data_dir)?;
        backfill_legacy_session_owners(&session_store, &agent_store);
        let audit_store = Arc::new(AuditStore::open(&db_path)?);
        let mcp_hub = Arc::new(McpHub::open(&db_path)?);
        let identities = identities::Identities::open(&db_path)?;
        let _ = mcp_hub.load_discovered_configs(None);
        let memory_store = Arc::new(MemoryStore::open(&db_path)?);
        let hooks = Arc::new(HookManager::open(&db_path)?);
        let scheduler = Arc::new(RoutineScheduler::open(&db_path)?);
        departments.apply_personal_policy(&config.enterprise)?;
        let reviews = Arc::new(ea_extensions::TeamReviewStore::open(&db_path)?);
        let notifications = Arc::new(notifications::NotificationStore::open(&db_path)?);
        let proactive = Arc::new(proactive::ProactiveDeliveryService::open(&db_path)?);
        let channels = Arc::new(channels::ChannelStore::open(&db_path)?);
        let tasks = Arc::new(tasks::AgentTaskStore::open(&db_path)?);
        let workflows = Arc::new(workflow_host::WorkflowStore::open(&db_path)?);
        let tool_profiles = Arc::new(tool_profiles::ToolProfileStore::open(&db_path)?);

        let executions=execution_store::ExecutionStore::open(&db_path)?;
        collaboration::migrate(&mut executions.db.lock())?;
        Self::purge_legacy_routine_sessions(&session_store, &data_dir,&executions);
        let state = Arc::new_cyclic(|weak| Self {
            data_dir,
            binary_mtime_ms,
            shell_sandbox: ea_sandbox::shell_sandbox_status(),
            auth_token: auth_token.filter(|t| !t.trim().is_empty()),
            config: RwLock::new(config),
            sessions: DashMap::new(),
            session_store,
            session_search,
            agent_store,
            departments,
            identities,
            audit_store,
            mcp_hub,
            connector_requests: Default::default(),
            memory_store,
            hooks,
            scheduler,
            reviews,
            notifications,
            proactive: proactive.clone(),
            user_push_tx: tokio::sync::broadcast::channel(512).0,
            channels,
            tasks,
            workflows,
            tool_profiles,
            executions,
            team_bot_queues: Arc::default(),
            session_hubs: DashMap::new(),
            llm: inference_scheduler.clone(),
            inference_scheduler,
            heavy_test_runner_semaphore,
            bot_router: Arc::new(GatewayBotRouter::new(weak.clone())),
            repo_ledger: Arc::new(RepoTaskLedger::new()),
            group_pending_approvals: DashMap::new(),
            group_approval_requesters: DashMap::new(),
            group_pending_questions: DashMap::new(),
            room_shared_messages: DashMap::new(),
            room_member_cursors: DashMap::new(),
            room_message_counter: std::sync::atomic::AtomicU64::new(0),
            group_create_nonces: DashMap::new(),
            group_message_nonces: DashMap::new(),
            team_bot_profile_write: parking_lot::Mutex::new(()),
            routine_manual_runs: DashMap::new(),
            global_events_tx: tokio::sync::broadcast::channel(256).0,
            global_event_seq: std::sync::atomic::AtomicU64::new(1),
            dream_locks: DashMap::new(),
            workspace_locks: DashMap::new(),
            group_batches: DashMap::new(),
            self_weak: weak.clone(),
            accepting_work: std::sync::atomic::AtomicBool::new(true),
        });
        state.proactive.attach(Arc::downgrade(&state));
        for agent in state.departments.pending()?{
            department_routes::finish_retirement(&state,&agent)?;
        }
        Ok(state)
    }

    /// Starts the background Cron/Interval routine loop, connects enabled MCP servers,
    /// and watches `data_dir` via `xai-fsnotify` for `SOUL.md` / `MEMORY.md` / `SKILL.md` hot reloads.
    pub fn start_background_services(self: &Arc<Self>) {
        let outbox_recovery = self.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(2));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                let _ = outbox_recovery.drain_delivery_outbox_once().await;
            }
        });
        desktop_native::start_health_loop(self);
        let bot_inbox = self.clone();
        tokio::spawn(async move {
            while let Err(error) = bot_inbox.recover_runs().await {
                tracing::error!(%error, "Run recovery unavailable");
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                if let Err(error) = desktop_scheduler::sweep(&bot_inbox.executions.db.lock(), ea_protocol::now_ms()) {
                    tracing::warn!(%error, "desktop lease sweep failed");
                }
                let _ = crate::bot_conversations::drain_bot_deliveries_once(&bot_inbox).await;
            }
        });
        let exec: Arc<dyn RoutineExecutor> = self.clone();
        self.scheduler.clone().start_loop(exec);

        let hub = self.mcp_hub.clone();
        tokio::spawn(async move {
            hub.refresh_all_enabled().await;
        });

        let weak = Arc::downgrade(self);
        let data_dir = self.data_dir.clone();
        if let Ok(watcher) = ea_workspace::watch::WorkspaceWatcher::start(data_dir, 150) {
            let mut rx = watcher.subscribe();
            tokio::spawn(async move {
                let _keep_alive = watcher;
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            if let ea_workspace::watch::FsEvent::FilesChanged { paths, .. } = ev {
                                let hot_doc = paths.iter().any(|p| {
                                    matches!(
                                        p.file_name().and_then(|n| n.to_str()),
                                        Some("SOUL.md" | "MEMORY.md" | "SKILL.md")
                                    )
                                });
                                if hot_doc {
                                    let Some(state) = weak.upgrade() else {
                                        break;
                                    };
                                    state.notify_agent_state_changed("*", &["brain_docs", "skills"]);
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }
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
        self.create_session_for_agent(
            title,
            Some(cwd),
            Some(mode),
            provider_override,
            security_override,
            None,
            None,
            None,
        )
        .await
    }

    /// Creates a workspace session, optionally bound to a Personal Bot or Team Bot archetype
    /// with isolated Git worktree cloning and host-side bot secret egress header injection.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_session_for_agent(
        &self,
        title: Option<String>,
        cwd: Option<PathBuf>,
        mode_override: Option<AgentMode>,
        provider_override: Option<ProviderConfig>,
        security_override: Option<SecurityPreset>,
        agent_id: Option<String>,
        caller_id: Option<String>,
        use_worktree_override: Option<bool>,
    ) -> anyhow::Result<SessionMeta> {
        self.create_session_for_agent_with_prefix(
            title,
            cwd,
            mode_override,
            provider_override,
            security_override,
            agent_id,
            caller_id,
            use_worktree_override,
            None,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_session_for_agent_with_prefix(
        &self,
        title: Option<String>,
        cwd: Option<PathBuf>,
        mode_override: Option<AgentMode>,
        provider_override: Option<ProviderConfig>,
        security_override: Option<SecurityPreset>,
        agent_id: Option<String>,
        caller_id: Option<String>,
        use_worktree_override: Option<bool>,
        session_id_prefix: Option<&str>,
        project_id: Option<String>,
    ) -> anyhow::Result<SessionMeta> {
        self.create_scoped_session(
            title,
            cwd,
            mode_override,
            provider_override,
            security_override,
            agent_id,
            caller_id,
            use_worktree_override,
            session_id_prefix,
            project_id,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn create_scoped_session(
        &self,
        title: Option<String>,
        cwd: Option<PathBuf>,
        mode_override: Option<AgentMode>,
        provider_override: Option<ProviderConfig>,
        security_override: Option<SecurityPreset>,
        agent_id: Option<String>,
        caller_id: Option<String>,
        use_worktree_override: Option<bool>,
        session_id_prefix: Option<&str>,
        project_id: Option<String>,
        rd_gate: Option<(&rd_pipeline::snapshot::Snapshot, &str)>,
    ) -> anyhow::Result<SessionMeta> {
        let agent_profile: Option<AgentProfile> = match &agent_id {
            Some(aid) => Some(
                self.agent_store
                    .get(aid)?
                    .ok_or_else(|| anyhow::anyhow!("agent profile not found: {aid}"))?,
            ),
            None => None,
        };

        let is_bot_collab_worker = session_id_prefix == Some("bcw_");
        let department_id = agent_id.as_deref().map(|id| self.departments.department_of(id)).transpose()?.flatten();
        if let Some(dept) = &department_id {
            let actor = caller_id.as_deref().ok_or_else(|| anyhow::anyhow!("Employee required"))?;
            let target_id = agent_id.as_deref().unwrap_or_default();
            let allowed_actor = self.departments.active_member(dept, target_id, actor)
                || (is_bot_collab_worker
                    && self.departments.active_service_actor(dept, target_id, actor));
            anyhow::ensure!(allowed_actor, "Department membership required");
            anyhow::ensure!(cwd.is_none() && provider_override.is_none() && security_override.is_none()
                && mode_override.is_none_or(|m| m == AgentMode::Plan) && use_worktree_override.is_none(),
                "Department session settings are managed by the server");
        }
        anyhow::ensure!(project_id.is_none() || department_id.is_some(),"Department required");
        let caller_str = caller_id.unwrap_or_else(|| "usr_alice".to_string());
        let caller = self.agent_store.resolve_principal(&caller_str);
        let viewer_role = if is_bot_collab_worker && department_id.is_some() {
            Some(ea_protocol::BotAccessRole::Collaborator)
        } else {
            agent_profile
                .as_ref()
                .and_then(|agent| agent.effective_role_for(&caller))
        };
        let caller_can_manage_agent = !is_bot_collab_worker
            && matches!(
                viewer_role,
                Some(ea_protocol::BotAccessRole::Owner | ea_protocol::BotAccessRole::Manager)
            );
        if agent_profile.is_some() && viewer_role.is_none() {
            anyhow::bail!(
                "principal `{}` is not permitted to invoke private agent `{}`",
                caller.id,
                agent_profile.as_ref().map(|a| a.name.as_str()).unwrap_or("")
            );
        }

        let cfg = self.config.read().clone();
        let session_id = format!(
            "{}{}",
            session_id_prefix.unwrap_or("sess_"),
            &Uuid::new_v4().to_string()[..12]
        );
        let now = now_ms();

        let team_bot = agent_profile.as_ref().filter(|agent| agent.kind == AgentKind::TeamBot);
        let explicit_cwd = cwd
            .as_deref()
            .filter(|path| !path.to_string_lossy().trim().is_empty());
        let (base_cwd, managed_sandbox) = if let (Some(dept),Some(agent)) = (&department_id,team_bot) {
            WorkspaceResolver(self).department(dept,&agent.id,&caller.id,&session_id,true)?
        } else if let Some(agent) = team_bot
            && (explicit_cwd.is_none() || explicit_cwd == agent.default_workspace_cwd.as_deref().map(Path::new))
        {
            self.resolve_team_bot_shared_workspace(agent)?
        } else if let Some(raw) = explicit_cwd {
            let canonical_cwd = dunce::canonicalize(raw)?;
            anyhow::ensure!(canonical_cwd.is_dir(), "Workspace is not a directory");
            let data = dunce::canonicalize(&self.data_dir)?;
            let workspaces = data.join("workspaces");
            let caller_root = workspaces.join(sanitize_workspace_component(&caller.id));
            let team_root = team_bot.map(|agent| {
                workspaces.join("team_bots").join(sanitize_workspace_component(&agent.id))
            });
            let rooms_root = workspaces.join("rooms");
            let room_workspace = canonical_cwd.strip_prefix(&rooms_root).ok()
                .and_then(|path| path.components().next())
                .is_some_and(|component| {
                    let room_id = component.as_os_str().to_string_lossy();
                    self.agent_store.get(&room_id).ok().flatten().is_some_and(|room| {
                        room.kind == AgentKind::Group
                            && room.is_visible_to_principal(&caller)
                            && agent_profile.as_ref().is_some_and(|agent| {
                                agent.id == room.id || room.member_agent_ids.contains(&agent.id)
                            })
                    })
                });
            let team_workspace = team_root.as_ref().is_some_and(|root| canonical_cwd.starts_with(root));
            if canonical_cwd.starts_with(&workspaces) || team_bot.is_some() || self.mcp_hub.has_private_history() {
                anyhow::ensure!(
                    !(data.starts_with(&canonical_cwd) || canonical_cwd.starts_with(&data))
                        || (caller_root != rooms_root && caller_root != workspaces.join("team_bots")
                            && canonical_cwd.starts_with(caller_root))
                        || team_workspace || room_workspace,
                    "Workspace overlaps daemon-private storage"
                );
            }
            (canonical_cwd, team_workspace)
        } else {
            let managed = if let Some(agent) = agent_profile.as_ref().filter(|a| a.kind == AgentKind::Group) {
                self.data_dir.join("workspaces").join("rooms").join(sanitize_workspace_component(&agent.id))
            } else {
                self.data_dir.join("workspaces").join(sanitize_workspace_component(&caller.id)).join(&session_id)
            };
            std::fs::create_dir_all(&managed)?;
            (dunce::canonicalize(&managed)?, true)
        };

        // Legacy worktree settings do not split a managed workspace. An explicit request can
        // still opt in once the Team Bot's managed directory actually contains a Git checkout.
        anyhow::ensure!(!self.overlaps_project(&base_cwd),"Project copy required");
        let isolate_wt = if department_id.is_some() { false } else if managed_sandbox {
            team_bot.is_some() && use_worktree_override == Some(true) && base_cwd.join(".git").exists()
        } else {
            use_worktree_override.unwrap_or_else(|| agent_profile.as_ref().is_some_and(|a| a.isolate_worktree))
        };
        let (effective_cwd, source_repo_cwd) = if isolate_wt {
            let wt = ea_workspace::checkpoint::create_persistent_session_worktree(
                &base_cwd,
                &self.data_dir,
                &session_id,
            )?;
            (wt, Some(base_cwd.clone()))
        } else {
            (base_cwd.clone(), None)
        };

        let mut effective_project_id = project_id;
        if effective_project_id.is_none()
            && !caller.id.starts_with("service:")
            && department_id.is_some()
            && let Some(agent) = agent_profile.as_ref()
            && let Ok(ws_cfg) = self.resolve_bot_workspace_config(&agent.id)
            && ws_cfg.workspace_kind == ea_protocol::WorkspaceKind::AuthorizedProjectCopy
        {
            effective_project_id = ws_cfg.default_project_id;
        }
        if let Some(project) = &effective_project_id {
            let dept = department_id
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Department required"))?;
            let agent = agent_id
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Team Bot required"))?;
            self.prepare_project(
                project,
                dept,
                agent,
                &caller.id,
                &session_id,
                &effective_cwd,
            )
            .map_err(|err| {
                if err.to_string().contains("pinned_baseline_ref") {
                    err
                } else {
                    anyhow::anyhow!("Project unavailable")
                }
            })?;
        }
        let project_id = effective_project_id;
        let effective_mode = if viewer_role == Some(ea_protocol::BotAccessRole::Viewer) {
            AgentMode::Plan
        } else {
            mode_override
                .or_else(|| agent_profile.as_ref().map(|a| a.default_mode))
                .unwrap_or(AgentMode::Execute)
        };
        let effective_security = security_override
            .or_else(|| agent_profile.as_ref().map(|a| a.default_security))
            .unwrap_or(cfg.security);

        let default_title = match &agent_profile {
            Some(a) => format!("@{} · {}", a.handle, caller.display_name),
            None if managed_sandbox => format!("Managed Sandbox · {}", caller.display_name),
            None => base_cwd
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "Workspace".to_string()),
        };

        let legacy_connectors = department_id.is_none();
        let extra_egress_headers: HashMap<String, Vec<(String, String)>> = agent_profile
            .as_ref()
            .filter(|_| legacy_connectors)
            .map(|a| self.agent_store.build_egress_header_map(&a.id))
            .unwrap_or_default();

        let mut meta = SessionMeta {
            session_id: session_id.clone(),
            title: title.filter(|t| !t.trim().is_empty()).unwrap_or(default_title),
            cwd: effective_cwd,
            mode: effective_mode,
            security: effective_security,
            provider: match provider_override {
                Some(mut provider) => {
                    inherit_endpoint_key(&mut provider, &cfg.provider);
                    provider
                }
                None => cfg.provider,
            },
            created_at_ms: now,
            updated_at_ms: now,
            last_seq: 0,
            agent_id: agent_profile.as_ref().map(|a| a.id.clone()),
            agent_kind: agent_profile.as_ref().map(|a| a.kind),
            caller_id: Some(caller.id.clone()),
            caller_display_name: Some(caller.display_name.clone()),
            source_repo_cwd,
            parent_session_id: None,
            task_id: None,
            department_id: department_id.clone(),
            project_id,
            thread_purpose: None,
            tool_template_version: None,
            tool_schema_hash: None,
            tool_policy_revision: None,
            pinned_tool_ids: None,
            workspace_kind: None,
            baseline_sha: None,
            task_branch: None,
            git_initialized: None,
        };

        anyhow::ensure!(self.project_access(&meta,&caller.id,false),"Project access denied");
        if meta.department_id.is_some() || meta.agent_kind == Some(AgentKind::TeamBot) {
            if rd_gate.is_some() {
                let dept = meta
                    .department_id
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("missing gate department"))?;
                let agent = meta
                    .agent_id
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("missing gate agent"))?;
                anyhow::ensure!(
                    self.departments.workspace_policy(dept, agent)? == "isolated"
                        && meta.project_id.is_none()
                        && self.resolve_bot_workspace_config(agent)?.workspace_kind
                            == ea_protocol::WorkspaceKind::ManagedGitRepo,
                    "gate requires an isolated managed workspace"
                );
            }
            self.provision_session_workspace(&mut meta).await?;
            if let Some((snapshot, job)) = rd_gate {
                snapshot.mount(self, &mut meta, job).await?;
            }
        }
        self.session_store.upsert(&meta)?;

        let skill_job_code = department_id
            .as_ref()
            .and_then(|_| agent_profile.as_ref().and_then(|a| self.departments.job_code_of(&a.id).ok().flatten()));
        let skill_allowlist = department_id
            .as_ref()
            .and_then(|_| agent_profile.as_ref().map(|a| a.skill_names.clone()));

        let input_feed = self.build_input_feed(&meta);
        let mut resolved_tools = tool_profiles::resolve_session_tool_config(
            self,
            meta.agent_id.as_deref(),
            meta.department_id.as_deref(),
            None,
        );
        if rd_gate.is_some_and(|(_, job)| matches!(job, "qa" | "secops")) {
            let local = [
                "read_file",
                "list_dir",
                "search_files",
                "shared_read",
                "shared_list",
                "run_shell",
                "scan_oss_vulnerabilities",
                "bot_message_send",
            ];
            let mut pins = resolved_tools
                .pinned_tool_ids
                .take()
                .unwrap_or_else(|| local.iter().map(|s| s.to_string()).collect());
            pins.retain(|name| local.contains(&name.as_str()));
            resolved_tools.pinned_tool_ids = Some(pins);
            resolved_tools.system_prompt_variant = Some("scoped_v1".into());
        }
        let computer = desktop_tools::bind(self, &meta, &mut resolved_tools, true);
        let tool_authz_check = self.self_weak.upgrade().map(|gw| {
            tool_profiles::build_session_tool_authz(
                gw,
                meta.session_id.clone(),
                meta.agent_id.clone(),
                meta.department_id.clone(),
                meta.caller_id.clone(),
            )
        });
        let git_push_authz = (meta.department_id.is_some()
            || meta.agent_kind == Some(AgentKind::TeamBot))
        .then(|| {
            self.self_weak
                .upgrade()
                .map(|gw| gw.build_git_push_authz_hook(meta.session_id.clone()))
        })
        .flatten();
        let git_relay_creds = (meta.department_id.is_some()
            || meta.agent_kind == Some(AgentKind::TeamBot))
        .then(|| {
            let aid = meta.agent_id.clone()?;
            let gw = self.self_weak.clone();
            let dept = meta.department_id.clone();
            Some(Arc::new(move || {
                let gw = gw.upgrade()?;
                if gw.departments.department_of(&aid).ok()? != dept {
                    return None;
                }
                if dept.is_some() && !gw.resolve_bot_workspace_config(&aid).ok()?.allow_remote_git {
                    return None;
                }
                gw.resolve_git_relay_creds(&aid)
            }) as ea_core::tools::GitRelayCredsFn)
        })
        .flatten();
        let require_sandbox = meta.department_id.is_some()
            || meta.agent_kind == Some(AgentKind::TeamBot)
            || cfg.enterprise.mode == ea_protocol::DeploymentMode::Enterprise;
        let store_ref = self.session_store.clone();
        let handle = SessionHandle::spawn(
            meta.clone(),
            SessionRuntimeConfig {
                data_dir: self.data_dir.clone(),
                extra_read_roots: Vec::new(),
                allowed_egress_hosts: cfg.allowed_egress_hosts,
                allow_private_egress_ips: cfg.allow_private_egress_ips,
                audit_store: Some(self.audit_store.clone()),
                mcp_hub: legacy_connectors.then(|| self.mcp_hub.clone()),
                memory_store: Some(self.memory_store.clone()),
                review_store: Some(self.reviews.clone()),
                caller_can_manage_agent,
            soul_updater: Some(Arc::new(soul::GatewaySoulUpdater::new(self.self_weak.clone()))),
            notify_sink: Some(notifications::notification_sink(self.self_weak.clone())),
            approval_notify: Some(notifications::approval_notifier(self.self_weak.clone())),
            explicit_notified: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                memory_agent_id: agent_profile.as_ref().map(|a| a.id.clone()),
                memory_write_policy: if agent_profile.as_ref().is_some_and(|a| a.kind == AgentKind::TeamBot) {
                    if caller_can_manage_agent && caller.system_role.can_manage_team_bots() {
                        ea_protocol::MemoryWritePolicy::TeamBotAdminCoaching {
                            agent_id: agent_profile.as_ref().map(|a| a.id.clone()).unwrap_or_default(),
                        }
                    } else {
                        ea_protocol::MemoryWritePolicy::LockedReadOnly
                    }
                } else {
                    ea_protocol::MemoryWritePolicy::PersonalOwner
                },
                memory_change_notifier: Some(notifications::memory_change_notifier(self.self_weak.clone())),
                state_change_notifier: Some(notifications::state_change_notifier(self.self_weak.clone())),
                hooks: Some(self.hooks.clone()),
                scheduler: Some(self.scheduler.clone()),
                notification_webhook_url: cfg.notification_webhook_url,
                agent_profile,
                extra_egress_headers,
                bot_router: Some(self.bot_router.clone()),
                repo_ledger: Some(self.repo_ledger.clone()),
                is_group_session: false,
                default_speaker: None,
                group_roster_block: None,
                caller_profile: Some(caller),
                skill_job_code,
                skill_allowlist,
                input_feed: Some(input_feed),
                pinned_tool_ids: resolved_tools.pinned_tool_ids,
                tool_template_version: resolved_tools.template_version,
                system_prompt_variant: resolved_tools.system_prompt_variant,
                tool_policy_revision: Some(resolved_tools.policy_revision),
                tool_authz_check,
                git_push_authz,
                computer,
                git_relay_creds,
                require_sandbox,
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

    /// Compatibility for unauthenticated local daemons (no auth token and no principal header):
    /// legacy desktop builds relied on the implicit local `usr_alice` principal.
    pub fn is_open_legacy_request(&self, headers: &HeaderMap) -> bool {
        self.auth_token.is_none()
            && !self.departments.has_jobs()
            && !headers.contains_key("x-ea-principal")
            && headers.get("x-ea-session-token").and_then(|v| v.to_str().ok()).is_none_or(|s| s.trim().is_empty())
    }

    // Recheck the stored scope against current placement. An old transcript
    // does not follow a job into a new department.
    fn department_access(&self, meta: &SessionMeta, principal: &str) -> bool {
        if !self.project_access(meta,principal,false) {return false;}
        if meta.department_id.is_none() && self.overlaps_project(meta.source_repo_cwd.as_deref().unwrap_or(&meta.cwd)) {return false;}
        let Some(agent) = meta.agent_id.as_deref() else { return meta.department_id.is_none() };
        if meta.agent_kind != Some(AgentKind::TeamBot) { return meta.department_id.is_none(); }
        match (&meta.department_id, self.departments.department_of(agent)) {
            (None, Ok(None)) => true,
            (Some(expected), Ok(Some(actual))) if expected == &actual => {
                self.departments.active_member(expected, agent, principal)
                    || (meta.session_id.starts_with("bcw_")
                        && self.departments.active_service_actor(expected, agent, principal))
            }
            _ => false,
        }
    }

    /// Returns whether `caller` may read/subscribe to a session transcript.
    /// Group rooms are shared, task threads and 1:1 private chats stay caller-scoped, and ephemeral
    /// `gw_*` worker sessions are never exposed through the public API.
    pub fn can_read_session(&self, caller: &ea_protocol::PrincipalRecord, meta: &SessionMeta) -> bool {
        if !self.department_access(meta, &caller.id) { return false; }
        if meta.session_id.starts_with("gw_") {
            return false;
        }
        if meta.session_id.starts_with("bcw_") {
            return meta.caller_id.as_deref() == Some(caller.id.as_str());
        }
        if meta.session_id.starts_with("rtw_") {
            return meta.caller_id.as_deref() == Some(caller.id.as_str())
                || caller.system_role.can_configure_system();
        }
        if meta.agent_kind == Some(AgentKind::Group) {
            return meta
                .agent_id
                .as_deref()
                .and_then(|aid| self.agent_store.get(aid).ok().flatten())
                .is_some_and(|group| group.is_visible_to_principal(caller));
        }
        if meta.title.starts_with("[Routine]") {
            return meta.caller_id.as_deref() == Some(caller.id.as_str());
        }
        // Legacy bare workspace sessions created directly by low-level tests have no agent and no
        // owner. Every Agent-bound (Personal/TeamBot/task-thread) session must have an owner match.
        if meta.agent_id.is_none() && meta.caller_id.is_none() {
            return true;
        }
        meta.caller_id.as_deref() == Some(caller.id.as_str())
    }

    /// Pushes a freshly persisted AgentProfile into every live session/worker that binds it.
    pub fn sync_agent_profile_to_live_sessions(&self, updated: &AgentProfile) {
        let group_scope = format!("group_boro:{}", updated.id);
        for entry in self.sessions.iter() {
            let agent_id = entry.value().meta.lock().agent_id.clone();
            let matches = agent_id.as_deref() == Some(updated.id.as_str())
                || (updated.kind == AgentKind::Group
                    && agent_id.as_deref() == Some(group_scope.as_str()));
            if matches {
                entry.value().update_live_agent_profile(updated.clone());
            }
        }
    }

    /// Drops idle cached sessions so a newly edited SOUL.md governs the next turn.
    pub fn invalidate_brain_doc_sessions(&self, agent: &AgentProfile) {
        let targets: Vec<String> = if agent.kind == AgentKind::Group {
            vec![group_room::group_boro_scope_id(&agent.id)]
        } else {
            vec![agent.id.clone()]
        };
        let removed: Vec<String> = self
            .sessions
            .iter()
            .filter(|entry| {
                let meta = entry.value().meta.lock();
                meta.agent_id
                    .as_deref()
                    .is_some_and(|id| targets.iter().any(|target| target == id))
                    && meta.agent_kind != Some(AgentKind::Group)
            })
            .map(|entry| entry.key().clone())
            .collect();
        let removed_set: std::collections::HashSet<String> = removed.iter().cloned().collect();
        for sid in &removed {
            self.sessions.remove(sid);
        }
        self.bot_router.remove_worker_sessions(&removed_set);
    }

    fn invalidate_department_sessions(&self, department: &str, principal: &str) {
        let ids: std::collections::HashSet<_> = self.sessions.iter().filter_map(|entry| {
            let meta = entry.meta.lock();
            (meta.department_id.as_deref() == Some(department)
                && (meta.caller_id.as_deref() == Some(principal) || meta.caller_id.is_none()))
                .then(|| entry.key().clone())
        }).collect();
        for sid in &ids {
            if let Some((_, handle)) = self.sessions.remove(sid) { handle.retire(); }
        }
        self.bot_router.remove_worker_sessions(&ids);
    }

    fn retire_team_bot(&self, agent_id: &str) {
        let removed: std::collections::HashSet<String> = self.sessions.iter()
            .filter(|entry| entry.value().meta.lock().agent_id.as_deref() == Some(agent_id))
            .map(|entry| entry.key().clone())
            .collect();
        for session_id in &removed {
            if let Some((_, handle)) = self.sessions.remove(session_id) {
                handle.retire();
            }
        }
        self.team_bot_queues.retire(agent_id);
        self.bot_router.remove_worker_sessions(&removed);
        self.group_pending_approvals.retain(|approval_id, session_id| {
            let keep = !removed.contains(session_id);
            if !keep { self.group_approval_requesters.remove(approval_id); }
            keep
        });
        self.group_pending_questions
            .retain(|_, (_, worker_sid, _, _)| !removed.contains(worker_sid));
        if let Err(error) = self.scheduler.disable_for_agent(agent_id) {
            tracing::warn!(%error, %agent_id, "Could not disable retired bot routines");
        }
    }

    /// Rehydrates a stored session lazily if the daemon restarted.
    pub async fn ensure_session_loaded(self: &Arc<Self>, session_id: &str) -> Option<SessionHandle> {
        if let Some(h) = self.sessions.get(session_id) {
            return Some(h.clone());
        }
        let list = self.session_store.list().ok()?;
        let mut meta = list.into_iter().find(|s| s.session_id == session_id)?;
        let cfg = self.config.read().clone();
        if !self.department_access(&meta, meta.caller_id.as_deref().unwrap_or_default()) { return None; }
        if meta.department_id.is_some() {
            if !same_endpoint(&meta.provider, &cfg.provider) || !WorkspaceResolver(self).check(&meta) { return None; }
            meta.provider = cfg.provider.clone();
        } else {
            inherit_endpoint_key(&mut meta.provider, &cfg.provider);
        }
        let agent_profile = meta
            .agent_id
            .as_deref()
            .and_then(|aid| self.agent_store.get(aid).ok().flatten());
        if meta.agent_kind == Some(AgentKind::Personal) && !cfg.enterprise.personal_agent_enabled {return None}
        if meta.agent_kind == Some(AgentKind::TeamBot) && agent_profile.is_none() {
            return None;
        }
        let legacy_connectors = meta.department_id.is_none();
        let extra_egress_headers = meta
            .agent_id
            .as_deref()
            .filter(|_| legacy_connectors)
            .map(|aid| self.agent_store.build_egress_header_map(aid))
            .unwrap_or_default();
        let caller_profile = meta
            .caller_id
            .as_deref()
            .map(|cid| self.agent_store.resolve_principal(cid));
        let caller_can_manage_agent = match (&caller_profile, &agent_profile) {
            (Some(caller), Some(agent)) => matches!(
                agent.effective_role_for(caller),
                Some(ea_protocol::BotAccessRole::Owner | ea_protocol::BotAccessRole::Manager)
            ),
            _ => false,
        };
        let skill_job_code = meta
            .department_id
            .as_ref()
            .and_then(|_| agent_profile.as_ref().and_then(|a| self.departments.job_code_of(&a.id).ok().flatten()));
        let skill_allowlist = meta
            .department_id
            .as_ref()
            .and_then(|_| agent_profile.as_ref().map(|a| a.skill_names.clone()));
        let input_feed = self.build_input_feed(&meta);
        let mut resolved_tools = tool_profiles::resolve_session_tool_config(
            self,
            meta.agent_id.as_deref(),
            meta.department_id.as_deref(),
            Some(&meta),
        );
        let computer = desktop_tools::bind(self, &meta, &mut resolved_tools, false);
        let tool_authz_check = self.self_weak.upgrade().map(|gw| {
            tool_profiles::build_session_tool_authz(
                gw,
                meta.session_id.clone(),
                meta.agent_id.clone(),
                meta.department_id.clone(),
                meta.caller_id.clone(),
            )
        });
        let git_push_authz = (meta.department_id.is_some()
            || meta.agent_kind == Some(AgentKind::TeamBot))
        .then(|| {
            self.self_weak
                .upgrade()
                .map(|gw| gw.build_git_push_authz_hook(meta.session_id.clone()))
        })
        .flatten();
        let git_relay_creds = (meta.department_id.is_some()
            || meta.agent_kind == Some(AgentKind::TeamBot))
        .then(|| {
            let aid = meta.agent_id.clone()?;
            let gw = self.self_weak.clone();
            let dept = meta.department_id.clone();
            Some(Arc::new(move || {
                let gw = gw.upgrade()?;
                if gw.departments.department_of(&aid).ok()? != dept {
                    return None;
                }
                if dept.is_some() && !gw.resolve_bot_workspace_config(&aid).ok()?.allow_remote_git {
                    return None;
                }
                gw.resolve_git_relay_creds(&aid)
            }) as ea_core::tools::GitRelayCredsFn)
        })
        .flatten();
        let require_sandbox = meta.department_id.is_some()
            || meta.agent_kind == Some(AgentKind::TeamBot)
            || cfg.enterprise.mode == ea_protocol::DeploymentMode::Enterprise;
        let store_ref = self.session_store.clone();
        let handle = SessionHandle::spawn(
            meta,
            SessionRuntimeConfig {
                data_dir: self.data_dir.clone(),
                extra_read_roots: Vec::new(),
                allowed_egress_hosts: cfg.allowed_egress_hosts,
                allow_private_egress_ips: cfg.allow_private_egress_ips,
                audit_store: Some(self.audit_store.clone()),
                mcp_hub: legacy_connectors.then(|| self.mcp_hub.clone()),
                memory_store: Some(self.memory_store.clone()),
                review_store: Some(self.reviews.clone()),
                caller_can_manage_agent,
                soul_updater: Some(Arc::new(soul::GatewaySoulUpdater::new(self.self_weak.clone()))),
            notify_sink: Some(notifications::notification_sink(self.self_weak.clone())),
            approval_notify: Some(notifications::approval_notifier(self.self_weak.clone())),
            explicit_notified: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                memory_agent_id: agent_profile.as_ref().map(|a| a.id.clone()),
                memory_write_policy: if agent_profile.as_ref().is_some_and(|a| a.kind == AgentKind::TeamBot) {
                    if caller_can_manage_agent && caller_profile.as_ref().is_some_and(|p| p.system_role.can_manage_team_bots()) {
                        ea_protocol::MemoryWritePolicy::TeamBotAdminCoaching {
                            agent_id: agent_profile.as_ref().map(|a| a.id.clone()).unwrap_or_default(),
                        }
                    } else {
                        ea_protocol::MemoryWritePolicy::LockedReadOnly
                    }
                } else {
                    ea_protocol::MemoryWritePolicy::PersonalOwner
                },
                memory_change_notifier: Some(notifications::memory_change_notifier(self.self_weak.clone())),
                state_change_notifier: Some(notifications::state_change_notifier(self.self_weak.clone())),
                hooks: Some(self.hooks.clone()),
                scheduler: Some(self.scheduler.clone()),
                notification_webhook_url: cfg.notification_webhook_url,
                agent_profile,
                extra_egress_headers,
                bot_router: Some(self.bot_router.clone()),
                repo_ledger: Some(self.repo_ledger.clone()),
                is_group_session: false,
                default_speaker: None,
                group_roster_block: None,
                caller_profile,
                skill_job_code,
                skill_allowlist,
                input_feed: Some(input_feed),
                pinned_tool_ids: resolved_tools.pinned_tool_ids,
                tool_template_version: resolved_tools.template_version,
                system_prompt_variant: resolved_tools.system_prompt_variant,
                tool_policy_revision: Some(resolved_tools.policy_revision),
                tool_authz_check,
                git_push_authz,
                computer,
                git_relay_creds,
                require_sandbox,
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

    /// Broadcasts a cache-invalidation frame. Only the agent id and family names are included.
    pub fn notify_permissions_updated(&self, principal_id: &str, reason: &str) {
        let _ = self.user_push_tx.send((
            principal_id.to_string(),
            ea_protocol::UserPushEvent::PermissionsUpdated {
                principal_id: principal_id.to_string(),
                reason: reason.to_string(),
                updated_at_ms: ea_protocol::now_ms(),
            },
        ));
    }

    pub(crate) fn can_receive_agent_work_change(&self, caller_id: &str, agent_id: &str) -> bool {
        agent_id == "*" || self.agent_store.get(agent_id).ok().flatten().is_some_and(|agent| {
            agent.is_visible_to_principal(&self.agent_store.resolve_principal(caller_id))
        })
    }

    pub fn notify_agent_state_changed(&self, agent_id: &str, families: &[&str]) {
        let seq = self
            .global_event_seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let event = Event {
            seq,
            timestamp_ms: now_ms(),
            session_id: "global".to_string(),
            turn_id: None,
            msg: ea_protocol::EventMsg::AgentStateChanged {
                agent_id: agent_id.to_string(),
                families: families.iter().map(|f| (*f).to_string()).collect(),
                changed_at_ms: now_ms(),
            },
        };
        let _ = self.global_events_tx.send(event);
        let _ = self.user_push_tx.send((
            "*".to_string(),
            UserPushEvent::AgentStateChanged {
                agent_id: agent_id.to_string(),
                families: families.iter().map(|f| (*f).to_string()).collect(),
                changed_at_ms: now_ms(),
            },
        ));
    }

    /// Persists and fan-outs one user notification. The event payload never includes secrets.
    #[allow(clippy::too_many_arguments)]
    pub fn create_user_notification(
        &self,
        recipient: &str,
        kind: &str,
        priority: ea_protocol::NotificationPriority,
        title: &str,
        body: &str,
        agent_id: Option<&str>,
        agent_name: Option<&str>,
        target_session_id: Option<&str>,
        report_session_id: Option<&str>,
        routine_id: Option<&str>,
    ) -> Option<NotificationRecord> {
        let rec = self
            .notifications
            .insert(
                recipient,
                kind,
                priority,
                title,
                body,
                agent_id,
                agent_name,
                target_session_id,
                report_session_id,
                routine_id,
            )
            .ok()?;
        let unread = self.notifications.count_unread(recipient);
        let _ = self.user_push_tx.send((
            recipient.to_string(),
            UserPushEvent::NotificationCreated {
                notification: rec.clone(),
                unread_count: unread,
            },
        ));
        if let Some(url) = self
            .config
            .read()
            .notification_webhook_url
            .clone()
            .filter(|u| !u.trim().is_empty())
        {
            let mut payload = serde_json::to_value(&rec).unwrap_or_default();
            xai_grok_secrets::redact_json_string_values(&mut payload);
            tokio::spawn(async move {
                if let Ok(client) = xai_grok_extra_ca::build_reqwest_client(|b| {
                    b.timeout(std::time::Duration::from_secs(10))
                }) {
                    let _ = client.post(url).json(&payload).send().await;
                }
            });
        }
        Some(rec)
    }

    pub fn is_draining(&self) -> bool {
        !self.accepting_work.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub fn set_draining(&self, draining: bool) {
        self.accepting_work
            .store(!draining, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn shell_sandbox(&self) -> &'static str {
        self.shell_sandbox
    }

    /// Consumes pending `delivery_outbox` terminal run records, archiving child delegations
    /// quietly and emitting a single deduplicated user notification for root terminal runs.
    pub async fn drain_delivery_outbox_once(self: &Arc<Self>) -> usize {
        let now = now_ms();
        let Ok(rows) = self.executions.list_pending_outbox(now, 64) else {
            return 0;
        };
        let mut processed = 0usize;
        for (event_key, run_id, recipient_id, session_id, agent_id, department_id, source, run_state) in rows {
            if matches!(source.as_str(), "delegation" | "callback")
                || self.executions.is_child_delivery_run(&run_id)
            {
                if self.executions.mark_outbox_delivered(&event_key).is_ok() {
                    processed += 1;
                }
                continue;
            }
            let meta_opt = self.session_store.get(&session_id).ok().flatten();
            let member_ok = !department_id.is_empty()
                && self.departments.active_member(&department_id, &agent_id, &recipient_id);
            let session_ok = meta_opt.as_ref().is_some_and(|meta| {
                let principal = self.agent_store.resolve_principal(&recipient_id);
                self.can_read_session(&principal, meta) && WorkspaceResolver(self).check(meta)
            });
            if !member_ok || !session_ok {
                let _ = self.executions.mark_outbox_delivered(&event_key);
                processed += 1;
                continue;
            }
            let st = run_state.as_deref().unwrap_or("completed");
            let priority = match st {
                "completed" => NotificationPriority::Info,
                "needs_review" | "budget_exceeded" | "interrupted" => NotificationPriority::Warning,
                _ => NotificationPriority::Urgent,
            };
            let agent_name = self
                .agent_store
                .get(&agent_id)
                .ok()
                .flatten()
                .map(|a| a.name);
            let title = format!("Run terminal status: {st}");
            let body = format!("Task run {run_id} settled as {st}.");
            let delivered = self
                .notifications
                .insert_with_proactive(
                    &recipient_id,
                    "task_terminal",
                    priority,
                    &title,
                    &body,
                    Some(&agent_id),
                    agent_name.as_deref(),
                    Some(&session_id),
                    Some(&event_key),
                    None,
                    None,
                    Some(&run_id),
                )
                .is_ok();
            if delivered {
                let _ = self.executions.mark_outbox_delivered(&event_key);
                processed += 1;
            } else {
                let _ = self.executions.mark_outbox_retry(&event_key, now + 10_000);
            }
        }
        processed
    }

    /// Validates RBAC before delivering a `Submission` to a session, enforces Team Bot escalation
    /// and group-chat `AllowForSession` locks, and coordinates Composite Group Chat routing.
    pub fn submit_with_rbac(
        self: &Arc<Self>,
        handle: &SessionHandle,
        caller_id: &str,
        sub: Submission,
    ) -> Result<(), String> {
        self.submit_with_rbac_receipt(handle, caller_id, sub)
            .map(|_| ())
            .map_err(|rej| rej.message)
    }

    pub async fn submit_with_rbac_receipt_async(
        self: &Arc<Self>,
        handle: &SessionHandle,
        caller_id: &str,
        sub: Submission,
    ) -> Result<continuous_chat::SubmissionReceipt, continuous_chat::SubmissionRejection> {
        use continuous_chat::{SubmissionReceipt, SubmissionRejection};

        if let Op::UserTurn {
            ref prompt,
            ref client_turn_id,
            in_reply_to_message_id: Some(ref pmsg_id),
            ..
        } = sub.op
        {
            let client_id_hint = client_turn_id
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| (!sub.id.trim().is_empty()).then(|| sub.id.clone()));
            let reject = |status: StatusCode, code: &str, msg: String| {
                SubmissionRejection::new(status, code, msg)
                    .with_client_turn_id(client_id_hint.clone())
            };
            let meta = handle.meta.lock().clone();
            let is_group = meta.agent_kind == Some(AgentKind::Group) || handle.is_group_session();
            let caller = self.agent_store.resolve_principal(caller_id);
            if !self.department_access(&meta, caller_id) || !WorkspaceResolver(self).check(&meta) {
                return Err(reject(
                    StatusCode::FORBIDDEN,
                    "forbidden",
                    "Department session access denied".into(),
                ));
            }
            if self.is_draining() {
                return Err(reject(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "draining",
                    "Daemon is draining for maintenance; new turns are temporarily paused."
                        .to_string(),
                ));
            }
            if is_group
                || !(meta.caller_id.as_deref() == Some(caller.id.as_str())
                    || (meta.agent_id.is_none() && meta.caller_id.is_none()))
            {
                return Err(reject(
                    StatusCode::FORBIDDEN,
                    "forbidden",
                    "proactive reply requires matching private recipient session".into(),
                ));
            }
            let req = proactive::ProactiveResponseRequest {
                response_key: client_turn_id.clone(),
                action: Some("reply".to_string()),
                reply_text: prompt.clone(),
                expected_revision: None,
                selected_item_keys: Vec::new(),
                item_actions: Vec::new(),
                session_id: Some(meta.session_id.clone()),
            };
            let outcome = self
                .proactive
                .handle_response(pmsg_id, caller_id, req)
                .await
                .map_err(|(st, msg)| reject(st, "proactive_rejected", msg))?;
            let status = outcome["status"].as_str().unwrap_or("handled");
            if status != "handled" {
                let note = outcome["reason"].as_str().unwrap_or(status);
                let _ = handle.deliver_proactive_assistant_message(
                    "Proactive Action Status",
                    &format!("[{status}] {note}"),
                    None,
                    None,
                );
            }
            return Ok(SubmissionReceipt {
                accepted: true,
                client_turn_id: client_id_hint,
                session_id: meta.session_id,
                server_seq: None,
                state: Some(ea_protocol::SessionInputState::Completed),
                run_id: None,
                reason_code: None,
                is_duplicate: false,
                duplicate_event: None,
            });
        }

        self.submit_with_rbac_receipt(handle, caller_id, sub)
    }

    /// Validates RBAC before delivering a `Submission` to a session, enforces Team Bot escalation
    /// and group-chat `AllowForSession` locks, coordinates continuous chat & Composite Group Chat routing,
    /// and returns a structured durability receipt or rejection.
    pub fn submit_with_rbac_receipt(
        self: &Arc<Self>,
        handle: &SessionHandle,
        caller_id: &str,
        mut sub: Submission,
    ) -> Result<continuous_chat::SubmissionReceipt, continuous_chat::SubmissionRejection> {
        use continuous_chat::{SubmissionReceipt, SubmissionRejection};

        let meta = handle.meta.lock().clone();
        let client_id_hint = match &sub.op {
            Op::UserTurn { client_turn_id, .. } => client_turn_id
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| (!sub.id.trim().is_empty()).then(|| sub.id.clone())),
            Op::AttachmentReady { client_turn_id, .. } => Some(client_turn_id.clone()),
            _ => None,
        };
        let reject = |status: StatusCode, code: &str, msg: String| {
            SubmissionRejection::new(status, code, msg).with_client_turn_id(client_id_hint.clone())
        };

        let is_group = meta.agent_kind == Some(AgentKind::Group) || handle.is_group_session();
        let caller = self.agent_store.resolve_principal(caller_id);
        if !self.department_access(&meta, caller_id) || !WorkspaceResolver(self).check(&meta)
            || (meta.department_id.is_some() && matches!(sub.op, Op::ConfigureSession { .. }))
        {
            return Err(reject(StatusCode::FORBIDDEN, "forbidden", "Department session access denied".into()));
        }
        let authoritative_author = MessageAuthor::from_principal(&caller);
        if let Op::ConfigureSession { provider: Some(provider), .. } = &mut sub.op {
            let cfg = self.config.read();
            inherit_endpoint_key(provider, &cfg.provider);
        }
        if matches!(sub.op, Op::DeliverProactiveMessage { .. }) {
            return Err(reject(StatusCode::FORBIDDEN, "forbidden", "DeliverProactiveMessage is internal-only".to_string()));
        }
        if self.is_draining()
            && matches!(
                sub.op,
                Op::UserTurn { .. } | Op::Steer { .. } | Op::SideQuestion { .. }
            )
        {
            return Err(reject(
                StatusCode::SERVICE_UNAVAILABLE,
                "draining",
                "Daemon is draining for maintenance; new turns are temporarily paused.".to_string(),
            ));
        }

        if matches!(
            sub.op,
            Op::UserTurn {
                in_reply_to_message_id: Some(_),
                ..
            }
        ) {
            return Err(reject(
                StatusCode::INTERNAL_SERVER_ERROR,
                "async_required",
                "proactive reply requires async submit path".into(),
            ));
        }

        // Zero-trust client author: every human turn or side question is stamped from the authenticated token.
        match &mut sub.op {
            Op::UserTurn { author, initiator, .. } => {
                *author = Some(authoritative_author.clone());
                if meta.department_id.is_some() || initiator.as_deref() == Some("bot_callback") {
                    *initiator = None;
                }
            }
            Op::SideQuestion { author, .. } => {
                *author = Some(authoritative_author.clone());
            }
            Op::AnswerUserQuestion { answered_by, .. } => {
                *answered_by = Some(authoritative_author.clone());
            }
            _ => {}
        }

        // 1:1 private chats and task threads are owned by exactly one employee. Approval decisions
        // remain cross-session because approvers must be able to sign off on escalations.
        let ownership_sensitive = matches!(
            &sub.op,
            Op::UserTurn { .. }
                | Op::Steer { .. }
                | Op::SideQuestion { .. }
                | Op::AnswerUserQuestion { .. }
                | Op::AttachmentReady { .. }
                | Op::UndoToCheckpoint { .. }
                | Op::CompactNow
                | Op::Interrupt
                | Op::ConfigureSession { .. }
        );
        if !is_group
            && ownership_sensitive
            && !(meta.caller_id.as_deref() == Some(caller.id.as_str())
                || (meta.agent_id.is_none() && meta.caller_id.is_none()))
        {
            let msg = "Session belongs to another employee; start your own conversation with this bot."
                .to_string();
            handle.emit_error(msg.clone());
            return Err(reject(StatusCode::FORBIDDEN, "forbidden_other_user_session", msg));
        }

        if is_group && matches!(sub.op, Op::Steer { .. }) {
            let msg = "Group chat messages must be sent as complete UserTurn operations, not Steer."
                .to_string();
            handle.emit_error(msg.clone());
            return Err(reject(StatusCode::BAD_REQUEST, "group_no_steer", msg));
        }

        let bound_agent = meta.agent_id.as_deref()
            .map(|id| self.agent_store.get(id)).transpose()
            .map_err(|error| reject(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", error.to_string()))?.flatten();
        if meta.agent_kind == Some(AgentKind::TeamBot) && bound_agent.is_none() {
            return Err(reject(StatusCode::NOT_FOUND, "agent_deleted", "This Team Bot was deleted".into()));
        }
        if let Some(agent) = &bound_agent {
            let role = agent.effective_role_for(&caller);
            if agent.kind == AgentKind::TeamBot
                && role.is_none()
                && matches!(sub.op, Op::UserTurn { .. } | Op::SideQuestion { .. } | Op::AttachmentReady { .. })
            {
                return Err(reject(StatusCode::FORBIDDEN, "forbidden", "Team Bot is not visible to this employee".into()));
            }
            let viewer_read_only = role == Some(ea_protocol::BotAccessRole::Viewer);
            let mutating_control = matches!(
                &sub.op,
                Op::ConfigureSession { .. }
                    | Op::UndoToCheckpoint { .. }
                    | Op::CompactNow
                    | Op::AnswerUserQuestion { .. }
            );
            if viewer_read_only && mutating_control {
                let msg =
                    "Viewer access is read-only; configuration and workspace mutations are forbidden."
                        .to_string();
                handle.emit_error(msg.clone());
                return Err(reject(StatusCode::FORBIDDEN, "viewer_read_only", msg));
            }
        }

        if let Op::ConfigureSession {
            provider: Some(_),
            ..
        } = &sub.op
        {
            if !caller.system_role.can_configure_system() {
                let msg = format!(
                    "System Administrator privileges required to modify session model provider (principal `{caller_id}` is `{}`).",
                    caller.system_role.as_str()
                );
                handle.emit_error(msg.clone());
                return Err(reject(StatusCode::FORBIDDEN, "admin_required", msg));
            }
        }

        if let Op::ApprovalDecision {
            approval_id,
            decision,
        } = &sub.op
        {
            if is_group && matches!(decision, DecisionKind::AllowForSession) {
                let msg = "AllowForSession is disabled in group-chat rooms; only ApproveOnce or Deny is permitted.".to_string();
                handle.emit_error(msg.clone());
                return Err(reject(StatusCode::FORBIDDEN, "group_no_allow_for_session", msg));
            }
            if let Some(aid) = &meta.agent_id
                && let Ok(Some(agent)) = self.agent_store.get(aid)
                && matches!(agent.kind, AgentKind::TeamBot | AgentKind::Group)
            {
                let is_current_requester = is_group
                    && agent.approver_ids.is_empty()
                    && self
                        .group_approval_requesters
                        .get(approval_id)
                        .is_some_and(|r| r.value() == caller_id);
                if !agent.can_approve(caller_id) && !is_current_requester {
                    let msg = format!(
                        "Approval escalation required: principal `{caller_id}` is not an authorized approver for `{}` ({}).",
                        agent.name,
                        agent.approver_ids.join(", ")
                    );
                    handle.emit_error(msg.clone());
                    return Err(reject(StatusCode::FORBIDDEN, "approval_escalation_required", msg));
                }
            } else if let Some(aid) = &meta.agent_id
                && let Ok(Some(agent)) = self.agent_store.get(aid)
                && agent.kind == AgentKind::Personal
                && !agent.can_approve(caller_id)
            {
                let msg = "Personal assistant approvals are restricted to the owner.".to_string();
                handle.emit_error(msg.clone());
                return Err(reject(StatusCode::FORBIDDEN, "forbidden", msg));
            }

            if meta.department_id.is_some() {
                let agent = meta.agent_id.as_deref()
                    .and_then(|id| self.agent_store.get(id).ok().flatten())
                    .ok_or_else(|| reject(StatusCode::BAD_REQUEST, "approval_unavailable", "Missing approval scope".into()))?;
                let requester = meta.caller_id.as_deref().ok_or_else(|| reject(StatusCode::BAD_REQUEST, "approval_unavailable", "Missing requester".into()))?;
                if !agent.can_approve(caller_id) || !self.department_access(&meta, requester)
                    || !agent.is_visible_to_principal(&self.agent_store.resolve_principal(requester))
                    || !handle.has_pending_approval(approval_id)
                {
                    return Err(reject(StatusCode::FORBIDDEN, "approval_unavailable", "Approval unavailable".into()));
                }
                self.executions.consume_approval(approval_id, caller_id, decision, &agent, &meta)
                    .map_err(|_| reject(StatusCode::FORBIDDEN, "approval_unavailable", "Approval unavailable".to_string()))?;
            }

            if is_group
                && !handle.has_pending_approval(approval_id)
                && let Some((_, worker_sid)) = self.group_pending_approvals.remove(approval_id)
            {
                handle.emit_event_msg(ea_protocol::EventMsg::ApprovalResolved {
                    approval_id: approval_id.clone(),
                    decision: decision.clone(),
                });
                if let Some(worker_h) = self.sessions.get(&worker_sid) {
                    worker_h
                        .submit(Submission {
                            id: sub.id,
                            session_id: worker_sid,
                            op: Op::ApprovalDecision {
                                approval_id: approval_id.clone(),
                                decision: decision.clone(),
                            },
                        })
                        .map_err(|e| reject(StatusCode::INTERNAL_SERVER_ERROR, "actor_stopped", e.to_string()))?;
                }
                return Ok(SubmissionReceipt {
                    accepted: true,
                    client_turn_id: client_id_hint,
                    session_id: meta.session_id,
                    server_seq: None,
                    state: None,
                    run_id: None,
                    reason_code: None,
                    is_duplicate: false,
                    duplicate_event: None,
                });
            }
        }

        if let Op::AnswerUserQuestion {
            request_id,
            response,
            answered_by,
        } = &sub.op
        {
            if is_group {
                if let Some((_, (_, worker_sid, _, _))) =
                    self.group_pending_questions.remove(request_id)
                {
                    handle.emit_event_msg(ea_protocol::EventMsg::UserQuestionResolved {
                        request_id: request_id.clone(),
                        response: response.clone(),
                        answered_by: answered_by.clone(),
                    });
                    if let Some(worker_h) = self.sessions.get(&worker_sid) {
                        worker_h
                            .submit(Submission {
                                id: sub.id,
                                session_id: worker_sid,
                                op: Op::AnswerUserQuestion {
                                    request_id: request_id.clone(),
                                    response: response.clone(),
                                    answered_by: answered_by.clone(),
                                },
                            })
                            .map_err(|e| {
                                reject(
                                    StatusCode::INTERNAL_SERVER_ERROR,
                                    "actor_stopped",
                                    e.to_string(),
                                )
                            })?;
                    }
                    return Ok(SubmissionReceipt {
                        accepted: true,
                        client_turn_id: client_id_hint,
                        session_id: meta.session_id,
                        server_seq: None,
                        state: None,
                        run_id: None,
                        reason_code: None,
                        is_duplicate: false,
                        duplicate_event: None,
                    });
                }
                let Some(questions) = handle.find_unresolved_question_from_rollout(request_id) else {
                    return Err(reject(
                        StatusCode::CONFLICT,
                        "question_already_resolved",
                        "This clarification question has already been answered or expired.".into(),
                    ));
                };
                handle.emit_event_msg(ea_protocol::EventMsg::UserQuestionResolved {
                    request_id: request_id.clone(),
                    response: response.clone(),
                    answered_by: answered_by.clone(),
                });
                if let Some(continuation_prompt) =
                    ea_core::user_question::format_fallback_user_turn_prompt(&questions, response)
                {
                    sub.op = Op::UserTurn {
                        prompt: continuation_prompt,
                        author: Some(authoritative_author.clone()),
                        mentioned_agent_ids: Vec::new(),
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: Some(format!("uqr_{request_id}")),
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    };
                } else {
                    return Ok(SubmissionReceipt {
                        accepted: true,
                        client_turn_id: client_id_hint,
                        session_id: meta.session_id,
                        server_seq: None,
                        state: None,
                        run_id: None,
                        reason_code: None,
                        is_duplicate: false,
                        duplicate_event: None,
                    });
                }
            } else if request_id.starts_with("spec_cr_")
                && !matches!(response,ea_protocol::UserQuestionResponse::Submitted{answers}
                if answers.get("spec_ambiguity").is_some_and(|a| !a.selected_labels.iter().any(|s|s=="Keep paused")
                && (a.selected_labels.iter().any(|s|s=="Clarify and revise") || a.custom_text.as_ref().is_some_and(|s|!s.trim().is_empty()))))
            {
                if handle
                    .find_unresolved_question_from_rollout(request_id)
                    .is_none()
                {
                    return Err(reject(
                        StatusCode::CONFLICT,
                        "question_already_resolved",
                        "Question unavailable".into(),
                    ));
                }
                handle.emit_event_msg(ea_protocol::EventMsg::UserQuestionResolved {
                    request_id: request_id.clone(),
                    response: response.clone(),
                    answered_by: answered_by.clone(),
                });
                return Ok(SubmissionReceipt {
                    accepted: true,
                    client_turn_id: client_id_hint,
                    session_id: meta.session_id,
                    server_seq: None,
                    state: None,
                    run_id: None,
                    reason_code: None,
                    is_duplicate: false,
                    duplicate_event: None,
                });
            } else if handle.has_pending_question(request_id) {
                handle.submit(sub).map_err(|e| {
                    reject(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "actor_stopped",
                        e.to_string(),
                    )
                })?;
                return Ok(SubmissionReceipt {
                    accepted: true,
                    client_turn_id: client_id_hint,
                    session_id: meta.session_id,
                    server_seq: None,
                    state: None,
                    run_id: None,
                    reason_code: None,
                    is_duplicate: false,
                    duplicate_event: None,
                });
            } else {
                let Some(questions) = handle.find_unresolved_question_from_rollout(request_id) else {
                    return Err(reject(
                        StatusCode::CONFLICT,
                        "question_already_resolved",
                        "This clarification question has already been answered or expired.".into(),
                    ));
                };
                handle.emit_event_msg(ea_protocol::EventMsg::UserQuestionResolved {
                    request_id: request_id.clone(),
                    response: response.clone(),
                    answered_by: answered_by.clone(),
                });
                if let Some(continuation_prompt) =
                    ea_core::user_question::format_fallback_user_turn_prompt(&questions, response)
                {
                    sub.op = Op::UserTurn {
                        prompt: continuation_prompt,
                        author: Some(authoritative_author.clone()),
                        mentioned_agent_ids: Vec::new(),
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: Some(format!("uqr_{request_id}")),
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    };
                } else {
                    return Ok(SubmissionReceipt {
                        accepted: true,
                        client_turn_id: client_id_hint,
                        session_id: meta.session_id,
                        server_seq: None,
                        state: None,
                        run_id: None,
                        reason_code: None,
                        is_duplicate: false,
                        duplicate_event: None,
                    });
                }
            }
        }

        if let Op::Interrupt = &sub.op {
            self.mark_session_hub_stopped(&meta.session_id, caller_id);
            handle
                .submit(sub)
                .map_err(|e| reject(StatusCode::INTERNAL_SERVER_ERROR, "actor_stopped", e.to_string()))?;
            return Ok(SubmissionReceipt {
                accepted: true,
                client_turn_id: None,
                session_id: meta.session_id,
                server_seq: None,
                state: None,
                run_id: None,
                reason_code: None,
                is_duplicate: false,
                duplicate_event: None,
            });
        }

        if let Op::AttachmentReady {
            ref client_turn_id,
            ref attachment_id,
            state: att_state,
            ref attachment,
            ref error,
        } = sub.op
        {
            self.handle_attachment_ready(
                handle,
                &caller,
                &meta,
                client_turn_id,
                attachment_id,
                att_state,
                attachment.clone(),
                error.clone(),
            )?;
            return Ok(SubmissionReceipt {
                accepted: true,
                client_turn_id: Some(client_turn_id.clone()),
                session_id: meta.session_id,
                server_seq: None,
                state: None,
                run_id: None,
                reason_code: None,
                is_duplicate: false,
                duplicate_event: None,
            });
        }

        match &mut sub.op {
            Op::UserTurn { attachments, .. } | Op::SideQuestion { attachments, .. } | Op::Steer { attachments, .. } => {
                *attachments = attachments::resolve_turn_attachments(
                    &self.data_dir,
                    &meta.session_id,
                    attachments,
                )
                .map_err(|error| {
                    handle.emit_error(error.clone());
                    reject(StatusCode::FORBIDDEN, "invalid_attachment", error)
                })?;
            }
            _ => {}
        }

        // Instantaneous read-only `/btw` side question bypasses both Team Bot queues and group room waiting.
        let btw_payload = match &sub.op {
            Op::SideQuestion {
                question,
                attachments,
                author,
                ..
            } => Some((question.clone(), attachments.clone(), author.clone())),
            Op::UserTurn {
                prompt,
                attachments,
                author,
                delivery_mode,
                ..
            } if *delivery_mode == Some(DeliveryMode::Btw)
                || prompt.trim_start().starts_with("/btw ") =>
            {
                let trimmed = prompt.trim_start();
                let clean_q = trimmed
                    .strip_prefix("/btw ")
                    .map(str::trim_start)
                    .unwrap_or(trimmed)
                    .to_string();
                Some((clean_q, attachments.clone(), author.clone()))
            }
            _ => None,
        };
        if let Some((question, attachments, author)) = btw_payload {
            let live_status_context = bound_agent.as_ref().and_then(|agent| {
                (agent.kind == AgentKind::TeamBot).then(|| {
                    self.team_bot_queues
                        .snapshot(self, agent, &caller)
                        .ok()
                        .map(|snap| {
                            format!(
                                "Team Bot `@{}`, active={:?}, queued_count={}",
                                agent.handle,
                                snap.active.as_ref().map(|a| &a.caller_display_name),
                                snap.queued.len()
                            )
                        })
                })
                .flatten()
            });
            let handle_c = handle.clone();
            tokio::spawn(async move {
                if let Err(err) = handle_c
                    .ask_side_question(question, attachments, author, live_status_context)
                    .await
                {
                    handle_c.emit_error(err.to_string());
                }
            });
            return Ok(SubmissionReceipt {
                accepted: true,
                client_turn_id: client_id_hint,
                session_id: meta.session_id,
                server_seq: None,
                state: Some(ea_protocol::SessionInputState::Completed),
                run_id: None,
                reason_code: None,
                is_duplicate: false,
                duplicate_event: None,
            });
        }

        if is_group
            && let Op::UserTurn {
                ref prompt,
                ref mentioned_agent_ids,
                reply_to_seq,
                ref attachments,
                ref client_turn_id,
                ..
            } = sub.op
            && let Some(aid) = &meta.agent_id
            && let Ok(Some(group_profile)) = self.agent_store.get(aid)
        {
            if let Some(nonce) = client_turn_id.as_deref().filter(|n| !n.trim().is_empty())
                && self
                    .group_message_nonces
                    .insert((meta.session_id.clone(), caller_id.to_string(), nonce.to_string()), ())
                    .is_some()
            {
                return Ok(SubmissionReceipt {
                    accepted: true,
                    client_turn_id: Some(nonce.to_string()),
                    session_id: meta.session_id,
                    server_seq: None,
                    state: Some(ea_protocol::SessionInputState::Consumed),
                    run_id: None,
                    reason_code: None,
                    is_duplicate: true,
                    duplicate_event: None,
                });
            }
            group_room::spawn_group_user_turn(
                self.clone(),
                handle.clone(),
                group_profile,
                caller_id.to_string(),
                prompt.clone(),
                mentioned_agent_ids.clone(),
                reply_to_seq,
                attachments.clone(),
            );
            if let Some(cid) = client_id_hint.clone() {
                handle.emit_event_msg(EventMsg::InputAccepted {
                    client_turn_id: cid,
                    session_id: meta.session_id.clone(),
                    server_seq: 0,
                    state: ea_protocol::SessionInputState::Consumed,
                    run_id: None,
                    reason_code: None,
                    client_stream_id: None,
                    client_seq: None,
                    prompt: prompt.clone(),
                    attachments: attachments.clone(),
                    pending_attachments: Vec::new(),
                    author: Some(authoritative_author),
                });
            }
            return Ok(SubmissionReceipt {
                accepted: true,
                client_turn_id: client_id_hint,
                session_id: meta.session_id,
                server_seq: None,
                state: Some(ea_protocol::SessionInputState::Consumed),
                run_id: None,
                reason_code: None,
                is_duplicate: false,
                duplicate_event: None,
            });
        }

        // Continuous chat path for 1:1 non-group UserTurn submissions.
        // Shared TeamBot lanes preserve legacy P5 durable/duplicate-queue semantics for bare
        // payloads that omit continuous-chat metadata (`DeliveryMode::Auto`, `client_stream_id`,
        // `client_seq`, `pending_attachments`, or non-department `client_turn_id`). Explicit
        // non-Auto delivery modes (Steer / Queue / InterruptAndSend) never route as continuous.
        let is_team_bot_lane = bound_agent
            .as_ref()
            .is_some_and(|a| a.kind == AgentKind::TeamBot && meta.source_repo_cwd.is_none());
        let continuous_eligible = if !is_group
            && let Op::UserTurn {
                delivery_mode,
                in_reply_to_message_id: None,
                ref client_turn_id,
                ref client_stream_id,
                client_seq,
                ref pending_attachments,
                ..
            } = sub.op
            && matches!(delivery_mode, None | Some(DeliveryMode::Auto))
        {
            let has_continuous_meta = delivery_mode == Some(DeliveryMode::Auto)
                || client_stream_id.as_deref().is_some_and(|s| !s.trim().is_empty())
                || client_seq.is_some()
                || !pending_attachments.is_empty();
            if is_team_bot_lane {
                if meta.department_id.is_some() {
                    has_continuous_meta
                } else {
                    has_continuous_meta
                        || client_turn_id.as_deref().is_some_and(|s| !s.trim().is_empty())
                }
            } else {
                true
            }
        } else {
            false
        };
        if continuous_eligible {
            return self.submit_continuous_user_turn(
                handle,
                &caller,
                bound_agent.as_ref(),
                &meta,
                sub,
            );
        }

        if let Some(agent) = meta.agent_id.as_deref().and_then(|id| self.agent_store.get(id).ok().flatten())
            && agent.kind == AgentKind::TeamBot && meta.source_repo_cwd.is_none()
        {
            match &sub.op {
                Op::Steer { .. } => {
                    return match self.team_bot_queues.submit_steer(
                        self,
                        &agent,
                        handle,
                        &caller,
                        &sub,
                        true,
                    ) {
                        Ok(true) => Ok(SubmissionReceipt {
                            accepted: true,
                            client_turn_id: client_id_hint,
                            session_id: meta.session_id,
                            server_seq: None,
                            state: None,
                            run_id: None,
                            reason_code: None,
                            is_duplicate: false,
                            duplicate_event: None,
                        }),
                        Ok(false) => Err(reject(
                            StatusCode::CONFLICT,
                            "no_active_turn",
                            "A Team Bot turn must be active in this session before it can be steered"
                                .into(),
                        )),
                        Err(err) => {
                            let msg = err.to_string();
                            handle.emit_error(msg.clone());
                            let status = if msg == "request_key_conflict" {
                                StatusCode::CONFLICT
                            } else {
                                StatusCode::FORBIDDEN
                            };
                            Err(reject(status, "submit_failed", msg))
                        }
                    };
                }
                Op::UserTurn { delivery_mode, .. } => match delivery_mode {
                    Some(DeliveryMode::InterruptAndSend) => {
                        if meta.department_id.is_none() && handle.is_turn_active()
                            && self.team_bot_queues.active_in_session(&agent.id, &meta.session_id)
                        {
                            handle.shutdown();
                        }
                        self.team_bot_queues
                            .submit(self, &agent, handle, &caller, sub, None)
                            .map_err(|error| {
                                let status = if error.to_string() == "request_key_conflict" {
                                    StatusCode::CONFLICT
                                } else {
                                    StatusCode::FORBIDDEN
                                };
                                reject(status, "submit_failed", error.to_string())
                            })?;
                        return Ok(SubmissionReceipt {
                            accepted: true,
                            client_turn_id: client_id_hint,
                            session_id: meta.session_id,
                            server_seq: None,
                            state: None,
                            run_id: None,
                            reason_code: None,
                            is_duplicate: false,
                            duplicate_event: None,
                        });
                    }
                    Some(DeliveryMode::Steer) if self.team_bot_queues.is_busy(&agent.id) => {
                        if let Ok(true) = self.team_bot_queues.submit_steer(
                            self,
                            &agent,
                            handle,
                            &caller,
                            &sub,
                            false,
                        ) {
                            return Ok(SubmissionReceipt {
                                accepted: true,
                                client_turn_id: client_id_hint,
                                session_id: meta.session_id,
                                server_seq: None,
                                state: None,
                                run_id: None,
                                reason_code: None,
                                is_duplicate: false,
                                duplicate_event: None,
                            });
                        }
                        self.team_bot_queues
                            .submit(self, &agent, handle, &caller, sub, None)
                            .map_err(|error| {
                                let status = if error.to_string() == "request_key_conflict" {
                                    StatusCode::CONFLICT
                                } else {
                                    StatusCode::FORBIDDEN
                                };
                                reject(status, "submit_failed", error.to_string())
                            })?;
                        return Ok(SubmissionReceipt {
                            accepted: true,
                            client_turn_id: client_id_hint,
                            session_id: meta.session_id,
                            server_seq: None,
                            state: None,
                            run_id: None,
                            reason_code: None,
                            is_duplicate: false,
                            duplicate_event: None,
                        });
                    }
                    _ => {
                        self.team_bot_queues
                            .submit(self, &agent, handle, &caller, sub, None)
                            .map_err(|error| {
                                let status = if error.to_string() == "request_key_conflict" {
                                    StatusCode::CONFLICT
                                } else {
                                    StatusCode::FORBIDDEN
                                };
                                reject(status, "submit_failed", error.to_string())
                            })?;
                        return Ok(SubmissionReceipt {
                            accepted: true,
                            client_turn_id: client_id_hint,
                            session_id: meta.session_id,
                            server_seq: None,
                            state: None,
                            run_id: None,
                            reason_code: None,
                            is_duplicate: false,
                            duplicate_event: None,
                        });
                    }
                },
                _ => {}
            }
        }
        if let Op::UserTurn {
            prompt,
            attachments,
            delivery_mode: Some(mode),
            ..
        } = &sub.op
        {
            match mode {
                DeliveryMode::Steer if handle.is_turn_active() => {
                    sub.op = Op::Steer {
                        message: prompt.clone(),
                        attachments: attachments.clone(),
                    };
                }
                DeliveryMode::InterruptAndSend if handle.is_turn_active() => {
                    handle.shutdown();
                }
                _ => {}
            }
        }
        handle
            .submit(sub)
            .map_err(|e| reject(StatusCode::INTERNAL_SERVER_ERROR, "actor_stopped", e.to_string()))?;
        Ok(SubmissionReceipt {
            accepted: true,
            client_turn_id: client_id_hint,
            session_id: meta.session_id,
            server_seq: None,
            state: None,
            run_id: None,
            reason_code: None,
            is_duplicate: false,
            duplicate_event: None,
        })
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
        if self.is_draining() {
            anyhow::bail!("daemon_draining");
        }
        if !self.config.read().enterprise.personal_routines_enabled && let Some(id)=&routine.agent_id {
            anyhow::ensure!(self.agent_store.get(id)?.is_some_and(|a|a.kind!=AgentKind::Personal),"personal_routine_disabled");
        }
        let schedule_key = trigger_source
            .split_once(':')
            .map(|_| trigger_source.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(ref key) = schedule_key
            && !self.workflows.claim_routine_trigger(&routine.id, key)?
        {
            return Ok(format!("deduped:{}:{key}", routine.id));
        }

        if let Some(binding) = self.workflows.get_routine_binding(&routine.id)? {
            let state = self
                .self_weak
                .upgrade()
                .ok_or_else(|| anyhow::anyhow!("Gateway stopped"))?;
            let args: serde_json::Value = prompt_override
                .as_deref()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
                .unwrap_or_else(|| serde_json::json!({}));
            let requester_id = routine
                .created_by
                .clone()
                .ok_or_else(|| anyhow::anyhow!("missing routine owner"))?;
            let workflow_id = format!("wfr_{}", Uuid::new_v4().simple());
            if let Some(key) = &schedule_key {
                self.workflows.update_routine_trigger(
                    &routine.id,
                    key,
                    Some(&workflow_id),
                    None,
                    "claimed",
                );
            }

            let source_unavailable = args
                .get("source_unavailable")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let empty_work = args
                .get("advisories")
                .or_else(|| args.get("pending_items"))
                .and_then(|v| v.as_array())
                .is_some_and(|arr| arr.is_empty());

            if source_unavailable || empty_work {
                let def = self.workflows.get_published_definition(
                    &binding.department_id,
                    &binding.definition_id,
                    Some(binding.definition_version),
                )?;
                let wf_run_id = workflow_id;
                let (wf_state, result_payload) = if source_unavailable {
                    (
                        "needs_review",
                        serde_json::json!({
                            "incomplete_check": true,
                            "reason": "advisory_source_unavailable",
                            "llm_calls": 0
                        }),
                    )
                } else {
                    (
                        "completed",
                        serde_json::json!({
                            "no_pending_work": true,
                            "llm_calls": 0
                        }),
                    )
                };
                self.workflows.record_noop_workflow_run(
                    &wf_run_id,
                    &def,
                    &requester_id,
                    &args,
                    wf_state,
                    &result_payload,
                    &self.config.read(),
                )?;
                if let Some(ref key) = schedule_key {
                    self.workflows.update_routine_trigger(
                        &routine.id,
                        key,
                        Some(&wf_run_id),
                        None,
                        wf_state,
                    );
                }
                self.scheduler.update_run_result(&routine.id, None, wf_state);
                self.notify_agent_state_changed(
                    routine.agent_id.as_deref().unwrap_or("*"),
                    &["routines", "workflows"],
                );
                return Ok(wf_run_id);
            }

            let run_obj = crate::workflow_host::execute_published_workflow(
                &state,
                &binding.department_id,
                &binding.definition_id,
                Some(binding.definition_version),
                &requester_id,
                args,
                Some(workflow_id),
            )
            .await?;
            let wf_run_id = run_obj["workflow_run_id"]
                .as_str()
                .unwrap_or("wfr_unknown")
                .to_string();
            let wf_state = run_obj["state"].as_str().unwrap_or("failed").to_string();
            if let Some(ref key) = schedule_key {
                self.workflows.update_routine_trigger(
                    &routine.id,
                    key,
                    Some(&wf_run_id),
                    None,
                    &wf_state,
                );
            }
            self.scheduler.update_run_result(&routine.id, None, &wf_state);
            self.notify_agent_state_changed(
                routine.agent_id.as_deref().unwrap_or("*"),
                &["routines", "workflows"],
            );
            return Ok(wf_run_id);
        }

        let prompt_preview = prompt_override.as_deref().unwrap_or(&routine.prompt);
        if ea_scheduler::is_rhai_workflow_prompt(prompt_preview) {
            anyhow::bail!("unapproved_rhai_script: bind routine to a published workflow definition");
        }
        let title = format!("Routine Runner · {} ({trigger_source})", routine.name);
        let is_department_agent = routine
            .agent_id
            .as_deref()
            .and_then(|id| self.departments.department_of(id).ok().flatten())
            .is_some();
        let meta = self
            .create_session_for_agent_with_prefix(
                Some(title),
                (!is_department_agent).then(|| routine.cwd.clone()),
                if is_department_agent {
                    (routine.mode == AgentMode::Plan).then_some(AgentMode::Plan)
                } else {
                    Some(routine.mode)
                },
                None,
                None,
                routine.agent_id.clone(),
                routine.created_by.clone(),
                None,
                Some("rtw_"),
                None,
            )
            .await?;

        let prompt = prompt_override.unwrap_or_else(|| routine.prompt.clone());
        if let Some(key) = &schedule_key {
            self.workflows.update_routine_trigger(
                &routine.id,
                key,
                None,
                Some(&meta.session_id),
                "claimed",
            );
        }
        let routine_request_key = format!("rtn_{}_{}", routine.id, Uuid::new_v4().simple());
        if let Some(handle) = self.sessions.get(&meta.session_id).map(|h| h.clone()) {
            // Subscribe before submitting so a fast mock/real turn cannot finish before we watch.
            let mut rx = handle.subscribe();
            let submission = Submission {
                id: format!("rtn_sub_{}", Uuid::new_v4()),
                session_id: meta.session_id.clone(),
                op: Op::UserTurn {
                    prompt,
                    author: None,
                    mentioned_agent_ids: Vec::new(),
                    reply_to_seq: None,
                    attachments: Vec::new(),
                    client_turn_id: Some(routine_request_key.clone()),
                    display_text: None,
                    initiator: Some("routine".into()),
                    delivery_mode: None,
                    in_reply_to_message_id: None,
                    client_stream_id: None,
                    client_seq: None,
                    pending_attachments: Vec::new(),
                },
            };

            let state = self.self_weak.upgrade().ok_or_else(|| anyhow::anyhow!("Gateway stopped"))?;
            let mut routine_caller_id = meta.caller_id.clone();
            let coordinated = if let Some(agent) = meta.agent_id.as_deref().and_then(|id| self.agent_store.get(id).ok().flatten()) {
                let caller = self.agent_store.resolve_principal(meta.caller_id.as_deref().unwrap_or(&agent.owner_id));
                routine_caller_id = Some(caller.id.clone());
                self.team_bot_queues.submit(&state, &agent, &handle, &caller, submission, None)?;
                agent.kind == AgentKind::TeamBot && meta.source_repo_cwd.is_none()
            } else {
                handle.submit(submission)?;
                false
            };

            let scheduler = self.scheduler.clone();
            let routine_id = routine.id.clone();
            let sid = meta.session_id.clone();
            let state_weak = self.self_weak.clone();
            let routine_clone = routine.clone();
            let is_department_session = meta.department_id.is_some();
            let explicit_notified = handle.explicit_notified_flag();
            tokio::spawn(async move {
                let mut assistant_reply = String::new();
                let watch = async {
                    loop {
                        match rx.recv().await {
                            Ok(ev) => {
                                match &ev.msg {
                                    EventMsg::TurnDequeued { reason, .. } if reason == "cancelled" => {
                                        return "interrupted".to_string();
                                    }
                                    EventMsg::TextDelta { delta, .. } => {
                                        assistant_reply.push_str(delta);
                                    }
                                    EventMsg::TurnCompleted { end, .. } => {
                                        return match end {
                                            TurnEndStatus::Completed => "completed".to_string(),
                                            TurnEndStatus::Interrupted => {
                                                "interrupted".to_string()
                                            }
                                            TurnEndStatus::Failed { error } => {
                                                format!("failed: {error}")
                                            }
                                        };
                                    }
                                    _ => {}
                                }
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                                return "failed: session channel closed".to_string();
                            }
                        }
                    }
                };
                let mut status = if coordinated {
                    watch.await
                } else {
                    tokio::time::timeout(std::time::Duration::from_secs(600), watch)
                        .await.unwrap_or_else(|_| "failed: routine turn timed out".to_string())
                };
                if is_department_session
                    && let Some(state) = state_weak.upgrade()
                    && let Some(caller) = routine_caller_id.as_deref()
                    && let Some(run_id) = state
                        .executions
                        .lookup_by_source(&sid, caller, "routine", &routine_request_key)
                {
                    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
                    loop {
                        let notified = state.executions.settled.notified();
                        if let Some(persisted) = state.executions.run_state_by_id(&run_id)
                            && !matches!(
                                persisted.as_str(),
                                "accepted" | "queued" | "running" | "waiting_approval" | "verifying"
                            )
                        {
                            status = persisted;
                            break;
                        }
                        if tokio::time::Instant::now() >= deadline {
                            break;
                        }
                        tokio::select! {
                            _ = notified => {}
                            _ = tokio::time::sleep_until(deadline) => break,
                        }
                    }
                }
                scheduler.update_run_result(&routine_id, Some(&sid), &status);
                if let Some(state) = state_weak.upgrade() {
                    state.notify_agent_state_changed(
                        routine_clone.agent_id.as_deref().unwrap_or("*"),
                        &["routines", "sessions"],
                    );
                }
                if let Some(state) = state_weak.upgrade()
                    && routine_clone.notify_on_complete
                {
                    deliver_routine_notification(
                        &state,
                        &routine_clone,
                        &sid,
                        &assistant_reply,
                        &status,
                        !explicit_notified.load(std::sync::atomic::Ordering::Relaxed),
                    )
                    .await;
                }
                if let Some(state) = state_weak.upgrade() {
                    cleanup_ephemeral_routine_session(&state, &sid).await;
                }
            });
        }
        Ok(meta.session_id)
    }
}

fn is_ephemeral_or_legacy_routine(meta: &SessionMeta) -> bool {
    meta.session_id.starts_with("rtw_") || meta.title.starts_with("[Routine]")
}

async fn cleanup_ephemeral_routine_session(state: &Arc<GatewayState>, sid: &str) {
    if !sid.starts_with("rtw_") {
        return;
    }
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    if state.executions.retain_session(sid) {
        return;
    }
    state.sessions.remove(sid);
    let _ = state.session_store.delete(sid);
    let _ = std::fs::remove_dir_all(state.data_dir.join("sessions").join(sid));
}

/// Finds the user's durable main chat for an agent, excluding all internal routine sessions.
pub fn resolve_main_chat_session(state: &GatewayState, agent_id: Option<&str>, recipient: &str) -> Option<String> {
    state.session_store
        .list()
        .ok()?
        .into_iter()
        .filter(|s| {
            s.caller_id.as_deref() == Some(recipient)
                && s.parent_session_id.is_none()
                && s.task_id.is_none()
                && !s.session_id.starts_with("gw_")
                && !s.session_id.starts_with("rtw_")
                && !s.title.starts_with("[Routine]")
                && (agent_id.is_none() || s.agent_id.as_deref() == agent_id)
        })
        .max_by_key(|s| s.updated_at_ms)
        .map(|s| s.session_id)
}

/// Dual-channel routine delivery: proactive chat message + durable notification.
async fn deliver_routine_notification(
    state: &Arc<GatewayState>,
    routine: &RoutineRecord,
    _execution_session_id: &str,
    assistant_reply: &str,
    status: &str,
    create_notification: bool,
) {
    let recipient = routine
        .created_by
        .clone()
        .or_else(|| {
            routine
                .agent_id
                .as_deref()
                .and_then(|id| state.agent_store.get(id).ok().flatten())
                .map(|a| a.owner_id)
        })
        .unwrap_or_else(|| "usr_alice".to_string());
    let agent = routine
        .agent_id
        .as_deref()
        .and_then(|id| state.agent_store.get(id).ok().flatten());
    let origin_candidate = routine.origin_session_id.as_deref().filter(|sid| {
        state
            .session_store
            .get(sid)
            .ok()
            .flatten()
            .is_some_and(|meta| !is_ephemeral_or_legacy_routine(&meta))
    });
    let mut target_sid = origin_candidate
        .map(ToString::to_string)
        .or_else(|| {
            resolve_main_chat_session(state, routine.agent_id.as_deref(), &recipient)
        });
    if target_sid.is_none()
        && let Some(agent) = &agent
        && let Ok(meta) = state
            .create_session_for_agent(
                Some(agent.name.clone()),
                Some(routine.cwd.clone()),
                None,
                None,
                None,
                Some(agent.id.clone()),
                Some(recipient.clone()),
                None,
            )
            .await
    {
        target_sid = Some(meta.session_id);
    }
    let clean_reply = assistant_reply.trim();
    let base_body = if clean_reply.is_empty() {
        format!("Routine **{}** finished with status `{}`.", routine.name, status)
    } else {
        clean_reply.chars().take(12_000).collect::<String>()
    };
    let body = if status != "completed" && !clean_reply.is_empty() {
        format!("[{status}] {base_body}")
    } else {
        base_body
    };
    let priority = if status == "completed" {
        NotificationPriority::Info
    } else {
        NotificationPriority::Warning
    };
    if let Some(target) = target_sid.as_deref()
        && let Some(handle) = state.ensure_session_loaded(target).await
    {
        let _ = handle.deliver_proactive_assistant_message(
            &routine.name,
            &body,
            agent
                .as_ref()
                .map(|a| MessageAuthor::Agent {
                    agent_id: a.id.clone(),
                    handle: a.handle.clone(),
                    name: a.name.clone(),
                }),
            None,
        );
    }
    if create_notification {
        let kind = if body.chars().count() <= 400 {
            "reminder"
        } else {
            "routine_report"
        };
        let title = if kind == "reminder" {
            format!("Reminder: {}", routine.name)
        } else {
            format!("Report: {}", routine.name)
        };
        let _ = state.create_user_notification(
            &recipient,
            kind,
            priority,
            &title,
            &body.chars().take(400).collect::<String>(),
            routine.agent_id.as_deref(),
            agent.as_ref().map(|a| a.name.as_str()),
            target_sid.as_deref(),
            None,
            Some(&routine.id),
        );
    }
}

/// Repairs historical Agent-bound sessions that predate caller ownership stamping.
/// These rows would otherwise be visible to every employee as "common" private chats.
fn backfill_legacy_session_owners(session_store: &SessionStore, agent_store: &AgentStore) {
    let Ok(sessions) = session_store.list() else {
        return;
    };
    for mut meta in sessions {
        if meta.session_id.starts_with("gw_")
            || meta.title.starts_with("[Routine]")
            || meta.agent_kind == Some(AgentKind::Group)
            || meta.agent_id.is_none()
            || meta.caller_id.is_some()
        {
            continue;
        }
        let owner_id = meta
            .agent_id
            .as_deref()
            .and_then(|aid| agent_store.get(aid).ok().flatten())
            .map(|agent| agent.owner_id)
            .unwrap_or_else(|| "usr_alice".to_string());
        let display = agent_store.resolve_principal(&owner_id).display_name;
        meta.caller_id = Some(owner_id);
        meta.caller_display_name = Some(display);
        let _ = session_store.upsert(&meta);
    }
}

pub fn build_router(state: Arc<GatewayState>) -> Router {
    Router::new()
        .merge(department_routes::routes())
        .merge(dispatch::routes())
        .merge(workflow_host::routes())
        .merge(rd_pipeline::routes())
        .merge(proactive::routes())
        .merge(artifacts::routes())
        .merge(bot_conversations::routes())
        .merge(project_workspace::routes())
        .merge(workspace_provisioner::routes())
        .merge(knowledge::routes())
        .merge(execution_service::routes())
        .merge(identities::routes())
        .route("/api/capabilities", get(capabilities_handler))
        .route("/api/health", get(health_handler))
        .route("/api/readiness", get(admin_routes::get_readiness))
        .route("/api/admin/drain", post(admin_routes::post_admin_drain))
        .route("/ws/user", get(notification_routes::user_ws_handler))
        .route(
            "/api/notifications",
            get(notification_routes::list_notifications),
        )
        .route(
            "/api/notifications/{id}/read",
            post(notification_routes::mark_read),
        )
        .route(
            "/api/notifications/read-all",
            post(notification_routes::mark_all_read),
        )
        .route(
            "/api/notifications/read",
            axum::routing::delete(notification_routes::clear_read),
        )
        .route(
            "/api/notifications/test",
            post(notification_routes::test_notification),
        )
        .route("/api/auth/login", post(routes_ext::login_handler))
        .route("/api/auth/me", get(routes_ext::auth_me_handler))
        .route(
            "/api/auth/me/profile",
            axum::routing::patch(routes_ext::patch_my_profile),
        )
        .route("/api/auth/me/password", post(routes_ext::change_my_password))
        .route("/api/auth/logout", post(routes_ext::logout_handler))
        .route("/api/config", get(get_config_handler).put(put_config_handler))
        .route("/api/workspaces", get(routes_ext::list_server_workspaces))
        .route(
            "/api/workspaces/files",
            get(routes_ext::search_workspace_files_handler),
        )
        .route(
            "/api/sessions/search",
            get(routes_ext::search_sessions_handler),
        )
        .route(
            "/api/diagnostics/export",
            post(routes_ext::export_diagnostics_archive_handler),
        )
        .route(
            "/api/ecosystem/plugins/scan",
            get(routes_ext::scan_plugin_marketplace_handler),
        )
        .route(
            "/api/principals",
            get(routes_ext::list_principals).post(routes_ext::upsert_principal),
        )
        .route(
            "/api/principals/{id}",
            delete(routes_ext::delete_principal),
        )
        .route(
            "/api/agents",
            get(routes_ext::list_agents).post(routes_ext::create_agent),
        )
        .route("/api/templates", get(templates::list_templates))
        .route(
            "/api/agents/from-template",
            post(templates::create_from_template),
        )
        .route("/api/groups", post(routes_ext::create_group))
        .route(
            "/api/groups/{id}/members",
            put(routes_ext::update_group_members),
        )
        .route(
            "/api/agents/{id}",
            get(routes_ext::get_agent)
                .put(routes_ext::update_agent)
                .patch(routes_ext::update_agent)
                .delete(routes_ext::delete_agent),
        )
        .route("/api/agents/{id}/publish", post(routes_ext::publish_agent))
        .route("/api/agents/{id}/clone", post(routes_ext::clone_agent))
        .route(
            "/api/agents/{id}/tasks",
            get(task_routes::list_task_threads).post(task_routes::create_task_thread),
        )
        .route(
            "/api/agents/{id}/tasks/{task_id}",
            patch(task_routes::patch_task_thread),
        )
        .route("/api/agents/{id}/work", get(task_routes::get_agent_work))
        .route("/api/agents/{id}/queue", get(task_routes::get_team_bot_queue))
        .route("/api/agents/{id}/queue/{queue_id}", delete(task_routes::cancel_team_bot_queue_item))
        .route(
            "/api/agents/{id}/channels",
            get(channel_routes::list_channels),
        )
        .route(
            "/api/agents/{id}/channels/{provider}/connect",
            post(channel_routes::connect_channel),
        )
        .route(
            "/api/agents/{id}/channels/{provider}/approve",
            post(channel_routes::approve_channel),
        )
        .route(
            "/api/agents/{id}/channels/{provider}",
            delete(channel_routes::disconnect_channel),
        )
        .route(
            "/api/channels/{provider}/identities",
            post(channel_routes::link_identity),
        )
        .route(
            "/api/channels/{provider}/{agent_id}/events",
            post(channel_routes::inbound_channel_event),
        )
        .route(
            "/api/agents/{id}/reviews",
            get(review_routes::list_reviews),
        )
        .route(
            "/api/agents/{id}/reviews/{review_id}/resolve",
            post(review_routes::resolve_review),
        )
        .route(
            "/api/agents/{id}/secrets",
            get(routes_ext::list_agent_secrets).post(routes_ext::put_agent_secret),
        )
        .route(
            "/api/agents/{id}/secrets/{name}",
            delete(routes_ext::delete_agent_secret),
        )
        .route(
            "/api/agents/{id}/sessions",
            post(routes_ext::create_agent_session),
        )
        .route(
            "/api/sessions",
            get(list_sessions_handler).post(create_session_handler),
        )
        .route(
            "/api/sessions/{id}",
            patch(routes_ext::rename_session).delete(routes_ext::delete_session),
        )
        .route(
            "/api/sessions/{id}/checkpoints",
            get(list_checkpoints_handler),
        )
        .route(
            "/api/sessions/{id}/worktree-diff",
            get(routes_ext::get_session_worktree_diff),
        )
        .route(
            "/api/sessions/{id}/worktree-apply",
            post(routes_ext::apply_session_worktree),
        )
        .route(
            "/api/repos/active-claims",
            get(routes_ext::list_repo_active_claims),
        )
        .route(
            "/api/sessions/{id}/attachments",
            get(attachments::list_session_attachments).post(attachments::upload_session_attachment),
        )
        .route(
            "/api/sessions/{id}/attachments/{attachment_id}",
            get(attachments::download_session_attachment)
                .delete(attachments::delete_session_attachment),
        )
        .route(
            "/api/sessions/{id}/attachments/{attachment_id}/preview",
            get(attachments::preview_session_attachment),
        )
        .route("/api/sessions/{id}/attachments/{attachment_id}/office-preview", get(attachments::office_preview))
        .route("/api/sessions/{id}/attachments/{attachment_id}/download", get(attachments::download_session_attachment))
        .route("/api/office/ppt-templates", get(office_routes::list_templates).post(office_routes::upload_template))
        .route("/api/office/ppt-templates/{id}", axum::routing::delete(office_routes::delete_template))
        .route("/api/sessions/{id}/submit", post(routes_ext::submit_session_op))
        .route("/api/sessions/{id}/inputs/{message_id}", get(routes_ext::get_session_input_status))
        .route("/api/sessions/{id}/inputs/{message_id}/attachments/{attachment_id}/ready", post(routes_ext::mark_session_input_attachment_ready))
        .route(
            "/api/sessions/{id}/group-turns/{agent_id}/cancel",
            post(group_routes::cancel_group_member_turn),
        )
        .route(
            "/api/sessions/{id}/artifacts",
            get(group_routes::list_session_artifacts),
        )
        .route(
            "/api/sessions/{id}/artifacts/content",
            get(group_routes::read_session_artifact),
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
        .route("/api/mcp/presets", get(connector_routes::list_mcp_presets))
        .route("/api/mcp/runtimes", get(connector_routes::check_mcp_runtimes))
        .route("/api/mcp/parse-snippet", post(connector_routes::parse_mcp_snippet))
        .route("/api/agents/{id}/connectors",
            get(connector_routes::list_agent_connectors).post(connector_routes::upsert_agent_connector))
        .route("/api/agents/{id}/connectors/{cid}", delete(connector_routes::delete_agent_connector))
        .route("/api/agents/{id}/connectors/{cid}/test", post(connector_routes::test_agent_connector))
        .route("/api/agents/{id}/connectors/outlook/device-code", post(connector_routes::start_outlook_device_code))
        .route("/api/agents/{id}/connectors/outlook/device-poll", post(connector_routes::poll_outlook_device_code))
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
            "/api/mcp/servers/{id}/doctor",
            post(routes_ext::doctor_mcp_server),
        )
        .route(
            "/api/mcp/servers/{id}/oauth",
            get(routes_ext::oauth_mcp_server),
        )
        .route(
            "/api/sessions/{id}/pty/{pty_id}/ws",
            get(routes_ext::pty_ws_handler),
        )
        .route(
            "/api/memories",
            get(routes_ext::list_memories).post(routes_ext::upsert_memory),
        )
        .route("/api/memories/import", post(memory_routes::import_memory))
        .route(
            "/api/memories/promote-batch",
            post(memory_routes::promote_batch),
        )
        .route(
            "/api/agents/{id}/memory-isolation",
            post(memory_routes::memory_isolation),
        )
        .route(
            "/api/agents/{id}/memory-summary",
            get(memory_routes::memory_summary),
        )
        .route(
            "/api/agents/{id}/memory-folder",
            get(memory_routes::memory_folder),
        )
        .route("/api/agents/{id}/dream", post(memory_routes::dream))
        .route("/api/admin/users/bulk-import", post(admin_routes::bulk_import_users))
        .route("/api/admin/overview", get(admin_routes::get_admin_overview))
        .route("/api/admin/ops/overview", get(admin_routes::get_admin_ops_overview))
        .route(
            "/api/admin/users/{id}/role",
            axum::routing::patch(admin_routes::patch_user_role),
        )
        .route(
            "/api/admin/users/{id}/assignments",
            put(admin_routes::put_user_assignments),
        )
        .route(
            "/api/agents/{id}/owner",
            post(admin_routes::transfer_agent_owner),
        )
        .route(
            "/api/agents/{id}/soul-doc",
            get(soul_memory_docs::get_soul_doc).put(soul_memory_docs::put_soul_doc),
        )
        .route(
            "/api/agents/{id}/memory-doc",
            get(soul_memory_docs::get_memory_doc).put(soul_memory_docs::put_memory_doc),
        )
        .route(
            "/api/agents/{id}/docs/memory",
            get(soul_memory_docs::get_memory_doc).put(soul_memory_docs::put_memory_doc),
        )
        .route(
            "/api/agents/{id}/docs/memory/import",
            post(memory_routes::import_personal_memory_doc),
        )
        .route("/api/memories/{id}", delete(routes_ext::delete_memory))
        .route(
            "/api/memories/{id}/promote",
            post(routes_ext::promote_memory),
        )
        .route(
            "/api/skills",
            get(routes_ext::list_skills).post(routes_ext::save_skill),
        )
        .route("/api/skills/import/preview", post(routes_ext::preview_skill))
        .route("/api/skills/{name}", delete(routes_ext::delete_skill))
        .route("/api/skills/{name}/revoke", post(routes_ext::revoke_skill))
        .route("/api/skills/{name}/restore", post(routes_ext::restore_skill))
        .merge(tool_profiles::routes())
        .merge(desktop_policy::routes())
        .merge(desktop_routes::routes())
        .route(
            "/api/hooks",
            get(routes_ext::list_hooks).post(routes_ext::create_hook),
        )
        .route("/api/hooks/{id}", delete(routes_ext::delete_hook))
        .route("/ws", get(ws_handler))
        .layer(axum::middleware::from_fn_with_state(state.clone(), authz::employee_boundary))
        .layer(axum::extract::DefaultBodyLimit::max(72 * 1024 * 1024))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

fn same_endpoint(a: &ProviderConfig, b: &ProviderConfig) -> bool {
    a.kind == b.kind && a.base_url.trim_end_matches('/') == b.base_url.trim_end_matches('/')
}

fn inherit_endpoint_key(provider: &mut ProviderConfig, previous: &ProviderConfig) {
    if provider.api_key.as_deref().is_none_or(|key| {
        key.trim().is_empty() || key.contains("...") || key == "***"
            || Some(key) == previous.api_key.as_deref()
    }) {
        provider.api_key = if same_endpoint(provider, previous) {
            previous.api_key.clone()
        } else {
            None
        };
    }
}

pub(crate) fn validate_policy(cfg: &DaemonConfig) -> anyhow::Result<()> {
    anyhow::ensure!((1..=2).contains(&cfg.browser.slots), "Invalid browser slot limit");
    anyhow::ensure!(!cfg.desktop.enabled || (ea_computer::pilot::compiled() && !cfg.desktop.host_pool.trim().is_empty()), "Native input requires signed pilot admission");
    anyhow::ensure!(!cfg.browser.enabled || !cfg.desktop.host_pool.trim().is_empty(), "Missing browser host");
    let limits = &cfg.inference;
    anyhow::ensure!(
        (1..=4).contains(&limits.max_task_segments) && limits.max_in_flight > 0
            && limits.max_pending > 0
            && limits.max_heavy_tasks_per_user > 0
            && limits.task_context_tokens > limits.task_output_tokens
            && limits.task_output_tokens > 0
            && limits.interactive_context_tokens > limits.interactive_output_tokens
            && limits.interactive_output_tokens > 0,
        "Invalid inference pool or token limits"
    );
    let e = &cfg.enterprise;
    anyhow::ensure!(
        !e.cloud_fallback_enabled
            && e.team_bot_enabled
            && e.group_chat_enabled
            && e.group_boro_enabled
            && (e.personal_agent_enabled
                || (!e.personal_routines_enabled && !e.personal_connectors_enabled)),
        "Enterprise policies require department isolation and production authorization. Upgrade daemon before enabling."
    );
    if e.mode == ea_protocol::DeploymentMode::Enterprise {
        anyhow::ensure!(
            cfg.security == ea_protocol::SecurityPreset::StrictAsk,
            "Enterprise mode requires security = \"strict_ask\"."
        );
        let url = cfg.provider.base_url.trim();
        let is_loopback = url.starts_with("http://127.0.0.1")
            || url.starts_with("http://localhost")
            || url.starts_with("http://[::1]");
        if cfg.provider.kind != ea_protocol::ProviderKind::Mock && !is_loopback {
            anyhow::ensure!(
                url.starts_with("https://") && !url.contains('@'),
                "Enterprise mode requires credential-free HTTPS provider endpoints."
            );
        }
    }
    if let Some(preset) = &cfg.inference.mac_studio_preset {
        anyhow::ensure!(
            preset.kind == ea_protocol::ProviderKind::OpenAiCompat
                && preset.api_key.is_none()
                && !preset.base_url.contains('@')
                && !preset.base_url.contains('?')
                && !preset.model.trim().is_empty()
                && preset.context_window >= 4096
                && preset.max_output_tokens >= 256
                && u64::from(preset.max_output_tokens) <= preset.context_window,
            "Invalid Mac Studio preset. Use a credential-free compatible endpoint and explicit model limits."
        );
    }
    Ok(())
}

pub(crate) fn validate_enterprise_runtime(
    cfg: &DaemonConfig,
    auth_token: Option<&str>,
    shell_sandbox: &str,
) -> anyhow::Result<()> {
    if cfg.enterprise.mode == ea_protocol::DeploymentMode::Enterprise {
        anyhow::ensure!(
            auth_token.is_some_and(|t| !t.trim().is_empty()),
            "Enterprise policies require department isolation and production authorization token before enabling."
        );
        let capability = ea_sandbox::SandboxCapability::from_status(shell_sandbox);
        anyhow::ensure!(
            capability.is_enforced(),
            "Enterprise mode requires active shell sandbox isolation (got `{shell_sandbox}`)."
        );
    }
    Ok(())
}

async fn health_handler(State(state): State<Arc<GatewayState>>, headers: HeaderMap) -> Json<serde_json::Value> {
    let mut health = serde_json::json!({
        "status": "ok", "version": env!("CARGO_PKG_VERSION"), "auth_required": state.auth_token.is_some()
    });
    if state.auth_token.is_some() && state.is_authorized(&headers, None) {
        health["active_sessions"] = state.sessions.len().into();
        health["pid"] = std::process::id().into();
        health["binary_mtime_ms"] = state.binary_mtime_ms.into();
        health["shell_sandbox"] = state.shell_sandbox.into();
    }
    Json(health)
}

async fn capabilities_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) || headers.get("x-ea-session-token").and_then(|v| v.to_str().ok()).is_none_or(|s| s.trim().is_empty()) {
        return Err((StatusCode::UNAUTHORIZED, "Employee sign-in is required".into()));
    }
    let caller = routes_ext::resolve_caller_principal(&state, &headers)?;
    let cfg = state.config.read();
    let departments=state.departments.list(&caller,None).map_err(|e|(StatusCode::INTERNAL_SERVER_ERROR,e.to_string()))?;
    let primary_leader=departments.iter().find(|d|d.status=="active" && d.members.iter().any(|m|
        m.principal_id==caller.id && m.status=="active" && m.is_primary))
        .and_then(|d|d.leader_agent_id.as_deref())
        .filter(|id|state.agent_store.get(id).ok().flatten().is_some_and(|a|a.is_visible_to_principal(&caller)));
    let minimum = match cfg.enterprise.mode {
        ea_protocol::DeploymentMode::Legacy => 1,
        ea_protocol::DeploymentMode::Enterprise => 2,
    };
    let version = headers.get("x-ea-protocol-version")
        .map(|v| v.to_str().ok().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0)).unwrap_or(1);
    if version < minimum {
        return Err((StatusCode::UPGRADE_REQUIRED, "client_upgrade_required".into()));
    }
    Ok(Json(serde_json::json!({
        "protocol_version": 2, "minimum_client_version": minimum,
        "negotiated_version": version.min(2),
        "continuous_chat_v1": true,
        "protocol_features": ["continuous_chat_v1", "desktop_v1", "task_progress_v1", "memory_isolation_v1", "bot_message_requests_v2", "bot_delivery_projection_v1", "collab_work_v1", "collab_policy_revision_v1"],
        "capabilities": state.agent_store.compute_capabilities(&caller),
        "features": cfg.enterprise,
        "primary_leader_agent_id":primary_leader,
        "visible_departments": (!caller.department.is_empty()).then_some(&caller.department).into_iter().collect::<Vec<_>>(),
        "default_entry": if cfg.enterprise.personal_agent_enabled { "personal" } else { "team" }
    })))
}

async fn get_config_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let caller = routes_ext::resolve_caller_principal(&state, &headers)?;
    let mut cfg = state.config.read().clone();
    if !caller.system_role.can_configure_system() {
        return Ok(Json(serde_json::json!({
            "provider": { "kind": cfg.provider.kind, "model": cfg.provider.model,
                "base_url": "", "context_window": cfg.provider.context_window,
                "max_output_tokens": cfg.provider.max_output_tokens },
            "security": cfg.security, "allowed_egress_hosts": [], "allow_private_egress_ips": false
        })));
    }
    cfg.provider = cfg.provider.redacted();
    Ok(Json(serde_json::json!(cfg)))
}

async fn put_config_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<DaemonConfig>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = routes_ext::resolve_caller_principal(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required to modify daemon or model configuration".to_string(),
        ));
    }

    let mut current = state.config.write();
    let mut body = body;
    let old = serde_json::json!(&*current);
    for field in ["workspace_roots", "enterprise", "inference", "desktop", "browser"] {
        if let Some(update) = body.get_mut(field) {
            if let (Some(dst), Some(src)) = (update.as_object_mut(), old[field].as_object()) {
                for (key, value) in src {
                    dst.entry(key).or_insert_with(|| value.clone());
                }
            }
        } else if let Some(obj) = body.as_object_mut() {
            obj.insert(field.to_owned(), old[field].clone());
        }
    }
    let mut incoming: DaemonConfig = serde_json::from_value(body)
        .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid daemon config: {e}")))?;
    validate_policy(&incoming).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    if incoming.enterprise!=current.enterprise{
        return Err((StatusCode::CONFLICT,"enterprise_policy_requires_restart".into()))
    }
    inherit_endpoint_key(&mut incoming.provider, &current.provider);

    save_config(&state.data_dir, &incoming)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.inference_scheduler.configure(incoming.inference.clone());
    *current = incoming.clone();

    // Propagate updated default provider/security to live sessions if desired?
    // Sessions retain their own provider unless configured via Op::ConfigureSession.
    let mut redacted = incoming;
    redacted.provider = redacted.provider.redacted();
    Ok(Json(redacted))
}

#[derive(Deserialize)]
struct CreateSessionRequest {
    project_id: Option<String>,
    title: Option<String>,
    #[serde(default)]
    cwd: Option<PathBuf>,
    mode: Option<AgentMode>,
    provider: Option<ProviderConfig>,
    security: Option<SecurityPreset>,
    agent_id: Option<String>,
    use_worktree: Option<bool>,
}

#[derive(Deserialize)]
struct SessionListQuery {
    agent_id: Option<String>,
}

async fn list_sessions_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<SessionListQuery>,
) -> Result<Json<Vec<SessionMeta>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = routes_ext::resolve_caller_principal(&state, &headers)?;
    let mut list = state
        .session_store
        .list()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if !state.is_open_legacy_request(&headers) {
        list.retain(|meta| state.can_read_session(&caller, meta));
    }
    list.retain(|meta| {
        !meta.session_id.starts_with("rtw_")
            && !meta.session_id.starts_with("bcw_")
            && !meta.title.starts_with("[Routine]")
    });
    if let Some(aid) = q.agent_id.as_deref().filter(|s| !s.is_empty()) {
        list.retain(|s| s.agent_id.as_deref() == Some(aid));
    }
    for meta in &mut list {
        meta.provider = meta.provider.redacted();
    }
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
    let caller = routes_ext::resolve_caller_principal(&state, &headers)?;
    let meta = state
        .create_session_for_agent_with_prefix(
            req.title,
            req.cwd,
            req.mode,
            req.provider,
            req.security,
            req.agent_id,
            Some(caller.id),
            req.use_worktree,
            None,
            req.project_id,
        )
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(meta))
}

async fn list_checkpoints_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<Vec<CheckpointRecord>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = routes_ext::resolve_caller_principal(&state, &headers)?;
    let Some(handle) = state.ensure_session_loaded(&id).await else {
        return Err((StatusCode::NOT_FOUND, "session not found".to_string()));
    };
    if !state.is_open_legacy_request(&headers)
        && !state.can_read_session(&caller, &handle.meta.lock().clone())
    {
        return Err((StatusCode::FORBIDDEN, "access denied to session".to_string()));
    }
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
    if state.departments.has_jobs() {
        let caller = authz::signed(&state, &headers).map_err(|e| e.0)?;
        if !caller.system_role.can_configure_system() {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    let rows = state
        .audit_store
        .list_recent(q.session_id.as_deref(), q.limit.unwrap_or(100).min(500))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
struct WsQuery {
    session_id: String,
    #[serde(default)]
    after_seq: u64,
    token: Option<String>,
    principal_id: Option<String>,
    session_token: Option<String>,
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
    let has_explicit_query_identity = q.session_token.is_some() || q.principal_id.is_some();
    let Some((principal, session_token)) = crate::authz::socket_identity(
        &state, &headers, q.session_token.as_deref(), q.principal_id,
    ) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let caller_id = principal.id.clone();
    let legacy_open = state.is_open_legacy_request(&headers) && !has_explicit_query_identity;
    if !legacy_open && !state.sessions.contains_key(&q.session_id) {
        let Ok(Some(meta)) = state.session_store.get(&q.session_id) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        if !state.can_read_session(&principal, &meta) {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let Some(handle) = state.ensure_session_loaded(&q.session_id).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !legacy_open && !state.can_read_session(&principal, &handle.meta.lock().clone()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let after_seq = q.after_seq;
    ws.on_upgrade(move |socket| handle_ws_connection(socket, state, handle, after_seq, caller_id, session_token))
}

async fn handle_ws_connection(
    socket: WebSocket,
    state: Arc<GatewayState>,
    handle: SessionHandle,
    after_seq: u64,
    caller_id: String,
    session_token: Option<String>,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let has_login = session_token.is_some();
    let mut auth_rx = state.user_push_tx.subscribe();
    let can_stream = || {
        session_token.as_deref().map_or_else(
            || !state.mcp_hub.has_private_history() && !state.departments.has_jobs(),
            |token| state.agent_store.is_auth_session_active(token, &caller_id)
                && state.can_read_session(&state.agent_store.resolve_principal(&caller_id), &handle.meta.lock().clone()),
        )
    };
    if !can_stream() { return; }

    // Subscribe BEFORE reading rollout.jsonl so no event falls in the gap.
    let mut live_rx = handle.subscribe();
    let replay = read_rollout_events_after(handle.rollout_path(), after_seq);

    let mut last_sent_seq = after_seq;
    for ev in replay {
        if !can_stream() { return; }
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
        if !can_stream() { return; }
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

    let mut global_rx = state.global_events_tx.subscribe();
    let (direct_tx, mut direct_rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
    let hub = state.mcp_hub.clone();
    let event_state = state.clone();
    let event_caller = caller_id.clone();
    let event_token = session_token.clone();
    let event_handle = handle.clone();
    let mut send_task = tokio::spawn(async move {
        let allowed = || event_token.as_deref().map_or_else(|| !event_state.departments.has_jobs(), |token| {
            event_state.agent_store.is_auth_session_active(token, &event_caller)
                && event_state.can_read_session(
                    &event_state.agent_store.resolve_principal(&event_caller),
                    &event_handle.meta.lock().clone(),
                )
        });
        let mut refresh = tokio::time::interval(std::time::Duration::from_secs(15));
        loop {
            tokio::select! {
                _ = refresh.tick(), if has_login => {
                    if !allowed() { break; }
                }
                auth = auth_rx.recv(), if has_login => {
                    let check = matches!(&auth,
                        Ok((target, UserPushEvent::PermissionsUpdated { .. }))
                            if target == &event_caller || target == "*");
                    if (check || matches!(auth, Err(tokio::sync::broadcast::error::RecvError::Lagged(_))))
                        && !allowed()
                    {
                        let _ = ws_tx.send(Message::Close(None)).await;
                        break;
                    }
                }
                Some(ev) = direct_rx.recv() => {
                    if let Ok(txt) = serde_json::to_string(&ev)
                        && ws_tx.send(Message::Text(txt.into())).await.is_err()
                    {
                        break;
                    }
                }
                live = live_rx.recv() => {
                    match live {
                        Ok(ev) => {
                            if (!has_login && hub.has_private_history()) || !allowed() { break; }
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
                global = global_rx.recv() => {
                    if (!has_login && hub.has_private_history()) || !allowed() { break; }
                    match global {
                        Ok(ev) => {
                            if let EventMsg::AgentStateChanged { agent_id, families, .. } = &ev.msg
                                && families.iter().any(|family| matches!(family.as_str(), "connectors" | "work" | "queue" | "agentCatalog"))
                                && !event_state.can_receive_agent_work_change(&event_caller, agent_id)
                            {
                                continue;
                            }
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
            }
        }
    });

    loop {
        let incoming = tokio::select! {
            msg = ws_rx.next() => msg,
            _ = &mut send_task => return,
        };
        let Some(Ok(msg)) = incoming else { break };
        if !can_stream() { break; }
        match msg {
            Message::Text(text) => {
                if let Ok(sub) = serde_json::from_str::<Submission>(&text) {
                    let sid_copy = sub.session_id.clone();
                    match state.submit_with_rbac_receipt_async(&handle, &caller_id, sub).await {
                        Ok(receipt) => {
                            if let Some(ev_msg) = receipt.duplicate_event {
                                let seq = handle.meta.lock().last_seq;
                                let _ = direct_tx.send(Event {
                                    seq,
                                    timestamp_ms: now_ms(),
                                    session_id: sid_copy,
                                    turn_id: None,
                                    msg: ev_msg,
                                });
                            }
                        }
                        Err(rej) => {
                            if let Some(client_turn_id) = rej.client_turn_id {
                                let (seq, session_id) = {
                                    let meta = handle.meta.lock();
                                    (meta.last_seq, meta.session_id.clone())
                                };
                                let _ = direct_tx.send(Event {
                                    seq,
                                    timestamp_ms: now_ms(),
                                    session_id: sid_copy,
                                    turn_id: None,
                                    msg: EventMsg::InputRejected {
                                        client_turn_id,
                                        session_id,
                                        reason_code: rej.reason_code,
                                        message: rej.message,
                                    },
                                });
                            } else {
                                handle.emit_error(rej.message);
                            }
                        }
                    }
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    send_task.abort();
}

fn sanitize_workspace_component(value: &str) -> String {
    let sanitized: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = sanitized.trim_matches('_');
    if trimmed.is_empty() {
        "anonymous".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

fn load_or_init_config(data_dir: &Path) -> anyhow::Result<DaemonConfig> {
    let cfg_path = data_dir.join("config.toml");
    if cfg_path.is_file() {
        let raw = std::fs::read_to_string(&cfg_path)?;
        let mut parsed: DaemonConfig = toml::from_str(&raw)?;
        if !raw.parse::<toml::Table>()?.contains_key("enterprise") {
            tracing::warn!("Legacy configuration detected. Review enterprise policies before migration.");
        }
        if parsed.provider.api_key.is_none()
            && parsed.provider.base_url.trim_end_matches('/') == "https://api.deepseek.com/v1"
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
                Some(SecurityPreset::StrictAsk),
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
                author: None,
                mentioned_agent_ids: Vec::new(),
                reply_to_seq: None,
                attachments: Vec::new(),
                client_turn_id: None,
                display_text: None,
                initiator: None,
                delivery_mode: None,
                in_reply_to_message_id: None,
                client_stream_id: None,
                client_seq: None,
                pending_attachments: Vec::new(),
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

    #[tokio::test]
    async fn dual_agent_archetypes_rbac_secrets_and_memory_promotion_e2e() {
        let data = tempfile::tempdir().unwrap();
        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        let app = build_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        // Owner Alice sees Personal @muse AND published Team Bots
        let alice_agents: Vec<AgentProfile> = client
            .get(format!("http://{addr}/api/agents"))
            .header("X-EA-Principal", "usr_alice")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(alice_agents.iter().any(|a| a.id == "agt_personal_muse" && a.kind == AgentKind::Personal));
        assert!(alice_agents.iter().any(|a| a.id == "agt_team_secops" && a.kind == AgentKind::TeamBot));

        // Collaborator Bob sees shared Team Bots, NOT Alice's private Personal bot
        let bob_agents: Vec<AgentProfile> = client
            .get(format!("http://{addr}/api/agents"))
            .header("X-EA-Principal", "usr_bob")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!bob_agents.iter().any(|a| a.id == "agt_personal_muse"));
        assert!(bob_agents.iter().any(|a| a.id == "agt_team_secops"));

        // Collaborator Bob cannot modify @secops blueprint or bot secrets (403 Forbidden)
        let bob_edit = client
            .put(format!("http://{addr}/api/agents/agt_team_secops"))
            .header("X-EA-Principal", "usr_bob")
            .json(&serde_json::json!({ "description": "Hijacked" }))
            .send()
            .await
            .unwrap();
        assert_eq!(bob_edit.status(), StatusCode::FORBIDDEN);

        let bob_secret = client
            .post(format!("http://{addr}/api/agents/agt_team_secops/secrets"))
            .header("X-EA-Principal", "usr_bob")
            .json(&serde_json::json!({
                "name": "NPM_TOKEN",
                "target_host": "registry.npmjs.org",
                "header_name": "Authorization",
                "value": "Bearer npm_secret_999"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bob_secret.status(), StatusCode::FORBIDDEN);

        // Owner Alice writes a Bot Secret and list returns redacted preview only
        let alice_secret = client
            .post(format!("http://{addr}/api/agents/agt_team_secops/secrets"))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({
                "name": "NPM_TOKEN",
                "description": "Private npm publish token",
                "target_host": "registry.npmjs.org",
                "header_name": "Authorization",
                "value": "Bearer npm_secret_value_9988"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(alice_secret.status(), StatusCode::OK);
        let secrets_list: Vec<ea_protocol::BotSecretView> = client
            .get(format!("http://{addr}/api/agents/agt_team_secops/secrets"))
            .header("X-EA-Principal", "usr_bob")
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let npm = secrets_list.iter().find(|s| s.name == "NPM_TOKEN").unwrap();
        assert!(!npm.redacted_preview.contains("npm_secret_value_9988"));
        assert!(npm.redacted_preview.contains("••••"));

        // Promote a Global/Personal memory into shared @secops Team Bot memory
        let mem_created: ea_protocol::MemoryRecord = client
            .post(format!("http://{addr}/api/memories"))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({
                "scope": "global",
                "key": "patch_policy",
                "content": "Always run full workspace tests after upgrading lockfiles.",
                "tags": ["secops"]
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let promoted: ea_protocol::MemoryRecord = client
            .post(format!("http://{addr}/api/memories/{}/promote", mem_created.id))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({ "agent_id": "agt_team_secops" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(promoted.scope, ea_protocol::MemoryScope::Agent);
        assert_eq!(promoted.agent_id.as_deref(), Some("agt_team_secops"));
    }

    #[tokio::test]
    async fn team_bot_isolated_worktree_concurrency_and_oss_vuln_patching_e2e() {
        let data = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        assert!(
            std::process::Command::new("git")
                .current_dir(repo.path())
                .arg("init")
                .output()
                .unwrap()
                .status
                .success()
        );
        std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["config", "user.email", "ci@ea.local"])
            .output()
            .unwrap();
        std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["config", "user.name", "EA CI"])
            .output()
            .unwrap();

        let pkg_json = r#"{
  "name": "vuln-demo",
  "version": "1.0.0",
  "dependencies": {
    "lodash": "^4.17.15"
  }
}"#;
        std::fs::write(repo.path().join("package.json"), pkg_json).unwrap();
        std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["add", "package.json"])
            .output()
            .unwrap();
        std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["commit", "-m", "initial commit"])
            .output()
            .unwrap();

        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        {
            let mut cfg = state.config.write();
            cfg.provider = ProviderConfig::mock_default();
        }
        let app = build_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        // Two teammates launch @secops concurrently against the same repo -> two isolated worktrees!
        let sess_alice: SessionMeta = client
            .post(format!("http://{addr}/api/agents/agt_team_secops/sessions"))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({ "cwd": repo.path(), "use_worktree": true }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let sess_bob: SessionMeta = client
            .post(format!("http://{addr}/api/agents/agt_team_secops/sessions"))
            .header("X-EA-Principal", "usr_bob")
            .json(&serde_json::json!({ "cwd": repo.path(), "use_worktree": true }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let canon_repo = dunce::canonicalize(repo.path()).unwrap();
        assert_ne!(sess_alice.cwd, sess_bob.cwd);
        assert_ne!(sess_alice.cwd, canon_repo);
        assert_ne!(sess_bob.cwd, canon_repo);
        assert_eq!(sess_alice.source_repo_cwd.as_deref(), Some(canon_repo.as_path()));

        // Run OSS vulnerability scan & upgrade in Alice's isolated worktree
        let ws_url = format!(
            "ws://{addr}/ws?session_id={}&after_seq=0&principal_id=usr_alice",
            sess_alice.session_id
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "sub_vuln".into(),
                    session_id: sess_alice.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "Scan for OSS vulnerability CVEs and upgrade package.json".into(),
                        author: None,
                        mentioned_agent_ids: Vec::new(),
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        let mut patched = false;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(6), socket.next()).await
        {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                if let EventMsg::FileDiffApplied { path, .. } = &ev.msg
                    && path == "package.json"
                {
                    patched = true;
                }
                if matches!(ev.msg, EventMsg::TurnCompleted { .. }) {
                    break;
                }
            }
        }
        assert!(patched, "@secops must patch vulnerable lodash inside isolated worktree");

        // Isolated worktree has the fix, while the original repo checkout remains clean!
        let wt_pkg = std::fs::read_to_string(sess_alice.cwd.join("package.json")).unwrap();
        let orig_pkg = std::fs::read_to_string(canon_repo.join("package.json")).unwrap();
        assert!(wt_pkg.contains("4.17.21"));
        assert!(orig_pkg.contains("4.17.15"));

        // Worktree diff API surfaces the change
        let diff_resp: serde_json::Value = client
            .get(format!("http://{addr}/api/sessions/{}/worktree-diff", sess_alice.session_id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(diff_resp["isolated"], true);
        assert!(diff_resp["diff"].as_str().unwrap().contains("4.17.21"));
    }

    #[tokio::test]
    async fn team_bot_approval_escalation_blocks_collaborator_until_approver_signs_off() {
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("README.md"), "Escalation Test\n").unwrap();

        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        {
            let mut cfg = state.config.write();
            cfg.provider = ProviderConfig::mock_default();
        }
        let app = build_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        // Bob starts a Team Bot session on @secops with StrictAsk so approval escalation is exercised
        let sess: SessionMeta = client
            .post(format!("http://{addr}/api/agents/agt_team_secops/sessions"))
            .header("X-EA-Principal", "usr_bob")
            .json(&serde_json::json!({
                "cwd": ws.path(),
                "use_worktree": false,
                "security": "strict_ask"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let ws_url = format!(
            "ws://{addr}/ws?session_id={}&after_seq=0&principal_id=usr_bob",
            sess.session_id
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "sub_esc".into(),
                    session_id: sess.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "Create demo file and run shell check".into(),
                        author: None,
                        mentioned_agent_ids: Vec::new(),
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        let mut finished = false;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(6), socket.next()).await
        {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                match &ev.msg {
                    EventMsg::ApprovalRequired { approval_id, .. } => {
                        // Bob (Collaborator) tries to approve -> must get 403 Forbidden!
                        let bob_apr = client
                            .post(format!("http://{addr}/api/sessions/{}/submit", sess.session_id))
                            .header("X-EA-Principal", "usr_bob")
                            .json(&Submission {
                                id: "bob_try".into(),
                                session_id: sess.session_id.clone(),
                                op: Op::ApprovalDecision {
                                    approval_id: approval_id.clone(),
                                    decision: DecisionKind::ApproveOnce,
                                },
                            })
                            .send()
                            .await
                            .unwrap();
                        assert_eq!(bob_apr.status(), StatusCode::FORBIDDEN);

                        // Carol (Manager/Approver) signs off -> 200 OK!
                        let carol_apr = client
                            .post(format!("http://{addr}/api/sessions/{}/submit", sess.session_id))
                            .header("X-EA-Principal", "usr_carol")
                            .json(&Submission {
                                id: "carol_ok".into(),
                                session_id: sess.session_id.clone(),
                                op: Op::ApprovalDecision {
                                    approval_id: approval_id.clone(),
                                    decision: DecisionKind::ApproveOnce,
                                },
                            })
                            .send()
                            .await
                            .unwrap();
                        assert_eq!(carol_apr.status(), StatusCode::OK);
                    }
                    EventMsg::TurnCompleted { .. } => {
                        finished = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        assert!(finished);
    }

    #[tokio::test]
    async fn session_history_persistence_rename_delete_and_principal_crud_e2e() {
        let data = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        assert!(
            std::process::Command::new("git")
                .current_dir(repo.path())
                .arg("init")
                .output()
                .unwrap()
                .status
                .success()
        );
        std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["config", "user.email", "ci@ea.local"])
            .output()
            .unwrap();
        std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["config", "user.name", "EA CI"])
            .output()
            .unwrap();
        std::fs::write(repo.path().join("README.md"), "# Persist Repo\n").unwrap();
        std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["add", "README.md"])
            .output()
            .unwrap();
        std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["commit", "-m", "init"])
            .output()
            .unwrap();

        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        {
            let mut cfg = state.config.write();
            cfg.provider = ProviderConfig::mock_default();
        }
        // Clean seed: no fake placeholder credentials should exist in bot_secrets
        assert!(
            state
                .agent_store
                .list_secrets_redacted("agt_team_secops")
                .unwrap()
                .is_empty()
        );

        let app = build_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        // 1. Principal CRUD
        let created_p: ea_protocol::PrincipalRecord = client
            .post(format!("http://{addr}/api/principals"))
            .json(&serde_json::json!({
                "id": "usr_dave",
                "display_name": "Dave Park",
                "email": "dave@enterprise.local",
                "role_title": "Staff Security Engineer"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(created_p.id, "usr_dave");

        // 2. Spawn worktree session -> run turn -> verify history.json saved on disk
        let sess: SessionMeta = client
            .post(format!("http://{addr}/api/agents/agt_team_secops/sessions"))
            .header("X-EA-Principal", "usr_dave")
            .json(&serde_json::json!({ "cwd": repo.path(), "use_worktree": true }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sess.caller_display_name.as_deref(), Some("Dave Park"));
        assert!(sess.cwd.exists());

        let ws_url = format!(
            "ws://{addr}/ws?session_id={}&after_seq=0&principal_id=usr_dave",
            sess.session_id
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "sub_hist".into(),
                    session_id: sess.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "Plan Mode inspect repository".into(),
                        author: None,
                        mentioned_agent_ids: Vec::new(),
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(5), socket.next()).await
        {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                if matches!(ev.msg, EventMsg::TurnCompleted { .. }) {
                    break;
                }
            }
        }
        drop(socket);

        let hist_path = data
            .path()
            .join("sessions")
            .join(&sess.session_id)
            .join("history.json");
        assert!(hist_path.is_file(), "history.json must persist LLM history");
        let hist_val: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&hist_path).unwrap()).unwrap();
        assert!(hist_val.as_array().unwrap().len() >= 2);

        // 3. Rename session
        let renamed: SessionMeta = client
            .patch(format!("http://{addr}/api/sessions/{}", sess.session_id))
            .json(&serde_json::json!({ "title": "Renamed Sec Audit" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(renamed.title, "Renamed Sec Audit");

        // 4. Delete session -> cleans up DB, session dir, AND isolated worktree!
        let del_resp: serde_json::Value = client
            .delete(format!("http://{addr}/api/sessions/{}", sess.session_id))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(del_resp["deleted"], true);
        assert!(!hist_path.exists());
        assert!(!sess.cwd.exists());

        // 5. Delete custom principal
        let del_p: serde_json::Value = client
            .delete(format!("http://{addr}/api/principals/usr_dave"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(del_p["deleted"], true);
    }

    #[tokio::test]
    async fn bot_router_async_delegation_wakes_sender_and_await_turn_e2e() {
        use ea_core::BotRouter;

        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        {
            let mut cfg = state.config.write();
            cfg.provider = ProviderConfig::mock_default();
        }
        let app = build_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        // Spawn Personal Boro session on Mock provider.
        let sess: SessionMeta = client
            .post(format!("http://{addr}/api/agents/agt_personal_muse/sessions"))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({ "cwd": ws.path() }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let ws_url = format!(
            "ws://{addr}/ws?session_id={}&after_seq=0&principal_id=usr_alice",
            sess.session_id
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "sub_async".into(),
                    session_id: sess.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "[TEST_BOT_ASYNC_DELEGATE] coordinate with @secops".into(),
                        author: None,
                        mentioned_agent_ids: Vec::new(),
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        let mut saw_async_tool = false;
        let mut saw_callback_summary = false;
        let mut observed_delivery_id: Option<String> = None;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            let Ok(Some(Ok(frame))) =
                tokio::time::timeout(std::time::Duration::from_secs(5), socket.next()).await
            else {
                break;
            };
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                match &ev.msg {
                    EventMsg::ToolCallStarted { tool_name, .. } if tool_name == "bot_send_prompt" => {
                        saw_async_tool = true;
                    }
                    EventMsg::ToolOutputDelta { chunk, .. } if chunk.contains("dlv_") => {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(chunk)
                            && let Some(did) = v.get("delivery_id").and_then(|d| d.as_str())
                        {
                            observed_delivery_id = Some(did.to_string());
                        }
                    }
                    EventMsg::TextDelta { delta, .. } => {
                        if delta.contains("Async delegation summary: received reply from @secops") {
                            saw_callback_summary = true;
                        }
                    }
                    EventMsg::TurnCompleted { .. } if saw_callback_summary => break,
                    _ => {}
                }
            }
        }
        assert!(saw_async_tool, "Bot A must call bot_send_prompt(mode=async)");
        assert!(
            saw_callback_summary,
            "Bot A must wake up on <bot_reply> and summarize Bot B completion"
        );

        // `bot_await_turn` resolves the tracked delivery cleanly; also verify offbox transcript tail.
        if let Some(did) = observed_delivery_id {
            let awaited = state.bot_router.await_turn("agt_personal_muse", &did, 5).await.unwrap();
            assert!(awaited.finished);
            assert!(awaited.reply.unwrap_or_default().contains("MOCK_BOT_B_ASYNC_ACK"));
        }
        let tail = state
            .bot_router
            .get_transcript_tail("usr_alice", "secops", 20)
            .await
            .unwrap();
        assert!(!tail.is_empty());
    }

    #[tokio::test]
    async fn bot_router_quota_4_32_circuit_breaker_and_attachments() {
        use ea_core::{
            BotBusyPolicy, BotPromptMode, BotQuotaTracker, BotRouter, BotRouterError,
            BotSendPromptRequest, MAX_ATTEMPT_OUTBOUND, MAX_SENDER_TARGET_IN_FLIGHT,
        };

        let tracker = std::sync::Arc::new(BotQuotaTracker::default());
        let mut leases = Vec::new();
        for i in 0..MAX_SENDER_TARGET_IN_FLIGHT {
            let l = tracker.try_acquire("agt_a", "agt_b", &format!("attempt_{i}")).unwrap();
            leases.push(l);
        }
        let fifth = tracker.try_acquire("agt_a", "agt_b", "attempt_5");
        assert!(matches!(fifth, Err(BotRouterError::QuotaExceeded { limit: 4, .. })));
        leases.pop(); // releases slot
        assert!(tracker.try_acquire("agt_a", "agt_b", "attempt_6").is_ok());

        for _ in 0..MAX_ATTEMPT_OUTBOUND {
            let mut l = tracker.try_acquire("agt_x", "agt_y", "turn_burst").unwrap();
            l.release_now();
        }
        let burst_33 = tracker.try_acquire("agt_x", "agt_y", "turn_burst");
        assert!(matches!(burst_33, Err(BotRouterError::QuotaExceeded { limit: 32, .. })));

        // Attachment count limit (>8 files) and valid copy to target session attachments/
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("note.txt"), "hello bot attachment").unwrap();
        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        {
            let mut cfg = state.config.write();
            cfg.provider = ProviderConfig::mock_default();
        }

        let too_many: Vec<String> = (0..9).map(|_| "note.txt".to_string()).collect();
        let err_res = state
            .bot_router
            .send_prompt(BotSendPromptRequest {
                sender_session_id: "sess_s".into(),
                sender_agent_id: Some("agt_personal_muse".into()),
                sender_attempt_id: "turn_att_err".into(),
                caller_principal_id: "usr_alice".into(),
                sender_workspace_cwd: ws.path().to_path_buf(),
                target_agent: "secops".into(),
                prompt: "Say MOCK_BOT_B_BLOCKING_ACK".into(),
                mode: BotPromptMode::Blocking,
                on_busy: BotBusyPolicy::Queue,
                paths: too_many,
                timeout_secs: 15,
                room_session_id: None,
                root_run_id: None,
                parent_step_key: None,
                audience_scope: None,
                expected_job_code: None,
            })
            .await;
        assert!(matches!(err_res, Err(BotRouterError::AttachmentError(_))));

        let ok_res = state
            .bot_router
            .send_prompt(BotSendPromptRequest {
                sender_session_id: "sess_s".into(),
                sender_agent_id: Some("agt_personal_muse".into()),
                sender_attempt_id: "turn_att_ok".into(),
                caller_principal_id: "usr_alice".into(),
                sender_workspace_cwd: ws.path().to_path_buf(),
                target_agent: "secops".into(),
                prompt: "Say MOCK_BOT_B_BLOCKING_ACK".into(),
                mode: BotPromptMode::Blocking,
                on_busy: BotBusyPolicy::Queue,
                paths: vec!["note.txt".to_string()],
                timeout_secs: 15,
                room_session_id: None,
                root_run_id: None,
                parent_step_key: None,
                audience_scope: None,
                expected_job_code: None,
            })
            .await
            .unwrap();
        assert!(ok_res.finished);
        let copied_dir = data
            .path()
            .join("sessions")
            .join(&ok_res.target_session_id)
            .join("attachments")
            .join(&ok_res.delivery_id);
        assert!(copied_dir.join("0_note.txt").is_file());
    }

    #[tokio::test]
    async fn group_chat_primary_delegation_direct_mention_and_standing_grant_lock_e2e() {
        use ea_protocol::MessageAuthor;

        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("README.md"), "# Group Workspace\n").unwrap();

        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        {
            let mut cfg = state.config.write();
            cfg.provider = ProviderConfig::mock_default();
        }
        let app = build_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        // Switch @secops to StrictAsk so Case C exercises group-chat standing-grant lock under approval
        let _ = client
            .patch(format!("http://{addr}/api/agents/agt_team_secops"))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({ "default_security": "strict_ask" }))
            .send()
            .await
            .unwrap();

        // 1. Create a Composite Group Room (`POST /api/groups`) + update members (`PUT /api/groups/:id/members`)
        let group: AgentProfile = client
            .post(format!("http://{addr}/api/groups"))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({
                "name": "SecOps & Release Squad",
                "description": "Shared triage group room",
                "member_agent_ids": ["agt_personal_muse", "agt_team_secops"],
                "primary_agent_id": "agt_personal_muse",
                "human_member_ids": ["usr_alice", "usr_bob"]
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(group.kind, AgentKind::Group);
        assert!(group.is_group);
        assert_eq!(group.primary_agent_id.as_deref(), Some("agt_personal_muse"));

        let updated_group: AgentProfile = client
            .put(format!("http://{addr}/api/groups/{}/members", group.id))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({
                "member_agent_ids": [
                    "agt_personal_muse",
                    "agt_team_secops",
                    "agt_team_sre_ops"
                ],
                "primary_agent_id": "agt_personal_muse"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(updated_group.member_agent_ids.len(), 3);

        // Open single composite group session & WS
        let sess: SessionMeta = client
            .post(format!("http://{addr}/api/agents/{}/sessions", group.id))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({ "cwd": ws.path() }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(sess.agent_kind, Some(AgentKind::Group));

        let ws_url = format!(
            "ws://{addr}/ws?session_id={}&after_seq=0&principal_id=usr_alice",
            sess.session_id
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();

        // --- Case A: Unmentioned message routes to Primary Bot (`@boro`), which delegates to `@secops` ---
        socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "grp_1".into(),
                    session_id: sess.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "[TEST_GROUP_DELEGATE] Please coordinate a quick security check".into(),
                        author: Some(MessageAuthor::Human {
                            principal_id: "usr_alice".into(),
                            display_name: "Alice Chen".into(),
                            employee_id: None,
                            role_title: None,
                            department: None,
                        }),
                        mentioned_agent_ids: Vec::new(),
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        let mut saw_boro = false;
        let mut saw_sec_fixer = false;
        let mut saw_group_state = false;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(8), socket.next()).await
        {
            let WsMsg::Text(txt) = frame else { continue };
            let ev: Event = serde_json::from_str(&txt).unwrap();
            match &ev.msg {
                EventMsg::GroupTurnStateChanged { active_members } if !active_members.is_empty() => {
                    saw_group_state = true;
                }
                EventMsg::TextDelta {
                    speaker: Some(MessageAuthor::Agent { handle, .. }),
                    ..
                } => {
                    if handle == "boro" {
                        saw_boro = true;
                    }
                    if handle == "secops" {
                        saw_sec_fixer = true;
                    }
                }
                EventMsg::TurnCompleted { turn_id, .. } if turn_id.starts_with("gturn_") => break,
                _ => {}
            }
        }
        assert!(saw_group_state, "must emit GroupTurnStateChanged events");
        assert!(saw_boro, "Primary Bot @boro must triage & summarize");
        assert!(saw_sec_fixer, "@secops delegation deltas must bubble into group room");

        // --- Case B: Explicit `@sre-ops` routes directly to specialist WITHOUT waking Primary Bot ---
        socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "grp_2".into(),
                    session_id: sess.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "@sre-ops [TEST_GROUP_DIRECT_MENTION]".into(),
                        author: None,
                        mentioned_agent_ids: vec!["agt_team_sre_ops".into()],
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        let mut direct_speakers = Vec::new();
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(6), socket.next()).await
        {
            let WsMsg::Text(txt) = frame else { continue };
            let ev: Event = serde_json::from_str(&txt).unwrap();
            match &ev.msg {
                EventMsg::TextDelta {
                    speaker: Some(MessageAuthor::Agent { handle, .. }),
                    ..
                } => direct_speakers.push(handle.clone()),
                EventMsg::TurnCompleted { turn_id, .. } if turn_id.starts_with("gturn_") => break,
                _ => {}
            }
        }
        assert!(direct_speakers.iter().any(|h| h == "sre-ops"));
        assert!(!direct_speakers.iter().any(|h| h == "boro"));

        // --- Case C: Group standing-grant prohibition (`standing_grant_disabled_reason == "group-chat"`) ---
        socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "grp_3".into(),
                    session_id: sess.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "@secops Create demo file and run shell check".into(),
                        author: None,
                        mentioned_agent_ids: vec!["agt_team_secops".into()],
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        let mut saw_group_approval_lock = false;
        let mut completed_apr_turn = false;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(8), socket.next()).await
        {
            let WsMsg::Text(txt) = frame else { continue };
            let ev: Event = serde_json::from_str(&txt).unwrap();
            match &ev.msg {
                EventMsg::ApprovalRequired {
                    approval_id,
                    standing_grant_disabled_reason,
                    ..
                } => {
                    assert_eq!(
                        standing_grant_disabled_reason.as_deref(),
                        Some("group-chat")
                    );
                    saw_group_approval_lock = true;

                    // Submitting AllowForSession on a group room MUST be rejected (403 Forbidden)!
                    let forbidden = client
                        .post(format!("http://{addr}/api/sessions/{}/submit", sess.session_id))
                        .header("X-EA-Principal", "usr_alice")
                        .json(&Submission {
                            id: "grp_bad_apr".into(),
                            session_id: sess.session_id.clone(),
                            op: Op::ApprovalDecision {
                                approval_id: approval_id.clone(),
                                decision: DecisionKind::AllowForSession,
                            },
                        })
                        .send()
                        .await
                        .unwrap();
                    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

                    // ApproveOnce succeeds and resumes the delegated worker!
                    let ok = client
                        .post(format!("http://{addr}/api/sessions/{}/submit", sess.session_id))
                        .header("X-EA-Principal", "usr_alice")
                        .json(&Submission {
                            id: "grp_ok_apr".into(),
                            session_id: sess.session_id.clone(),
                            op: Op::ApprovalDecision {
                                approval_id: approval_id.clone(),
                                decision: DecisionKind::ApproveOnce,
                            },
                        })
                        .send()
                        .await
                        .unwrap();
                    assert_eq!(ok.status(), StatusCode::OK);
                }
                EventMsg::TurnCompleted { turn_id, .. } if turn_id.starts_with("gturn_") => {
                    completed_apr_turn = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(saw_group_approval_lock);
        assert!(completed_apr_turn);
    }

    #[tokio::test]
    async fn auth_directory_context_injection_and_rbac_tiers_e2e() {
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("README.md"), "# Auth RBAC Workspace\n").unwrap();

        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        {
            let mut cfg = state.config.write();
            cfg.provider = ProviderConfig::mock_default();
        }
        let app = build_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        // 1. Unauthenticated /api/auth/me without token/header -> 401
        let unauth_me = client
            .get(format!("http://{addr}/api/auth/me"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth_me.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(client.delete(format!("http://{addr}/api/skills/sre-triage-and-release"))
            .send().await.unwrap().status(), StatusCode::UNAUTHORIZED);

        // 2. Wrong password -> 401
        let bad_login = client
            .post(format!("http://{addr}/api/auth/login"))
            .json(&serde_json::json!({
                "employee_id": "E1003",
                "password": "wrong-password"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_login.status(), StatusCode::UNAUTHORIZED);

        // 3. Regular employee E1003 (Bob Wu, Member) logs in -> receives session token + profile + capabilities
        let bob_auth: ea_protocol::AuthSessionInfo = client
            .post(format!("http://{addr}/api/auth/login"))
            .json(&serde_json::json!({
                "employee_id": "E1003",
                "password": "123456",
                "remember_me": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(bob_auth.principal.id, "usr_bob");
        assert_eq!(bob_auth.principal.employee_id, "E1003");
        assert_eq!(bob_auth.principal.department, "Backend Engineering");
        assert!(!bob_auth.capabilities.can_configure_system);
        assert!(!bob_auth.capabilities.can_manage_team_bots);
        assert!(!bob_auth.capabilities.can_manage_skills);

        // Login provisioned personal Boro for Bob, while Alice's agt_personal_muse remains private
        let bob_agents: Vec<AgentProfile> = client
            .get(format!("http://{addr}/api/agents"))
            .header("X-EA-Session-Token", &bob_auth.session_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(bob_agents.iter().any(|a| a.kind == AgentKind::Personal && a.owner_id == "usr_bob"));

        let cfg_snapshot = state.config.read().clone();

        // Bob (Member) is blocked (403) from daemon/model config, MCP changes, Skill creation, Principal edits, and Team Bot updates
        let bob_put_cfg = client
            .put(format!("http://{addr}/api/config"))
            .header("X-EA-Session-Token", &bob_auth.session_token)
            .json(&cfg_snapshot)
            .send()
            .await
            .unwrap();
        assert_eq!(bob_put_cfg.status(), StatusCode::FORBIDDEN);

        let bob_save_skill = client
            .post(format!("http://{addr}/api/skills"))
            .header("X-EA-Session-Token", &bob_auth.session_token)
            .json(&serde_json::json!({
                "name": "unauth-skill",
                "description": "nope",
                "instructions": "nope"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(bob_save_skill.status(), StatusCode::FORBIDDEN);

        let upload = serde_json::json!({
            "filename": "SKILL.md",
            "content": "---\nname: team-sec-triage\ntitle: 'Triage: Weekly'\ndescription: Custom team triage SOP\n---\n\nAlways verify Cargo.lock."
        });
        assert_eq!(client.post(format!("http://{addr}/api/skills/import/preview"))
            .header("X-EA-Session-Token", &bob_auth.session_token)
            .json(&upload).send().await.unwrap().status(), StatusCode::FORBIDDEN);
        assert_eq!(client.delete(format!("http://{addr}/api/skills/sre-triage-and-release"))
            .header("X-EA-Session-Token", &bob_auth.session_token)
            .send().await.unwrap().status(), StatusCode::FORBIDDEN);

        let bob_patch_bot = client
            .patch(format!("http://{addr}/api/agents/agt_team_secops"))
            .header("X-EA-Session-Token", &bob_auth.session_token)
            .json(&serde_json::json!({ "description": "hacked" }))
            .send()
            .await
            .unwrap();
        assert_eq!(bob_patch_bot.status(), StatusCode::FORBIDDEN);

        // 4. Logged-in user E1003 creates a session -> Block 1 context must contain `<current_user employee_id="E1003"...>`
        let bob_sess: SessionMeta = client
            .post(format!("http://{addr}/api/sessions"))
            .header("X-EA-Session-Token", &bob_auth.session_token)
            .json(&serde_json::json!({ "cwd": ws.path(), "agent_id": "agt_personal_usr_bob" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(bob_sess.caller_id.as_deref(), Some("usr_bob"));

        // Session-level ConfigureSession provider change also blocked (403) for Member
        let bob_switch_model = client
            .post(format!("http://{addr}/api/sessions/{}/submit", bob_sess.session_id))
            .header("X-EA-Session-Token", &bob_auth.session_token)
            .json(&Submission {
                id: "sub_model_403".into(),
                session_id: bob_sess.session_id.clone(),
                op: Op::ConfigureSession {
                    mode: None,
                    security: None,
                    provider: Some(ProviderConfig::mock_default()),
                },
            })
            .send()
            .await
            .unwrap();
        assert_eq!(bob_switch_model.status(), StatusCode::FORBIDDEN);

        // 5. Team Bot Admin E1002 (Carol Lin) logs in -> still 403 on model/daemon config,
        //    but 200 OK tuning Team Bot parameters & Skills!
        let carol_auth: ea_protocol::AuthSessionInfo = client
            .post(format!("http://{addr}/api/auth/login"))
            .json(&serde_json::json!({
                "employee_id": "E1002",
                "password": "123456"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(carol_auth.principal.system_role, ea_protocol::SystemRole::TeamBotAdmin);
        assert!(!carol_auth.capabilities.can_configure_system);
        assert!(carol_auth.capabilities.can_manage_team_bots);
        assert!(carol_auth.capabilities.can_manage_skills);

        let carol_cfg = client
            .put(format!("http://{addr}/api/config"))
            .header("X-EA-Session-Token", &carol_auth.session_token)
            .json(&cfg_snapshot)
            .send()
            .await
            .unwrap();
        assert_eq!(carol_cfg.status(), StatusCode::FORBIDDEN);

        let mut skill: serde_json::Value = client.post(format!("http://{addr}/api/skills/import/preview"))
            .header("X-EA-Session-Token", &carol_auth.session_token)
            .json(&upload).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(skill["title"], "Triage: Weekly");
        assert_eq!(skill["description"], "Custom team triage SOP");
        assert_eq!(skill["instructions"], "Always verify Cargo.lock.");
        skill["create_only"] = true.into();

        let carol_skill = client
            .post(format!("http://{addr}/api/skills"))
            .header("X-EA-Session-Token", &carol_auth.session_token)
            .json(&skill)
            .send()
            .await
            .unwrap();
        assert_eq!(carol_skill.status(), StatusCode::OK);
        assert_eq!(client.post(format!("http://{addr}/api/skills"))
            .header("X-EA-Session-Token", &carol_auth.session_token)
            .json(&skill).send().await.unwrap().status(), StatusCode::CONFLICT);

        let carol_patch_bot = client
            .patch(format!("http://{addr}/api/agents/agt_team_secops"))
            .header("X-EA-Session-Token", &carol_auth.session_token)
            .json(&serde_json::json!({
                "skill_names": ["oss-vuln-remediation", "team-sec-triage"],
                "default_security": "strict_ask"
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(carol_patch_bot.status(), StatusCode::OK);
        let updated_bot: AgentProfile = carol_patch_bot.json().await.unwrap();
        assert!(updated_bot.skill_names.contains(&"team-sec-triage".to_string()));
        assert_eq!(updated_bot.default_security, SecurityPreset::StrictAsk);

        let removed: serde_json::Value = client.delete(format!("http://{addr}/api/skills/team-sec-triage"))
            .header("X-EA-Session-Token", &carol_auth.session_token)
            .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(removed["deleted"], true);
        let bot_after_delete = state.agent_store.get("agt_team_secops").unwrap().unwrap();
        assert_eq!(bot_after_delete.skill_names, ["oss-vuln-remediation"]);

        // 6. System Admin E1001 (Alice Chen) can update daemon/model config (200 OK) and logout revokes token
        let alice_auth: ea_protocol::AuthSessionInfo = client
            .post(format!("http://{addr}/api/auth/login"))
            .json(&serde_json::json!({
                "employee_id": "E1001",
                "password": "123456"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(alice_auth.capabilities.can_configure_system);

        let removed: serde_json::Value = client.delete(format!("http://{addr}/api/skills/sre-triage-and-release"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(removed["deleted"], true);
        let reopened = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        let remaining = ea_extensions::SkillRegistry::list_skills(&reopened.data_dir, None);
        assert!(!remaining.iter().any(|s| s.name == "sre-triage-and-release" || s.name == "team-sec-triage"));

        let alice_cfg = client
            .put(format!("http://{addr}/api/config"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&cfg_snapshot)
            .send()
            .await
            .unwrap();
        assert_eq!(alice_cfg.status(), StatusCode::OK);

        let logout_resp = client
            .post(format!("http://{addr}/api/auth/logout"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .send()
            .await
            .unwrap();
        assert_eq!(logout_resp.status(), StatusCode::OK);

        let after_logout = client
            .get(format!("http://{addr}/api/auth/me"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .send()
            .await
            .unwrap();
        assert_eq!(after_logout.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn attachments_upload_preview_and_turn_consumption_e2e() {
        use base64::Engine;
        use base64::engine::general_purpose::STANDARD;

        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        {
            let mut cfg = state.config.write();
            cfg.provider = ProviderConfig::mock_default();
        }
        let app = build_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        // 1. Login as Alice and create a personal Boro session
        let alice_auth: ea_protocol::AuthSessionInfo = client
            .post(format!("http://{addr}/api/auth/login"))
            .json(&serde_json::json!({
                "employee_id": "E1001",
                "password": "123456"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let sess: SessionMeta = client
            .post(format!("http://{addr}/api/sessions"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&serde_json::json!({ "cwd": ws.path(), "agent_id": "agt_personal_muse" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        // 2. Upload text attachment + PNG attachment
        let txt_resp = client
            .post(format!("http://{addr}/api/sessions/{}/attachments", sess.session_id))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&serde_json::json!({
                "filename": "notes.md",
                "mime_type": "text/markdown",
                "data_base64": STANDARD.encode(b"# Release Notes\nAll checks green.\n")
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(txt_resp.status(), StatusCode::CREATED);
        let txt_att: ea_protocol::AttachmentRef = txt_resp.json().await.unwrap();
        assert_eq!(txt_att.kind, "text");
        assert!(txt_att.workspace_rel_path.is_none());
        assert!(
            !ws.path().join(".ea_attachments").exists(),
            "must never pollute user workspace"
        );
        assert!(
            std::path::Path::new(&txt_att.storage_path).is_file(),
            "must persist in daemon session storage"
        );

        let png_bytes: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let png_resp = client
            .post(format!("http://{addr}/api/sessions/{}/attachments", sess.session_id))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&serde_json::json!({
                "filename": "diagram.png",
                "mime_type": "image/png",
                "data_base64": STANDARD.encode(png_bytes)
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(png_resp.status(), StatusCode::CREATED);
        let png_att: ea_protocol::AttachmentRef = png_resp.json().await.unwrap();
        assert_eq!(png_att.kind, "image");

        // 3. List + Preview + Download
        let list: Vec<ea_protocol::AttachmentRef> = client
            .get(format!("http://{addr}/api/sessions/{}/attachments", sess.session_id))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(list.len(), 2);

        let preview: serde_json::Value = client
            .get(format!(
                "http://{addr}/api/sessions/{}/attachments/{}/preview",
                sess.session_id, txt_att.attachment_id
            ))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(preview["text_preview"], "# Release Notes\nAll checks green.\n");

        let raw_dl = client
            .get(format!(
                "http://{addr}/api/sessions/{}/attachments/{}",
                sess.session_id, png_att.attachment_id
            ))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .send()
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap();
        assert_eq!(raw_dl.as_ref(), png_bytes);

        // 4. Submit 1:1 UserTurn carrying attachments -> TurnStarted event carries attachments and completes cleanly
        let ws_url = format!(
            "ws://{addr}/ws?session_id={}&after_seq=0&principal_id=usr_alice",
            sess.session_id
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "sub_att_1".into(),
                    session_id: sess.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "Plan Mode: Summarize these files".into(),
                        author: None,
                        mentioned_agent_ids: Vec::new(),
                        reply_to_seq: None,
                        attachments: vec![txt_att.clone(), png_att.clone()],
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        let mut saw_turn_attachments = false;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(5), socket.next()).await
        {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                if let EventMsg::TurnStarted { attachments, .. } = &ev.msg
                    && attachments.len() == 2
                {
                    saw_turn_attachments = true;
                }
                if matches!(ev.msg, EventMsg::TurnCompleted { .. }) {
                    break;
                }
            }
        }
        assert!(saw_turn_attachments, "TurnStarted must emit attached file refs");

        // Verify history.json recorded `<attached_files>` and inline `<file_preview>` for the bot
        let hist_raw = std::fs::read_to_string(
            data.path().join("sessions").join(&sess.session_id).join("history.json"),
        )
        .unwrap();
        assert!(hist_raw.contains("<attached_files>"));
        assert!(hist_raw.contains("notes.md"));
        assert!(hist_raw.contains("All checks green."));

        // 5. Group Chat Turn with attachments -> forwards to group room & worker turn
        let grp: AgentProfile = client
            .post(format!("http://{addr}/api/groups"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&serde_json::json!({
                "name": "Attach Group",
                "member_agent_ids": ["agt_personal_muse", "agt_team_sre_ops"],
                "primary_agent_id": "agt_personal_muse"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let grp_sess: SessionMeta = client
            .post(format!("http://{addr}/api/agents/{}/sessions", grp.id))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&serde_json::json!({ "cwd": ws.path() }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let group_attachment: ea_protocol::AttachmentRef = client
            .post(format!(
                "http://{addr}/api/sessions/{}/attachments",
                grp_sess.session_id
            ))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&serde_json::json!({
                "filename": "notes.md",
                "data_base64": STANDARD.encode(b"# Release Notes\nAll checks green.\n")
            }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();

        let grp_ws_url = format!(
            "ws://{addr}/ws?session_id={}&after_seq=0&principal_id=usr_alice",
            grp_sess.session_id
        );
        let (mut grp_socket, _) = tokio_tungstenite::connect_async(&grp_ws_url).await.unwrap();
        grp_socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "sub_grp_att".into(),
                    session_id: grp_sess.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "@sre-ops [TEST_GROUP_DIRECT_MENTION] Inspect this attachment".into(),
                        author: None,
                        mentioned_agent_ids: vec!["agt_team_sre_ops".into()],
                        reply_to_seq: None,
                        attachments: vec![group_attachment],
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        let mut grp_saw_att = false;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(6), grp_socket.next()).await
        {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                if let EventMsg::TurnStarted { attachments, .. } = &ev.msg
                    && attachments.len() == 1
                {
                    grp_saw_att = true;
                }
                if let EventMsg::TurnCompleted { turn_id, .. } = &ev.msg
                    && turn_id.starts_with("gturn_")
                {
                    break;
                }
            }
        }
        assert!(grp_saw_att, "Group room TurnStarted must carry uploaded attachment ref");
    }

    #[tokio::test]
    async fn attachments_stay_out_of_workspace_and_remain_readable_in_tools_and_seatbelt() {
        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD;

        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        {
            let mut cfg = state.config.write();
            cfg.provider = ProviderConfig::mock_default();
        }
        let app = build_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        let alice_auth: ea_protocol::AuthSessionInfo = client
            .post(format!("http://{addr}/api/auth/login"))
            .json(&serde_json::json!({
                "employee_id": "E1001",
                "password": "123456"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let sess: SessionMeta = client
            .post(format!("http://{addr}/api/sessions"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&serde_json::json!({
                "cwd": ws.path(),
                "agent_id": "agt_personal_muse",
                "title": "Attachment isolation"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let att: ea_protocol::AttachmentRef = client
            .post(format!("http://{addr}/api/sessions/{}/attachments", sess.session_id))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&serde_json::json!({
                "filename": "notes.md",
                "mime_type": "text/markdown",
                "data_base64": STANDARD.encode(b"# isolated attachment\n")
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        assert!(att.workspace_rel_path.is_none());
        assert!(
            !ws.path().join(".ea_attachments").exists(),
            "upload must never create a workspace .ea_attachments directory"
        );
        let storage = std::path::PathBuf::from(&att.storage_path);
        assert!(storage.is_file(), "attachment must persist on daemon storage");
        assert!(
            storage.starts_with(data.path().join("sessions").join(&sess.session_id).join("attachments"))
                || storage.starts_with(
                    dunce::canonicalize(data.path().join("sessions"))
                        .unwrap()
                        .join(&sess.session_id)
                        .join("attachments")
                ),
            "unexpected attachment storage path: {}",
            storage.display()
        );

        let attachments_dir = storage.parent().unwrap().to_path_buf();
        let read_out = ea_workspace::fs_tools::read_file_lines_with_roots(
            ws.path(),
            std::slice::from_ref(&attachments_dir),
            &att.storage_path,
            None,
            None,
        )
        .expect("read_file must read the session attachment via extra read roots");
        assert!(read_out.contains("isolated attachment"));

        let other_sess_dir = data
            .path()
            .join("sessions")
            .join("sess_other")
            .join("attachments");
        std::fs::create_dir_all(&other_sess_dir).unwrap();
        let sibling_secret = other_sess_dir.join("secret.txt");
        std::fs::write(&sibling_secret, "other session secret\n").unwrap();
        let db_path = data.path().join("enterprise_agent.db");
        std::fs::write(&db_path, b"SQLite format 3\0bot-secret").unwrap();

        for denied in [&sibling_secret, &db_path] {
            let err = ea_workspace::fs_tools::read_file_lines_with_roots(
                ws.path(),
                std::slice::from_ref(&attachments_dir),
                denied.to_string_lossy().as_ref(),
                None,
                None,
            )
            .expect_err("read_file must reject sibling sessions and the SQLite DB");
            assert!(matches!(err, ea_workspace::WorkspaceError::PathEscape(_)));
        }

        if cfg!(target_os = "macos") && std::path::Path::new("/usr/bin/sandbox-exec").exists() {
            let run = |command: String| {
                let mut req = ea_sandbox::ShellExecRequest::simple(
                    "att_sandbox",
                    command,
                    ws.path().to_path_buf(),
                    data.path().to_path_buf(),
                    std::time::Duration::from_secs(10),
                );
                req.extra_read_dirs = vec![attachments_dir.clone()];
                ea_sandbox::seatbelt::run_sandboxed_shell(
                    req,
                    None,
                    None,
                    tokio_util::sync::CancellationToken::new(),
                )
            };

            let allowed = run(format!("cat \"{}\"", att.storage_path))
                .await
                .unwrap();
            assert_eq!(allowed.exit_code, 0, "output: {}", allowed.llm_output);
            assert!(allowed.llm_output.contains("isolated attachment"));

            let denied_db = run(format!("cat \"{}\"", db_path.display())).await.unwrap();
            assert_ne!(denied_db.exit_code, 0, "Seatbelt must deny enterprise_agent.db");
            assert!(!denied_db.llm_output.contains("bot-secret"));

            let denied_sibling = run(format!("cat \"{}\"", sibling_secret.display()))
                .await
                .unwrap();
            assert_ne!(
                denied_sibling.exit_code, 0,
                "Seatbelt must deny another session's attachments"
            );
            assert!(!denied_sibling.llm_output.contains("other session secret"));
        }
    }

    #[tokio::test]
    async fn remote_client_empty_cwd_provisions_managed_sandbox_and_lists_server_workspaces() {
        use base64::Engine as _;
        use base64::engine::general_purpose::STANDARD;

        let data = tempfile::tempdir().unwrap();
        let roots = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(roots.path().join("alpha-repo/.git")).unwrap();
        std::fs::create_dir_all(roots.path().join("zeta-dir")).unwrap();
        std::fs::create_dir_all(roots.path().join(".hidden-repo/.git")).unwrap();

        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        {
            let mut cfg = state.config.write();
            cfg.provider = ProviderConfig::mock_default();
        }
        let app = build_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        let alice_auth: ea_protocol::AuthSessionInfo = client
            .post(format!("http://{addr}/api/auth/login"))
            .json(&serde_json::json!({
                "employee_id": "E1001",
                "password": "123456"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        // 0. Persist server workspace roots through the admin config API.
        let mut cfg: DaemonConfig = client
            .get(format!("http://{addr}/api/config"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        cfg.workspace_roots = vec![roots.path().to_path_buf()];
        let put_status = client
            .put(format!("http://{addr}/api/config"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&cfg)
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(put_status, StatusCode::OK);

        // 1. GET /api/workspaces exposes managed sandbox + configured server roots.
        let listed: Vec<routes_ext::ServerWorkspaceEntry> = client
            .get(format!("http://{addr}/api/workspaces"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(listed[0].path, "");
        assert_eq!(listed[0].kind, "managed_sandbox");
        let alpha = listed
            .iter()
            .find(|entry| entry.name == "alpha-repo")
            .expect("configured Git repo must be listed");
        assert!(alpha.is_git_repo);
        assert_eq!(alpha.kind, "git_repo");
        assert!(listed.iter().any(|entry| entry.name == "zeta-dir"));
        assert!(
            !listed.iter().any(|entry| entry.name == ".hidden-repo"),
            "hidden server directories must not be exposed"
        );

        // 2. Empty `cwd` on POST /api/sessions provisions `<data>/workspaces/<caller>/<session_id>`.
        let managed: SessionMeta = client
            .post(format!("http://{addr}/api/sessions"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&serde_json::json!({
                "cwd": "",
                "agent_id": "agt_personal_muse",
                "title": "Managed sandbox"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let canonical_data = dunce::canonicalize(data.path()).unwrap();
        let expected_cwd = canonical_data
            .join("workspaces")
            .join("usr_alice")
            .join(&managed.session_id);
        assert!(managed.source_repo_cwd.is_none());
        assert_eq!(dunce::canonicalize(&managed.cwd).unwrap(), expected_cwd);
        assert!(managed.cwd.is_dir());

        // 3. Agent-scoped endpoint accepts a missing `cwd` as well.
        let managed_agent: SessionMeta = client
            .post(format!("http://{addr}/api/agents/agt_personal_muse/sessions"))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&serde_json::json!({ "title": "Agent-managed sandbox" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(managed_agent.source_repo_cwd.is_none());
        assert_eq!(
            dunce::canonicalize(&managed_agent.cwd).unwrap(),
            canonical_data
                .join("workspaces")
                .join("usr_alice")
                .join(&managed_agent.session_id)
        );

        // 4. Upload and conversation both work inside the managed sandbox.
        let att_status = client
            .post(format!(
                "http://{addr}/api/sessions/{}/attachments",
                managed.session_id
            ))
            .header("X-EA-Session-Token", &alice_auth.session_token)
            .json(&serde_json::json!({
                "filename": "managed.txt",
                "mime_type": "text/plain",
                "data_base64": STANDARD.encode(b"managed sandbox attachment")
            }))
            .send()
            .await
            .unwrap()
            .status();
        assert_eq!(att_status, StatusCode::CREATED);
        assert!(!managed.cwd.join(".ea_attachments").exists());

        let handle = state
            .ensure_session_loaded(&managed.session_id)
            .await
            .expect("managed session handle");
        let mut rx = handle.subscribe();
        handle
            .submit(Submission {
                id: "managed_turn_1".into(),
                session_id: managed.session_id.clone(),
                op: Op::UserTurn {
                    prompt: "[TEST_GROUP_SEC_CHECK] managed sandbox conversation".into(),
                    author: None,
                    mentioned_agent_ids: Vec::new(),
                    reply_to_seq: None,
                    attachments: Vec::new(),
                    client_turn_id: None,
                    display_text: None,
                    initiator: None,
                    delivery_mode: None,
                    in_reply_to_message_id: None,
                    client_stream_id: None,
                    client_seq: None,
                    pending_attachments: Vec::new(),
                },
            })
            .unwrap();
        let completed = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                match rx.recv().await {
                    Ok(ev) if matches!(ev.msg, EventMsg::TurnCompleted { .. }) => break true,
                    Ok(_) => {}
                    Err(_) => break false,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(completed, "managed sandbox session must complete a conversation turn");
    }

    #[tokio::test]
    async fn auto_safe_executes_sandboxed_shell_without_approval_prompt() {
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("README.md"), "# AutoSafe Shell Test\n").unwrap();

        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        let meta = state
            .create_session_internal(
                Some("AutoSafe Shell".into()),
                ws.path().to_path_buf(),
                AgentMode::Execute,
                Some(ProviderConfig::mock_default()),
                Some(SecurityPreset::AutoSafe),
            )
            .await
            .unwrap();

        let app = build_router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let ws_url = format!("ws://{addr}/ws?session_id={}&after_seq=0", meta.session_id);
        let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "sub_auto_shell".into(),
                    session_id: meta.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "Create demo file and run shell check".into(),
                        author: None,
                        mentioned_agent_ids: Vec::new(),
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        let mut saw_approval = false;
        let mut saw_complete = false;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(5), socket.next()).await
        {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                if matches!(ev.msg, EventMsg::ApprovalRequired { .. }) {
                    saw_approval = true;
                }
                if matches!(ev.msg, EventMsg::TurnCompleted { .. }) {
                    saw_complete = true;
                    break;
                }
            }
        }
        assert!(
            !saw_approval,
            "Default AutoSafe preset must execute sandboxed shell without asking approval"
        );
        assert!(saw_complete);
    }

    #[tokio::test]
    async fn group_room_queued_second_turn_does_not_duplicate_first_turn_deltas() {
        use ea_llm::{LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk};
        use tokio::sync::{Notify, mpsc};
        use tokio_util::sync::CancellationToken;

        struct QueuedTurnGroupLlm {
            turn1_started: Arc<Notify>,
        }

        #[async_trait]
        impl LlmClient for QueuedTurnGroupLlm {
            async fn complete_streaming(
                &self,
                _config: &ProviderConfig,
                messages: &[LlmMessage],
                _tools: &[ea_llm::ToolDefinition],
                chunk_tx: mpsc::UnboundedSender<StreamChunk>,
                _cancel: CancellationToken,
            ) -> Result<LlmResponse, LlmError> {
                let last_user = messages
                    .iter()
                    .rev()
                    .find_map(|m| match m {
                        LlmMessage::User { content, .. } => Some(content.as_str()),
                        _ => None,
                    })
                    .unwrap_or("");
                if last_user.contains("TURN_ONE_MARKER") {
                    let _ = chunk_tx.send(StreamChunk::Text("DELTA_TURN_ONE_UNIQUE".to_string()));
                    self.turn1_started.notify_waiters();
                    tokio::time::sleep(std::time::Duration::from_millis(160)).await;
                    Ok(LlmResponse {
                        content: "DELTA_TURN_ONE_UNIQUE".to_string(),
                        reasoning_content: None,
                        tool_calls: Vec::new(),
                        usage: LlmUsage::default(),
                    })
                } else {
                    let _ = chunk_tx.send(StreamChunk::Text("DELTA_TURN_TWO_UNIQUE".to_string()));
                    Ok(LlmResponse {
                        content: "DELTA_TURN_TWO_UNIQUE".to_string(),
                        reasoning_content: None,
                        tool_calls: Vec::new(),
                        usage: LlmUsage::default(),
                    })
                }
            }
        }

        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let turn1_started = Arc::new(Notify::new());
        let state = GatewayState::initialize_with_llm(
            data.path().to_path_buf(),
            None,
            Arc::new(QueuedTurnGroupLlm {
                turn1_started: turn1_started.clone(),
            }),
        )
        .unwrap();
        let app = build_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        let group: AgentProfile = client
            .post(format!("http://{addr}/api/groups"))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({
                "name": "Queue Isolation Room",
                "member_agent_ids": ["agt_personal_muse", "agt_team_sre_ops"],
                "primary_agent_id": "agt_personal_muse"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let sess: SessionMeta = client
            .post(format!("http://{addr}/api/agents/{}/sessions", group.id))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({ "cwd": ws.path() }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let ws_url = format!(
            "ws://{addr}/ws?session_id={}&after_seq=0&principal_id=usr_alice",
            sess.session_id
        );
        let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();

        // Send Turn 1 and wait until the worker is actively streaming Turn 1 inside the LLM call.
        socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "sub_g_1".into(),
                    session_id: sess.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "@sre-ops TURN_ONE_MARKER".into(),
                        author: None,
                        mentioned_agent_ids: vec!["agt_team_sre_ops".into()],
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(5), turn1_started.notified())
            .await
            .expect("turn 1 should enter streaming LLM call");

        // Immediately submit Turn 2 while Turn 1 is still active on the same worker!
        socket
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "sub_g_2".into(),
                    session_id: sess.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "@sre-ops TURN_TWO_MARKER".into(),
                        author: None,
                        mentioned_agent_ids: vec!["agt_team_sre_ops".into()],
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        let mut gturns_completed = 0usize;
        let mut turn1_deltas = 0usize;
        let mut turn2_deltas = 0usize;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(6), socket.next()).await
        {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                match &ev.msg {
                    EventMsg::TextDelta { delta, .. } => {
                        if delta.contains("DELTA_TURN_ONE_UNIQUE") {
                            turn1_deltas += 1;
                        }
                        if delta.contains("DELTA_TURN_TWO_UNIQUE") {
                            turn2_deltas += 1;
                        }
                    }
                    EventMsg::TurnCompleted { turn_id, .. } if turn_id.starts_with("gturn_") => {
                        gturns_completed += 1;
                        if gturns_completed >= 2 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(gturns_completed, 2);
        assert_eq!(
            turn1_deltas, 1,
            "Turn 1 TextDelta must never be duplicated by Turn 2 listener"
        );
        assert_eq!(
            turn2_deltas, 1,
            "Turn 2 TextDelta must be bridged once after Turn 1 finishes"
        );

        let rollout_raw = std::fs::read_to_string(
            data.path()
                .join("sessions")
                .join(&sess.session_id)
                .join("rollout.jsonl"),
        )
        .unwrap();
        assert_eq!(rollout_raw.matches("DELTA_TURN_ONE_UNIQUE").count(), 1);
        assert_eq!(rollout_raw.matches("DELTA_TURN_TWO_UNIQUE").count(), 1);
    }

    #[tokio::test]
    async fn concurrent_teammates_same_repo_emit_peer_activity_and_safe_worktree_apply_e2e() {
        use ea_llm::{LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk, ToolCallSpec};
        use parking_lot::Mutex as SyncMutex;
        use tokio::sync::{Notify, mpsc};
        use tokio_util::sync::CancellationToken;

        struct PeerRecordingLlm {
            alice_entered: Arc<Notify>,
            alice_release: Arc<Notify>,
            recorded_requests: SyncMutex<Vec<(String, Vec<LlmMessage>)>>,
        }

        #[async_trait]
        impl LlmClient for PeerRecordingLlm {
            async fn complete_streaming(
                &self,
                _config: &ProviderConfig,
                messages: &[LlmMessage],
                _tools: &[ea_llm::ToolDefinition],
                chunk_tx: mpsc::UnboundedSender<StreamChunk>,
                _cancel: CancellationToken,
            ) -> Result<LlmResponse, LlmError> {
                let has_tool_result = matches!(messages.last(), Some(LlmMessage::Tool { .. }));
                let first_user = messages
                    .iter()
                    .skip(2)
                    .find_map(|m| match m {
                        LlmMessage::User { content, .. } => Some(content.as_str()),
                        _ => None,
                    })
                    .unwrap_or("");

                let tag = if first_user.starts_with("TASK_ALICE_EDIT") {
                    "alice"
                } else {
                    "bob"
                };
                self.recorded_requests
                    .lock()
                    .push((tag.to_string(), messages.to_vec()));

                if has_tool_result {
                    let msg = format!("Done updating file_a.txt for {tag}.");
                    let _ = chunk_tx.send(StreamChunk::Text(msg.clone()));
                    return Ok(LlmResponse {
                        content: msg,
                        reasoning_content: None,
                        tool_calls: Vec::new(),
                        usage: LlmUsage::default(),
                    });
                }

                if tag == "alice" {
                    self.alice_entered.notify_waiters();
                    let _ = tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        self.alice_release.notified(),
                    )
                    .await;
                    return Ok(LlmResponse {
                        content: String::new(),
                        reasoning_content: None,
                        tool_calls: vec![ToolCallSpec {
                            id: "call_alice_edit".into(),
                            name: "edit_file".into(),
                            arguments: serde_json::json!({
                                "path": "file_a.txt",
                                "old_str": "line2_shared",
                                "new_str": "alice_patched_line2"
                            })
                            .to_string(),
                        }],
                        usage: LlmUsage::default(),
                    });
                }

                Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: None,
                    tool_calls: vec![ToolCallSpec {
                        id: "call_bob_edit".into(),
                        name: "edit_file".into(),
                        arguments: serde_json::json!({
                            "path": "file_a.txt",
                            "old_str": "line2_shared",
                            "new_str": "bob_conflicting_line2"
                        })
                        .to_string(),
                    }],
                    usage: LlmUsage::default(),
                })
            }
        }

        let data = tempfile::tempdir().unwrap();
        let repo = tempfile::tempdir().unwrap();
        let canon_repo = dunce::canonicalize(repo.path()).unwrap();

        assert!(
            std::process::Command::new("git")
                .current_dir(&canon_repo)
                .arg("init")
                .output()
                .unwrap()
                .status
                .success()
        );
        std::process::Command::new("git")
            .current_dir(&canon_repo)
            .args(["config", "user.email", "team@ea.local"])
            .output()
            .unwrap();
        std::process::Command::new("git")
            .current_dir(&canon_repo)
            .args(["config", "user.name", "EA Team"])
            .output()
            .unwrap();
        std::fs::write(
            canon_repo.join("file_a.txt"),
            "line1\nline2_shared\nline3\n",
        )
        .unwrap();
        std::fs::write(
            canon_repo.join("package.json"),
            r#"{"name":"shared","dependencies":{"fast-xml-parser":"4.1.0"}}"#,
        )
        .unwrap();
        std::process::Command::new("git")
            .current_dir(&canon_repo)
            .args(["add", "."])
            .output()
            .unwrap();
        std::process::Command::new("git")
            .current_dir(&canon_repo)
            .args(["commit", "-m", "initial commit"])
            .output()
            .unwrap();

        let alice_entered = Arc::new(Notify::new());
        let alice_release = Arc::new(Notify::new());
        let llm = Arc::new(PeerRecordingLlm {
            alice_entered: alice_entered.clone(),
            alice_release: alice_release.clone(),
            recorded_requests: SyncMutex::new(Vec::new()),
        });

        let state = GatewayState::initialize_with_llm(
            data.path().to_path_buf(),
            None,
            llm.clone(),
        )
        .unwrap();
        // This scripted peer only implements the main coding conversation.
        state.config.write().provider = ProviderConfig::mock_default();
        let app = build_router(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let client = reqwest::Client::new();

        // Alice & Bob each start isolated worktree sessions against the same repo
        let sess_alice: SessionMeta = client
            .post(format!("http://{addr}/api/agents/agt_team_secops/sessions"))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({
                "cwd": canon_repo,
                "use_worktree": true,
                "security": "full_auto"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let sess_bob: SessionMeta = client
            .post(format!("http://{addr}/api/agents/agt_team_secops/sessions"))
            .header("X-EA-Principal", "usr_bob")
            .json(&serde_json::json!({
                "cwd": canon_repo,
                "use_worktree": true,
                "security": "full_auto"
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        let (mut ws_alice, _) = tokio_tungstenite::connect_async(format!(
            "ws://{addr}/ws?session_id={}&after_seq=0&principal_id=usr_alice",
            sess_alice.session_id
        ))
        .await
        .unwrap();

        let (mut ws_bob, _) = tokio_tungstenite::connect_async(format!(
            "ws://{addr}/ws?session_id={}&after_seq=0&principal_id=usr_bob",
            sess_bob.session_id
        ))
        .await
        .unwrap();

        // 1. Alice starts her task and pauses inside LLM call
        ws_alice
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "sub_alice".into(),
                    session_id: sess_alice.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "TASK_ALICE_EDIT Upgrade fast-xml-parser vulnerability in file_a.txt".into(),
                        author: None,
                        mentioned_agent_ids: Vec::new(),
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(5), alice_entered.notified())
            .await
            .expect("Alice turn must enter LLM call");

        // Verify GET /api/repos/active-claims sees Alice's active claim
        let claims_for_bob: Vec<ea_protocol::PeerTaskSummary> = client
            .get(format!(
                "http://{addr}/api/repos/active-claims?repo_cwd={}&exclude_session_id={}",
                canon_repo.to_string_lossy(),
                sess_bob.session_id
            ))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(claims_for_bob.len(), 1);
        assert_eq!(claims_for_bob[0].session_id, sess_alice.session_id);

        // 2. Bob submits his overlapping task while Alice is active -> gets RepoPeerActivity + tail <active_repo_peers>
        ws_bob
            .send(WsMsg::Text(
                serde_json::to_string(&Submission {
                    id: "sub_bob".into(),
                    session_id: sess_bob.session_id.clone(),
                    op: Op::UserTurn {
                        prompt: "TASK_BOB_CONFLICT Fix fast-xml-parser CVE in file_a.txt".into(),
                        author: None,
                        mentioned_agent_ids: Vec::new(),
                        reply_to_seq: None,
                        attachments: Vec::new(),
                        client_turn_id: None,
                        display_text: None,
                        initiator: None,
                        delivery_mode: None,
                        in_reply_to_message_id: None,
                        client_stream_id: None,
                        client_seq: None,
                        pending_attachments: Vec::new(),
                    },
                })
                .unwrap()
                .into(),
            ))
            .await
            .unwrap();

        let mut bob_saw_peer_activity = false;
        let mut bob_completed = false;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(5), ws_bob.next()).await
        {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                if let EventMsg::RepoPeerActivity {
                    peers,
                    overlap_hint,
                    ..
                } = &ev.msg
                    && peers.iter().any(|p| p.session_id == sess_alice.session_id)
                {
                    assert!(overlap_hint.is_some(), "overlapping prompts must set overlap_hint");
                    bob_saw_peer_activity = true;
                }
                if matches!(ev.msg, EventMsg::TurnCompleted { .. }) {
                    bob_completed = true;
                    break;
                }
            }
        }
        assert!(bob_saw_peer_activity, "Bob must receive RepoPeerActivity with Alice's claim");
        assert!(bob_completed);

        // Verify KV Cache Block 0 / Block 1 immutability + tail <active_repo_peers> injection for Bob!
        {
            let recorded = llm.recorded_requests.lock();
            let bob_first = recorded
                .iter()
                .find(|(tag, _)| tag == "bob")
                .map(|(_, msgs)| msgs)
                .expect("Bob LLM request recorded");
            assert!(bob_first.len() >= 3);
            let LlmMessage::System { content: block0 } = &bob_first[0] else {
                panic!("Block 0 must be System");
            };
            let LlmMessage::User {
                content: block1, ..
            } = &bob_first[1]
            else {
                panic!("Block 1 must be User bootstrap");
            };
            assert!(
                !block0.contains("<active_repo_peers>"),
                "Block 0 must stay immutable"
            );
            assert!(
                !block1.contains("<active_repo_peers>"),
                "Block 1 must stay immutable"
            );
            let tail_content = match bob_first.last().unwrap() {
                LlmMessage::User { content, .. } | LlmMessage::Tool { content, .. } => {
                    content.as_str()
                }
                _ => "",
            };
            assert!(
                tail_content.contains("<active_repo_peers"),
                "Tail system-reminder must inject <active_repo_peers>, got: {tail_content}"
            );
            assert!(tail_content.contains("TASK_ALICE_EDIT"));
        }

        // Release Alice and wait for Alice to complete her edit inside her worktree
        alice_release.notify_waiters();
        let mut alice_completed = false;
        while let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_secs(5), ws_alice.next()).await
        {
            if let WsMsg::Text(txt) = frame {
                let ev: Event = serde_json::from_str(&txt).unwrap();
                if matches!(ev.msg, EventMsg::TurnCompleted { .. }) {
                    alice_completed = true;
                    break;
                }
            }
        }
        assert!(alice_completed);

        // 3. Dry-run & apply Alice's worktree cleanly to source repo
        let alice_dry: serde_json::Value = client
            .post(format!(
                "http://{addr}/api/sessions/{}/worktree-apply",
                sess_alice.session_id
            ))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({ "dry_run": true }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(alice_dry["applied"], false);
        assert_eq!(alice_dry["conflict"], false);
        assert_eq!(alice_dry["changed_files"], serde_json::json!(["file_a.txt"]));

        let alice_apply: serde_json::Value = client
            .post(format!(
                "http://{addr}/api/sessions/{}/worktree-apply",
                sess_alice.session_id
            ))
            .header("X-EA-Principal", "usr_alice")
            .json(&serde_json::json!({ "dry_run": false }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(alice_apply["applied"], true);
        assert_eq!(alice_apply["conflict"], false);
        assert_eq!(
            std::fs::read_to_string(canon_repo.join("file_a.txt")).unwrap(),
            "line1\nalice_patched_line2\nline3\n"
        );

        // 4. Applying Bob's conflicting change on line2_shared must fail safely without mutating source repo!
        let bob_apply: serde_json::Value = client
            .post(format!(
                "http://{addr}/api/sessions/{}/worktree-apply",
                sess_bob.session_id
            ))
            .header("X-EA-Principal", "usr_bob")
            .json(&serde_json::json!({ "dry_run": false }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(bob_apply["applied"], false);
        assert_eq!(bob_apply["conflict"], true);
        assert!(
            bob_apply["conflicting_files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("file_a.txt")),
            "conflicting_files must include file_a.txt, got: {bob_apply}"
        );
        assert_eq!(
            std::fs::read_to_string(canon_repo.join("file_a.txt")).unwrap(),
            "line1\nalice_patched_line2\nline3\n",
            "Source repository must remain untouched on conflicting worktree-apply"
        );
    }

    #[test]
    fn validate_enterprise_runtime_checks_sandbox_capability_strictly() {
        let mut cfg = DaemonConfig::default();
        cfg.enterprise.mode = ea_protocol::DeploymentMode::Enterprise;
        for rejected in [
            "unavailable",
            "windows-mxc-unavailable",
            "windows-powershell-unavailable",
            "none",
            "unrestricted",
            "",
        ] {
            assert!(
                super::validate_enterprise_runtime(&cfg, Some("prod_tok"), rejected).is_err(),
                "expected `{rejected}` to fail validate_enterprise_runtime"
            );
        }
        for allowed in ["macos-seatbelt", "windows-mxc-processcontainer", "windows-restricted"] {
            assert!(
                super::validate_enterprise_runtime(&cfg, Some("prod_tok"), allowed).is_ok(),
                "expected `{allowed}` to pass validate_enterprise_runtime"
            );
        }
        assert!(
            super::validate_enterprise_runtime(&cfg, None, "macos-seatbelt").is_err(),
            "missing auth token must fail enterprise runtime validation"
        );
    }
}
