//! Gateway implementation of `ea_core::BotRouter`: cross-bot directory lookup,
//! lazy bot session provisioning, attachment validation & copy, 4/32 quota circuit-breaking,
//! `xai-message-delivery-core` safe-point delivery (`Queue | Steer | Interject`), and async wakeup.

use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use dashmap::DashMap;
use ea_core::bot_router::{
    BotMessageReplyRequest, BotMessageSendRequest, BotMessageSendResult, BotThreadReadRequest,
    SharedListRequest, SharedPublishRequest, SharedReadRequest,
};
use ea_core::{
    BotBusyPolicy, BotDirectoryEntry, BotPromptMode, BotQuotaTracker, BotRouter, BotRouterError,
    BotSendPromptRequest, BotSendPromptResult, BotTranscriptEntry, BotTurnResult, SessionHandle,
    SessionRuntimeConfig, TrackedDelivery, read_rollout_events_after, validate_and_copy_attachments,
};
use ea_protocol::{
    AgentKind, AgentProfile, AsyncBotTaskView, BotConversationDetailView, EventMsg,
    GroupMemberActivity, Op, SharedArtifactRef, SharedEntryView, SharedReadResponse, Submission,
    TurnEndStatus, now_ms,
};
use uuid::Uuid;

use crate::{GatewayState, group_room};

pub struct GatewayBotRouter {
    state: Weak<GatewayState>,
    quota: Arc<BotQuotaTracker>,
    deliveries: Arc<DashMap<String, Arc<TrackedDelivery>>>,
    /// Dedicated target sessions keyed by `(scope_key, target_agent_id) -> session_id`.
    bot_sessions: DashMap<(String, String), String>,
    /// Async / fire-and-forget cross-bot deliveries for the background-work capsule.
    async_tasks: DashMap<String, AsyncBotTaskView>,
}

impl GatewayBotRouter {
    pub fn new(state: Weak<GatewayState>) -> Self {
        Self {
            state,
            quota: Arc::new(BotQuotaTracker::default()),
            deliveries: Arc::new(DashMap::new()),
            bot_sessions: DashMap::new(),
            async_tasks: DashMap::new(),
        }
    }

    pub fn quota_tracker(&self) -> Arc<BotQuotaTracker> {
        self.quota.clone()
    }

    pub fn worker_session_id(&self, key: &(String, String)) -> Option<String> {
        self.bot_sessions.get(key).map(|v| v.clone())
    }

    pub fn register_worker_session(&self, key: (String, String), sid: String) {
        self.bot_sessions.insert(key, sid);
    }

    /// Drops cached worker mappings for sessions that were invalidated by SOUL edits.
    pub fn remove_worker_sessions(&self, session_ids: &std::collections::HashSet<String>) {
        self.bot_sessions
            .retain(|_, sid| !session_ids.contains(sid));
    }

    /// Returns async/fire-and-forget deliveries where `agent_id` is sender or target.
    pub fn list_async_deliveries_for_agent(&self, agent_id: &str) -> Vec<AsyncBotTaskView> {
        let mut rows: Vec<_> = self
            .async_tasks
            .iter()
            .filter_map(|entry| {
                let row = entry.value();
                (row.target_agent_id == agent_id
                    || row.sender_agent_id.as_deref() == Some(agent_id))
                .then(|| row.clone())
            })
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.updated_at_ms));
        rows
    }

    fn upgrade_state(&self) -> Result<Arc<GatewayState>, BotRouterError> {
        self.state
            .upgrade()
            .ok_or_else(|| BotRouterError::Internal("gateway shutting down".to_string()))
    }

    fn resolve_target_agent(
        &self,
        state: &GatewayState,
        caller_principal_id: &str,
        target: &str,
    ) -> Result<AgentProfile, BotRouterError> {
        let needle = target.trim().trim_start_matches('@');
        if needle.is_empty() {
            return Err(BotRouterError::TargetNotFound("empty target agent_id".to_string()));
        }
        let all = state
            .agent_store
            .list_all()
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        let found = all
            .into_iter()
            .find(|a| {
                matches!(a.kind, AgentKind::Personal | AgentKind::TeamBot)
                    && (a.id == needle || a.handle.eq_ignore_ascii_case(needle) || a.name == needle)
            })
            .ok_or_else(|| BotRouterError::TargetNotFound(format!("Bot `{target}` not found")))?;

        let caller_principal = state.agent_store.resolve_principal(caller_principal_id);
        if !found.is_visible_to_principal(&caller_principal) {
            return Err(BotRouterError::Unauthorized(format!(
                "Principal `{caller_principal_id}` cannot access `{}`",
                found.handle
            )));
        }
        if !found.allow_bot_collaboration {
            return Err(BotRouterError::Unauthorized(format!(
                "Bot `@{}` has cross-bot collaboration disabled",
                found.handle
            )));
        }
        Ok(found)
    }

    async fn ensure_target_session(
        &self,
        state: &Arc<GatewayState>,
        target: &AgentProfile,
        caller_principal_id: &str,
        fallback_cwd: &PathBuf,
        room_session_id: Option<&str>,
    ) -> Result<SessionHandle, BotRouterError> {
        let department = state.departments.department_of(&target.id)
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        if let Some(id) = &department
            && !state.departments.active_member(id, &target.id, caller_principal_id)
        {
            return Err(BotRouterError::Unauthorized("Department membership required".into()));
        }
        let scope_key = room_session_id
            .map(|r| format!("room:{r}"))
            .unwrap_or_else(|| caller_principal_id.to_string());
        let cache_key = (scope_key, target.id.clone());

        if let Some(existing_sid) = self.bot_sessions.get(&cache_key).map(|v| v.clone())
            && let Some(h) = state.ensure_session_loaded(&existing_sid).await
        {
            return Ok(h);
        }

        // Group room delegations share the room's workspace without nested worktrees and lock `is_group_session`.
        if let Some(rsid) = room_session_id
            && let Some(room_handle) = state.ensure_session_loaded(rsid).await
        {
            let room_agent_id = room_handle.meta.lock().agent_id.clone();
            if let Some(gid) = room_agent_id
                && let Ok(Some(group_profile)) = state.agent_store.get(&gid)
            {
                let mut members = Vec::new();
                for mid in &group_profile.member_agent_ids {
                    if let Some(m) = group_room::member_for_room(state,&group_profile,mid) {
                        members.push(m);
                    }
                }
                return group_room::ensure_group_worker_session(
                    state,
                    &room_handle,
                    &group_profile,
                    target,
                    &members,
                    caller_principal_id,
                    false,
                )
                .await
                .map_err(|e| BotRouterError::Internal(e.to_string()));
            }

            if department.is_some() {
                return Err(BotRouterError::Unauthorized("Verified group required".into()));
            }
            let worker_sid = format!("gw_{}", &Uuid::new_v4().to_string()[..10]);
            let mut worker_meta = room_handle.meta.lock().clone();
            worker_meta.session_id = worker_sid.clone();
            worker_meta.title = format!("@{} · Group Worker", target.handle);
            worker_meta.mode = target.default_mode;
            worker_meta.security = target.default_security;
            worker_meta.agent_id = Some(target.id.clone());
            worker_meta.agent_kind = Some(target.kind);
            worker_meta.caller_id = None;
            worker_meta.caller_display_name = None;
            worker_meta.last_seq = 0;

            let cfg = state.config.read().clone();
            let extra_egress_headers = state.agent_store.build_egress_header_map(&target.id);
            let worker_h = SessionHandle::spawn(
                worker_meta,
                SessionRuntimeConfig {
                    data_dir: state.data_dir.clone(),
                    extra_read_roots: vec![
                        state
                            .data_dir
                            .join("sessions")
                            .join(rsid)
                            .join("attachments"),
                    ],
                    allowed_egress_hosts: cfg.allowed_egress_hosts,
                    allow_private_egress_ips: cfg.allow_private_egress_ips,
                    audit_store: Some(state.audit_store.clone()),
                    mcp_hub: Some(state.mcp_hub.clone()),
                    memory_store: Some(state.memory_store.clone()),
                    review_store: Some(state.reviews.clone()),
                    caller_can_manage_agent: false,
                    soul_updater: Some(Arc::new(crate::soul::GatewaySoulUpdater::new(Arc::downgrade(&state)))),
                    notify_sink: Some(crate::notifications::notification_sink(Arc::downgrade(&state))),
                    approval_notify: Some(crate::notifications::approval_notifier(Arc::downgrade(&state))),
                    explicit_notified: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                    memory_agent_id: Some(target.id.clone()),
                    memory_write_policy: ea_protocol::MemoryWritePolicy::LockedReadOnly,
                    memory_change_notifier: Some(crate::notifications::memory_change_notifier(Arc::downgrade(&state))),
                    state_change_notifier: Some(crate::notifications::state_change_notifier(Arc::downgrade(&state))),
                    hooks: Some(state.hooks.clone()),
                    scheduler: Some(state.scheduler.clone()),
                    notification_webhook_url: cfg.notification_webhook_url,
                    agent_profile: Some(target.clone()),
                    extra_egress_headers,
                    bot_router: Some(state.bot_router.clone()),
                    repo_ledger: Some(state.repo_ledger.clone()),
                    is_group_session: true,
                    default_speaker: Some(group_room::agent_to_speaker(target)),
                    group_roster_block: None,
                    caller_profile: None,
                    skill_job_code: None,
                    skill_allowlist: None,
                    input_feed: None,
                    pinned_tool_ids: None,
                    tool_template_version: None,
                    system_prompt_variant: None,
                    tool_policy_revision: None,
                    tool_authz_check: None,
                    git_push_authz: None,
                    computer: None,
                    git_relay_creds: None,
                    require_sandbox: cfg!(target_os = "macos") || cfg!(target_os = "windows"),
                },
                state.llm.clone(),
                Arc::new(|_| {}),
            )
            .await
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;

            state.sessions.insert(worker_sid.clone(), worker_h.clone());
            self.bot_sessions.insert(cache_key, worker_sid);
            return Ok(worker_h);
        }

        let meta = state
            .create_session_for_agent(
                Some(format!("@{} · Bot Session", target.handle)),
                (target.kind != AgentKind::TeamBot).then(|| fallback_cwd.clone()),
                department.is_none().then_some(target.default_mode),
                None,
                None,
                Some(target.id.clone()),
                Some(caller_principal_id.to_string()),
                None,
            )
            .await
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;

        let handle = state
            .ensure_session_loaded(&meta.session_id)
            .await
            .ok_or_else(|| BotRouterError::Internal("spawned target session missing".to_string()))?;
        self.bot_sessions.insert(cache_key, meta.session_id);
        Ok(handle)
    }
}

#[async_trait]
impl BotRouter for GatewayBotRouter {
    async fn list_agents(
        &self,
        caller_principal_id: &str,
    ) -> Result<Vec<BotDirectoryEntry>, BotRouterError> {
        let state = self.upgrade_state()?;
        let caller_principal = state.agent_store.resolve_principal(caller_principal_id);
        let agents = state
            .agent_store
            .list_visible_for_principal(&caller_principal)
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;

        let entries = agents
            .into_iter()
            .filter(|a| matches!(a.kind, AgentKind::Personal | AgentKind::TeamBot) && a.allow_bot_collaboration)
            .map(|a| {
                let active = state
                    .sessions
                    .iter()
                    .any(|s| {
                        s.value().meta.lock().agent_id.as_deref() == Some(a.id.as_str())
                            && s.value().is_turn_active()
                    });
                BotDirectoryEntry {
                    agent_id: a.id,
                    handle: a.handle,
                    name: a.name,
                    kind: match a.kind {
                        AgentKind::Personal => "personal".to_string(),
                        AgentKind::TeamBot => "team_bot".to_string(),
                        AgentKind::Group => "group".to_string(),
                    },
                    description: a.description,
                    active,
                }
            })
            .collect();
        Ok(entries)
    }

    async fn search_agents(
        &self,
        caller_principal_id: &str,
        query: &str,
    ) -> Result<Vec<BotDirectoryEntry>, BotRouterError> {
        let q = query.trim().to_ascii_lowercase();
        let all = self.list_agents(caller_principal_id).await?;
        if q.is_empty() {
            return Ok(all);
        }
        Ok(all
            .into_iter()
            .filter(|e| {
                e.name.to_ascii_lowercase().contains(&q)
                    || e.handle.to_ascii_lowercase().contains(&q)
                    || e.description.to_ascii_lowercase().contains(&q)
            })
            .collect())
    }

    async fn send_prompt(
        &self,
        req: BotSendPromptRequest,
    ) -> Result<BotSendPromptResult, BotRouterError> {
        let state = self.upgrade_state()?;
        if state.is_draining() {
            return Err(BotRouterError::TargetBusy("daemon_draining".into()));
        }
        let target = self.resolve_target_agent(&state, &req.caller_principal_id, &req.target_agent)?;
        let sender_meta=state.sessions.get(&req.sender_session_id).map(|h|h.meta.lock().clone());
        let scoped=sender_meta.as_ref().is_some_and(|m|m.department_id.is_some());
        let parent = if scoped {
            let meta=sender_meta.as_ref().unwrap();
            let caller=state.agent_store.resolve_principal(&req.caller_principal_id);
            let run=ea_llm::Run::current().ok_or_else(||BotRouterError::Unauthorized("Missing sender execution".into()))?;
            if meta.agent_id!=req.sender_agent_id || meta.caller_id.as_deref()!=Some(&caller.id)
                || !state.can_read_session(&caller,meta) || !crate::WorkspaceResolver(&state).check(meta)
                || req.sender_workspace_cwd!=meta.cwd || meta.project_id.is_some()
                || req.room_session_id.is_some() || target.id==meta.agent_id.as_deref().unwrap_or_default()
                || state.departments.department_of(&target.id).map_err(|e|BotRouterError::Internal(e.to_string()))?!=meta.department_id
                || matches!(req.on_busy,BotBusyPolicy::Supersede)
            {
                return Err(BotRouterError::Unauthorized("Unsupported delegation scope".into()));
            }
            Some(run.context.run_id.to_string())
        } else {None};
        let sender_key = req
            .sender_agent_id
            .as_deref()
            .unwrap_or(&req.sender_session_id);

        if scoped && sender_key == target.id {
            return Err(BotRouterError::TargetBusy(
                "Same job must continue in its own thread instead of delegating to itself".into(),
            ));
        }

        if target.kind == AgentKind::TeamBot
            && sender_key == target.id
            && req.mode == BotPromptMode::Blocking
            && state.team_bot_queues.active_in_session(&target.id, &req.sender_session_id)
        {
            return Err(BotRouterError::TargetBusy("A Team Bot cannot wait on its own queue".into()));
        }

        if scoped
            && (req.expected_job_code.as_deref().is_some_and(|j| j.eq_ignore_ascii_case("qa"))
                || req.parent_step_key.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("qa_review")))
        {
            let target_job = state
                .departments
                .job_code_of(&target.id)
                .map_err(|e| BotRouterError::Internal(e.to_string()))?;
            let is_independent_qa = target.id != sender_key
                && target_job
                    .as_deref()
                    .is_some_and(|code| code.to_ascii_lowercase().starts_with("qa"));
            if !is_independent_qa {
                return Err(BotRouterError::Unauthorized(
                    "Independent QA job required; escalate to human review".into(),
                ));
            }
        }

        let limit = state.config.read().inference.max_subagents_per_task;
        if let Some(parent) = parent.as_deref() {
            crate::run_deliveries::check_edge(
                &state.executions.db.lock(), parent, sender_key, &target.id, limit,
            ).map_err(|err| BotRouterError::TargetBusy(err.to_string()))?;
        }

        // Enforce 4 per-(sender, target) in-flight & 32 outbound per-attempt circuit-breaker.
        let mut lease = self
            .quota
            .try_acquire(sender_key, &target.id, &req.sender_attempt_id)?;

        let fallback_cwd = if let Some(sender_h) = state.sessions.get(&req.sender_session_id) {
            sender_h.meta.lock().cwd.clone()
        } else {
            req.sender_workspace_cwd.clone()
        };
        let target_handle = self
            .ensure_target_session(
                &state,
                &target,
                &req.caller_principal_id,
                &fallback_cwd,
                req.room_session_id.as_deref(),
            )
            .await?;

        let (target_sid, coordinated) = {
            let meta = target_handle.meta.lock();
            (meta.session_id.clone(), target.kind == AgentKind::TeamBot && meta.source_repo_cwd.is_none())
        };
        let delivery_id = format!("dlv_{}", &Uuid::new_v4().to_string()[..10]);
        let mode_label = match req.mode {
            BotPromptMode::Blocking => "blocking",
            BotPromptMode::Async => "async",
            BotPromptMode::FireAndForget => "fire_and_forget",
        };
        if req.mode != BotPromptMode::Blocking {
            let now = now_ms();
            self.async_tasks.insert(
                delivery_id.clone(),
                AsyncBotTaskView {
                    delivery_id: delivery_id.clone(),
                    sender_agent_id: req.sender_agent_id.clone(),
                    target_agent_id: target.id.clone(),
                    caller_id: Some(req.caller_principal_id.clone()),
                    mode: mode_label.to_string(),
                    status: "running".to_string(),
                    prompt_summary: req.prompt.chars().take(240).collect(),
                    session_id: Some(target_sid.clone()),
                    started_at_ms: now,
                    updated_at_ms: now,
                },
            );
        }

        // Copy up to 8 / <=25 MiB attachments into target session attachments/<delivery_id>/
        let attach_dir = state
            .data_dir
            .join("sessions")
            .join(&target_sid)
            .join("attachments")
            .join(&delivery_id);
        let copied_paths =
            validate_and_copy_attachments(&req.paths, &req.sender_workspace_cwd, &attach_dir)?;
        let attachments = copied_paths
            .iter()
            .enumerate()
            .map(|(index, path)| {
                let filename = path.file_name().unwrap_or_default().to_string_lossy();
                let filename = filename
                    .split_once('_')
                    .map_or(filename.as_ref(), |(_, name)| name);
                let (mime_type, kind) = crate::attachments::classify_mime_and_kind(filename, None);
                let byte_size = path
                    .metadata()
                    .map_err(|error| BotRouterError::AttachmentError(error.to_string()))?
                    .len();
                Ok(ea_protocol::AttachmentRef {
                    attachment_id: format!("{delivery_id}_{index}"),
                    session_id: target_sid.clone(),
                    filename: filename.to_string(),
                    mime_type,
                    byte_size,
                    kind,
                    storage_path: path.to_string_lossy().into_owned(),
                    workspace_rel_path: None,
                    office_count: None,
                    created_at_ms: now_ms(),
                })
            })
            .collect::<Result<Vec<_>, BotRouterError>>()?;

        if target_handle.is_turn_active() {
            match req.on_busy {
                BotBusyPolicy::Reject => {
                    lease.release_now();
                    return Err(BotRouterError::TargetBusy(format!(
                        "Bot `@{}` is busy on an active turn (`on_busy=reject`)",
                        target.handle
                    )));
                }
                BotBusyPolicy::Supersede => {
                    let _ = target_handle.submit(Submission {
                        id: format!("sup_{}", Uuid::new_v4()),
                        session_id: target_sid.clone(),
                        op: Op::Interrupt,
                    });
                }
                BotBusyPolicy::Queue => {}
            }
        }

        let tracked = Arc::new(TrackedDelivery::new());
        self.deliveries.insert(delivery_id.clone(), tracked.clone());

        // Subscribe BEFORE submitting so no fast TurnStarted/TurnCompleted can race past us.
        let baseline_seq = target_handle.meta.lock().last_seq;
        let mut rx = target_handle.subscribe();

        let my_client_turn_id = format!("bot_ct_{delivery_id}");

        let caller = state.agent_store.resolve_principal(&req.caller_principal_id);
        let delegation=ea_llm::Run::child(ea_llm::Purpose::Delegation);
        let binding=parent.clone().map(|parent|crate::run_deliveries::Delegation{
            sender:sender_key,target:&target.id,limit,
            parent,session:&req.sender_session_id,delivery:&delivery_id,mode:mode_label,timeout_secs:req.timeout_secs,
        });
        if let Err(error)=delegation.enter(||state.team_bot_queues.submit_inner(&state, &target, &target_handle, &caller, Submission {
            id: format!("bot_sub_{delivery_id}"),
            session_id: target_sid.clone(),
            op: Op::UserTurn {
                prompt: req.prompt.clone(),
                author: None,
                mentioned_agent_ids: Vec::new(),
                reply_to_seq: None,
                attachments,
                client_turn_id: Some(my_client_turn_id.clone()),
                display_text: None,
                initiator: Some("bot_delegation".into()),
                delivery_mode: None,
                in_reply_to_message_id: None,
                client_stream_id: None,
                client_seq: None,
                pending_attachments: Vec::new(),
            },
        }, None,None,binding.as_ref())) {
            self.deliveries.remove(&delivery_id);
            self.async_tasks.remove(&delivery_id);
            return Err(BotRouterError::Internal(error.to_string()));
        }

        let mode = req.mode;
        let target_id_c = target.id.clone();
        let target_handle_name = target.handle.clone();
        let target_display_name = target.name.clone();
        let speaker_for_room = group_room::agent_to_speaker(&target);
        let sender_session_id = req.sender_session_id.clone();
        let room_session_id_c = req.room_session_id.clone();
        let delivery_id_c = delivery_id.clone();
        let target_sid_c = target_sid.clone();
        let state_weak = self.state.clone();
        let tracked_c = tracked.clone();
        let async_tasks_c = self.async_tasks.clone();
        let requested_by_c = req.caller_principal_id.clone();
        let sender_key_c=sender_key.to_owned();

        let callback = ea_llm::Run::child(ea_llm::Purpose::Callback);
        tokio::spawn(callback.scope(async move {
            let _lease_guard = lease;
            let room_handle_opt = match (&room_session_id_c, state_weak.upgrade()) {
                (Some(rsid), Some(st)) => st.ensure_session_loaded(rsid).await,
                _ => None,
            };
            if let Some(rh) = &room_handle_opt {
                rh.emit_event_msg(EventMsg::GroupTurnStateChanged {
                    active_members: vec![GroupMemberActivity { role:None,
                        agent_id: target_id_c.clone(),
                        handle: target_handle_name.clone(),
                        name: target_display_name.clone(),
                        status: "thinking".to_string(),
                        detail: Some("Delegated by Primary Lead".to_string()),
                    }],
                });
            }

            let mut active_turn_id: Option<String> = None;
            let mut text_acc = String::new();
            let mut final_status = "completed".to_string();
            let mut final_err: Option<String> = None;

            let watch = async {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            if ev.seq <= baseline_seq {
                                continue;
                            }
                            match ev.msg {
                                EventMsg::TurnStarted {
                                    turn_id,
                                    client_turn_id,
                                    ..
                                } => {
                                    if active_turn_id.is_none()
                                        && client_turn_id.as_deref()
                                            == Some(my_client_turn_id.as_str())
                                    {
                                        active_turn_id = Some(turn_id);
                                    }
                                }
                                EventMsg::TurnCompleted { turn_id, end, .. } => {
                                    if active_turn_id.as_deref() == Some(turn_id.as_str()) {
                                        match end {
                                            TurnEndStatus::Completed => {
                                                final_status = "completed".to_string();
                                            }
                                            TurnEndStatus::Interrupted => {
                                                final_status = "interrupted".to_string();
                                            }
                                            TurnEndStatus::Failed { error } => {
                                                final_status = "failed".to_string();
                                                final_err = Some(error);
                                            }
                                        }
                                        break;
                                    }
                                }
                                EventMsg::TurnDequeued { reason, client_turn_id, .. }
                                    if reason == "cancelled" && client_turn_id.as_deref() == Some(&my_client_turn_id) =>
                                {
                                    final_status = "interrupted".into();
                                    break;
                                }
                                other => {
                                    if active_turn_id.is_some() && ev.turn_id.as_ref().is_none_or(|id| active_turn_id.as_ref() == Some(id)) {
                                        if let EventMsg::TextDelta { ref delta, .. } = other {
                                            text_acc.push_str(delta);
                                        }
                                        if let (Some(rh), Some(st)) =
                                            (&room_handle_opt, state_weak.upgrade())
                                        {
                                            if let EventMsg::ToolCallStarted { ref tool_name, .. } = other {
                                                rh.emit_event_msg(EventMsg::GroupTurnStateChanged {
                                                    active_members: vec![GroupMemberActivity { role:None,
                                                        agent_id: target_id_c.clone(),
                                                        handle: target_handle_name.clone(),
                                                        name: target_display_name.clone(),
                                                        status: "running_tool".to_string(),
                                                        detail: Some(tool_name.clone()),
                                                    }],
                                                });
                                            }
                                            group_room::bridge_worker_event_into_room(
                                                &st,
                                                rh,
                                                &target_sid_c,
                                                other,
                                                &speaker_for_room,
                                                &requested_by_c,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            final_status = "failed".to_string();
                            final_err = Some("target session channel closed".to_string());
                            break;
                        }
                    }
                }
            };
            if coordinated {
                watch.await;
            } else if tokio::time::timeout(Duration::from_secs(600), watch).await.is_err() {
                final_status = "failed".into();
                final_err = Some("target session timed out".into());
            }

            if let Some(rh) = &room_handle_opt {
                rh.emit_event_msg(EventMsg::GroupTurnStateChanged {
                    active_members: vec![GroupMemberActivity { role:None,
                        agent_id: target_id_c.clone(),
                        handle: target_handle_name.clone(),
                        name: target_display_name,
                        status: "done".to_string(),
                        detail: None,
                    }],
                });
            }

            if scoped && final_status=="completed" {
                let eligible=if let Some(st)=state_weak.upgrade(){
                    st.executions.child_finished(&delivery_id_c).await
                        && st.authorize_delivery(&delivery_id_c,&sender_key_c).is_ok()
                }else{false};
                if !eligible {
                    final_status="interrupted".into();
                    text_acc.clear();
                    final_err=Some("Delivery expired or invalidated".into());
                }
            }
            if let Some(mut row) = async_tasks_c.get_mut(&delivery_id_c) {
                row.status = final_status.clone();
                row.updated_at_ms = now_ms();
                if let Some(err) = &final_err {
                    row.prompt_summary = format!("{} · error: {err}", row.prompt_summary);
                }
            }
            let result = BotTurnResult {
                delivery_id: delivery_id_c.clone(),
                finished: true,
                status: final_status.clone(),
                reply: Some(text_acc.clone()),
                error: final_err.clone(),
            };
            let _ = tracked_c.tx.send(Some(result));

            // Async mode wakes sender at safe-point (`Steer` if active turn, `UserTurn` if idle).
            if mode == BotPromptMode::Async && (!scoped || final_status=="completed")
                && let Some(st) = state_weak.upgrade()
                && let Some(sender_h) = st.ensure_session_loaded(&sender_session_id).await
            {
                let callback = format!(
                    "<bot_reply from=\"@{}\" agent_id=\"{}\" delivery_id=\"{}\" status=\"{}\">\n{}\n</bot_reply>",
                    target_handle_name, target_id_c, delivery_id_c, final_status, text_acc
                );
                // Department callbacks must enter the durable queue even while the
                // sender is busy. Their stable delivery ID is the admission key.
                if sender_h.is_turn_active() && sender_h.meta.lock().department_id.is_none() {
                    let _ = sender_h.submit(Submission {
                        id: format!("cb_str_{delivery_id_c}"),
                        session_id: sender_session_id,
                        op: Op::Steer { message: callback, attachments: Vec::new() },
                    });
                } else {
                    let submission = Submission {
                        id: format!("cb_turn_{delivery_id_c}"),
                        session_id: sender_session_id,
                        op: Op::UserTurn {
                            prompt: callback,
                            author: None,
                            mentioned_agent_ids: Vec::new(),
                            reply_to_seq: None,
                            attachments: Vec::new(),
                            client_turn_id: None,
                            display_text: None,
                            initiator: Some("bot_callback".to_string()),
                            delivery_mode: None,
                            in_reply_to_message_id: None,
                            client_stream_id: None,
                            client_seq: None,
                            pending_attachments: Vec::new(),
                        },
                    };
                    let meta = sender_h.meta.lock().clone();
                    if let Some(agent) = meta.agent_id.as_deref().and_then(|id| st.agent_store.get(id).ok().flatten()) {
                        let mut caller = st.agent_store.resolve_principal(
                            meta.caller_id.as_deref().unwrap_or(&requested_by_c),
                        );
                        caller.display_name = target_handle_name.clone();
                        caller.employee_id.clear();
                        let _ = st.team_bot_queues.submit(
                            &st, &agent, &sender_h, &caller, submission, None,
                        );
                    } else {
                        let _ = sender_h.submit(submission);
                    }
                }
            }
        }));

        let waiting_parent = parent.clone();
        if req.mode == BotPromptMode::Blocking {
            if let Some(ref pid) = waiting_parent {
                state.executions.set_waiting_child(pid, true);
            }
            let outcome_res = self.await_turn(sender_key, &delivery_id, req.timeout_secs).await;
            if let Some(ref pid) = waiting_parent {
                state.executions.set_waiting_child(pid, false);
            }
            let outcome = outcome_res?;
            return Ok(BotSendPromptResult {
                accepted: true,
                finished: outcome.finished,
                delivery_id,
                target_agent_id: target.id,
                target_handle: target.handle,
                target_session_id: target_sid,
                reply: outcome.reply,
                error: outcome.error,
            });
        }

        Ok(BotSendPromptResult {
            accepted: true,
            finished: false,
            delivery_id,
            target_agent_id: target.id,
            target_handle: target.handle,
            target_session_id: target_sid,
            reply: None,
            error: None,
        })
    }

    async fn await_turn(
        &self,
        caller_agent_id: &str,
        delivery_id: &str,
        timeout_secs: u64,
    ) -> Result<BotTurnResult, BotRouterError> {
        let tracked = self
            .deliveries
            .get(delivery_id)
            .map(|e| e.value().clone())
            .ok_or_else(|| {
                BotRouterError::TargetNotFound(format!("Unknown delivery_id `{delivery_id}`"))
            })?;

        let state=self.upgrade_state()?;
        state.authorize_delivery(delivery_id,caller_agent_id)?;
        let mut rx = tracked.rx.clone();
        if let Some(done) = rx.borrow().clone() {
            return Ok(done);
        }

        let wait_fut = async {
            loop {
                if rx.changed().await.is_err() {
                    break;
                }
                if let Some(done) = rx.borrow().clone() {
                    return Some(done);
                }
            }
            None
        };

        match tokio::time::timeout(Duration::from_secs(timeout_secs.max(1)), wait_fut).await {
            Ok(Some(res)) => {
                state.authorize_delivery(delivery_id,caller_agent_id)?;
                Ok(res)
            },
            Ok(None) => Err(BotRouterError::Internal(
                "delivery watcher dropped before completion".to_string(),
            )),
            Err(_) => Ok(BotTurnResult {
                delivery_id: delivery_id.to_string(),
                finished: false,
                status: "pending".to_string(),
                reply: None,
                error: None,
            }),
        }
    }

    async fn get_transcript_tail(
        &self,
        caller_principal_id: &str,
        target_agent: &str,
        max_entries: usize,
    ) -> Result<Vec<BotTranscriptEntry>, BotRouterError> {
        self.transcript_offbox(caller_principal_id, target_agent, None, max_entries)
            .await
    }

    async fn transcript_offbox(
        &self,
        caller_principal_id: &str,
        target_agent: &str,
        query: Option<String>,
        limit: usize,
    ) -> Result<Vec<BotTranscriptEntry>, BotRouterError> {
        let state = self.upgrade_state()?;
        let target = self.resolve_target_agent(&state, caller_principal_id, target_agent)?;
        let sessions = state
            .session_store
            .list()
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        let matching = sessions
            .into_iter()
            .find(|s| s.agent_id.as_deref() == Some(target.id.as_str()));
        let Some(meta) = matching else {
            return Ok(Vec::new());
        };
        let rollout_path = state
            .data_dir
            .join("sessions")
            .join(&meta.session_id)
            .join("rollout.jsonl");
        let events = read_rollout_events_after(&rollout_path, 0);
        let q_lower = query.map(|s| s.to_ascii_lowercase());
        let mut entries = Vec::new();
        for ev in events {
            let entry = match &ev.msg {
                EventMsg::TurnStarted { user_prompt, .. } => Some(BotTranscriptEntry {
                    seq: ev.seq,
                    timestamp_ms: ev.timestamp_ms,
                    role: "user".to_string(),
                    speaker: None,
                    text: user_prompt.clone(),
                }),
                EventMsg::TextDelta { delta, .. } => Some(BotTranscriptEntry {
                    seq: ev.seq,
                    timestamp_ms: ev.timestamp_ms,
                    role: "assistant_delta".to_string(),
                    speaker: Some(target.handle.clone()),
                    text: delta.clone(),
                }),
                _ => None,
            };
            if let Some(item) = entry {
                if let Some(q) = &q_lower
                    && !item.text.to_ascii_lowercase().contains(q)
                {
                    continue;
                }
                entries.push(item);
            }
        }
        let keep = limit.clamp(1, 200);
        let start = entries.len().saturating_sub(keep);
        Ok(entries[start..].to_vec())
    }

    async fn send_bot_message(
        &self,
        req: BotMessageSendRequest,
    ) -> Result<BotMessageSendResult, BotRouterError> {
        let state = self.upgrade_state()?;
        crate::bot_conversations::send_bot_message(&state, req).await
    }

    async fn reply_bot_message(
        &self,
        req: BotMessageReplyRequest,
    ) -> Result<BotMessageSendResult, BotRouterError> {
        let state = self.upgrade_state()?;
        crate::bot_conversations::reply_bot_message(&state, req).await
    }

    async fn read_bot_thread(
        &self,
        req: BotThreadReadRequest,
    ) -> Result<BotConversationDetailView, BotRouterError> {
        let state = self.upgrade_state()?;
        crate::bot_conversations::read_bot_thread(&state, req).await
    }

    async fn shared_publish(
        &self,
        req: SharedPublishRequest,
    ) -> Result<SharedArtifactRef, BotRouterError> {
        let state = self.upgrade_state()?;
        crate::bot_conversations::publish_shared_artifact(&state, req).await
    }

    async fn shared_list(
        &self,
        req: SharedListRequest,
    ) -> Result<Vec<SharedEntryView>, BotRouterError> {
        let state = self.upgrade_state()?;
        crate::bot_conversations::list_shared_artifacts(&state, req).await
    }

    async fn shared_read(
        &self,
        req: SharedReadRequest,
    ) -> Result<SharedReadResponse, BotRouterError> {
        let state = self.upgrade_state()?;
        crate::bot_conversations::read_shared_artifact(&state, req).await
    }
}
