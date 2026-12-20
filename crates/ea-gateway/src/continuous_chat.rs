use std::sync::{Arc, Weak};

use axum::http::StatusCode;
use ea_core::{ClaimedInputBatch, SessionHandle, SessionInputFeed};
use ea_protocol::{
    AgentKind, AgentProfile, AttachmentRef, EventMsg, InputAttachmentState, MessageAuthor, Op,
    PendingAttachmentSpec, PrincipalRecord, SessionInputState, SessionMeta, Submission,
};
use parking_lot::Mutex;
use serde::Serialize;
use tokio::sync::watch;
use uuid::Uuid;

use crate::execution_store::{SessionInputRecord, SessionInputRecordOutcome, StoredInputPayload};
use crate::{GatewayState, WorkspaceResolver, attachments};

#[derive(Debug, Clone)]
pub(crate) struct ActiveTurnRegistration {
    pub run_id: Option<String>,
    #[allow(dead_code)]
    pub queue_id: Option<String>,
    pub principal_id: String,
    pub explicit_stopped: bool,
    pub legacy_mode: bool,
}

pub(crate) struct ContinuousSessionHub {
    pub lock: Mutex<Option<ActiveTurnRegistration>>,
    generation: watch::Sender<u64>,
}

impl Default for ContinuousSessionHub {
    fn default() -> Self {
        let (generation, _) = watch::channel(0u64);
        Self {
            lock: Mutex::new(None),
            generation,
        }
    }
}

impl ContinuousSessionHub {
    pub fn bump_wake(&self) {
        self.generation.send_modify(|g| *g = g.wrapping_add(1));
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.generation.subscribe()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SubmissionReceipt {
    pub accepted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_turn_id: Option<String>,
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<SessionInputState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    #[serde(skip)]
    pub is_duplicate: bool,
    #[serde(skip)]
    pub duplicate_event: Option<EventMsg>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubmissionRejection {
    #[serde(skip)]
    pub status: StatusCode,
    pub reason_code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_turn_id: Option<String>,
}

impl SubmissionRejection {
    pub fn new(status: StatusCode, reason_code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            status,
            reason_code: reason_code.into(),
            message: message.into(),
            client_turn_id: None,
        }
    }

    pub fn with_client_turn_id(mut self, id: Option<String>) -> Self {
        self.client_turn_id = id;
        self
    }
}

pub(crate) struct GatewaySessionInputFeed {
    state: Weak<GatewayState>,
    session_id: String,
    fallback_principal_id: String,
    hub: Arc<ContinuousSessionHub>,
}

impl GatewaySessionInputFeed {
    pub fn new(
        state: Weak<GatewayState>,
        session_id: String,
        fallback_principal_id: String,
        hub: Arc<ContinuousSessionHub>,
    ) -> Self {
        Self {
            state,
            session_id,
            fallback_principal_id,
            hub,
        }
    }

    fn revalidate(&self, state: &Arc<GatewayState>, principal: &str) -> anyhow::Result<SessionMeta> {
        state.sessions.get(&self.session_id)
            .map(|h| h.meta.lock().clone())
            .or_else(|| state.session_store.get(&self.session_id).ok().flatten())
            .filter(|meta| {
                let workspace_ok = meta.department_id.is_none() || WorkspaceResolver(state).check(meta);
                let dept_ok = state.department_access(meta, principal);
                let agent_ok = meta.agent_id.as_deref().is_none_or(|aid| {
                    let caller = state.agent_store.resolve_principal(principal);
                    state.agent_store.get(aid).ok().flatten()
                        .is_some_and(|a| a.is_visible_to_principal(&caller))
                });
                workspace_ok && dept_ok && agent_ok
            })
            .ok_or_else(|| anyhow::anyhow!("access_revoked"))
    }

    fn principal_id(&self) -> String {
        self.hub
            .lock
            .lock()
            .as_ref()
            .map(|reg| reg.principal_id.clone())
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| self.fallback_principal_id.clone())
    }
}

impl SessionInputFeed for GatewaySessionInputFeed {
    fn can_teach(&self, agent: &str, caller: &str) -> bool {
        let Some(state) = self.state.upgrade() else { return false };
        let Ok(meta) = self.revalidate(&state, caller) else { return false };
        !meta.session_id.starts_with("bcw_")
            && meta.caller_id.as_deref() == Some(caller)
            && meta.agent_id.as_deref() == Some(agent)
            && meta.agent_kind == Some(ea_protocol::AgentKind::TeamBot)
            && state.agent_store.get(agent).ok().flatten().is_some_and(|a| {
                let principal = state.agent_store.resolve_principal(caller);
                a.kind == ea_protocol::AgentKind::TeamBot && a.can_edit_memory_by(&principal)
            })
    }
    fn record_segment(&self,record:ea_core::session::SegmentRecord<'_>)->anyhow::Result<()>{
        let state=self.state.upgrade().ok_or_else(||anyhow::anyhow!("gateway_closed"))?;
        let mut db=state.executions.db.lock();
        let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now=ea_protocol::now_ms();
        let sid=&self.session_id;
        let rid=&record.run;
        let (epoch,live)=tx.query_row(
            "SELECT COALESCE(MAX(q.lease_epoch),0),COALESCE(MIN(q.lease_owner=? AND q.lease_until>? AND t.deadline>? AND t.state IN ('running','waiting_approval','waiting_child')),1)
             FROM queue_entries q JOIN task_runs t USING(run_id) WHERE q.run_id=? AND t.session_id=?",
            rusqlite::params![state.executions.owner,now,now,rid,sid],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,bool>(1)?)))?;
        if matches!(record.phase,"dispatch"|"handoff"){anyhow::ensure!(live,"lease_expired");}
        let changed=tx.execute("INSERT INTO task_segments VALUES(?1,?2,?3,?4,?5,?6,
            (SELECT COALESCE(MAX(server_seq),0) FROM session_inputs WHERE run_id=?3 AND session_id=?4 AND state IN ('consumed','completed')),?7,?8,?9,?10)
            ON CONFLICT(session_id,run_id,segment_no) DO UPDATE SET checkpoint_revision=excluded.checkpoint_revision,
            phase=excluded.phase,usage_json=excluded.usage_json,input_seq=excluded.input_seq,updated_at_ms=excluded.updated_at_ms
            WHERE task_segments.checkpoint_revision<excluded.checkpoint_revision AND task_segments.lease_epoch=excluded.lease_epoch AND task_segments.business_task_id=excluded.business_task_id",
            rusqlite::params![record.task,record.root,rid,sid,record.budget.segment,record.revision,epoch,record.phase,serde_json::to_string(record.budget)?,now])?;
        anyhow::ensure!(changed==1,"stale_checkpoint");
        // Release pending intents only for this run and only before any possible write.
        for action in record.skipped {
            tx.execute("DELETE FROM task_action_receipts WHERE session_id=? AND business_task_id=?
                AND action_key=? AND run_id=? AND receipt_digest IS NULL",
                rusqlite::params![sid,record.task,action,rid])?;
        }
        for (action,receipt) in record.receipts {
            let changed=tx.execute("INSERT INTO task_action_receipts VALUES(?,?,?,?,?,?)
                ON CONFLICT(session_id,business_task_id,action_key) DO UPDATE SET receipt_digest=COALESCE(task_action_receipts.receipt_digest,excluded.receipt_digest),updated_at_ms=excluded.updated_at_ms
                WHERE task_action_receipts.run_id=excluded.run_id",rusqlite::params![sid,record.task,action,rid,receipt,now])?;
            anyhow::ensure!(changed==1,"effect_needs_review");
        }
        tx.commit()?;
        Ok(())
    }
    fn subscribe_generation(&self) -> watch::Receiver<u64> {
        self.hub.subscribe()
    }

    fn has_pending(&self) -> bool {
        let Some(state) = self.state.upgrade() else {
            return false;
        };
        let principal = self.principal_id();
        if principal.is_empty() {
            return false;
        }
        state
            .executions
            .has_unconsumed_inputs_or_ready_attachments(&self.session_id, &principal)
    }

    fn claim_pending(
        &self,
        run_id: Option<&str>,
        step: u32,
        skip_client_message_id: Option<&str>,
    ) -> anyhow::Result<ClaimedInputBatch> {
        let Some(state) = self.state.upgrade() else {
            return Ok(ClaimedInputBatch::default());
        };
        let principal = self.principal_id();
        if principal.is_empty() {
            return Ok(ClaimedInputBatch::default());
        }
        self.revalidate(&state,&principal)?;
        state
            .executions
            .claim_unconsumed_inputs(&self.session_id, &principal, run_id, step, skip_client_message_id)

    }

    fn try_finish_or_claim(
        &self,
        run_id: Option<&str>,
        step: u32,
        allow_continue: bool,
    ) -> anyhow::Result<Option<ClaimedInputBatch>> {
        let state = self.state.upgrade().ok_or_else(||anyhow::anyhow!("gateway_closed"))?;
        let mut guard = self.hub.lock.lock();
        let principal = guard
            .as_ref()
            .map(|r| r.principal_id.clone())
            .unwrap_or_else(|| self.fallback_principal_id.clone());
        let reg_allows = guard
            .as_ref()
            .is_some_and(|reg| !reg.explicit_stopped && !reg.legacy_mode);

        if allow_continue && reg_allows && !principal.is_empty() {
            self.revalidate(&state,&principal)?;
            let batch = state.executions.claim_unconsumed_inputs(
                    &self.session_id,
                    &principal,
                    run_id,
                    step,
                    None,
                )?;
            if !batch.is_empty()
            {
                return Ok(Some(batch));
            }
        }

        if !principal.is_empty() {
            state
                .executions
                .complete_session_inputs_for_run(&self.session_id, &principal, run_id)?;
        }
        *guard = None;
        Ok(None)
    }

    fn invalidate_pending_approvals(&self, reason: &str) -> Vec<String> {
        let Some(state) = self.state.upgrade() else {
            return Vec::new();
        };
        state
            .executions
            .invalidate_pending_approvals_for_session(&self.session_id, reason)
            .unwrap_or_default()
    }

    fn on_turn_aborted(&self, run_id: Option<&str>, cancelled: bool) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let mut guard = self.hub.lock.lock();
        let principal = guard
            .as_ref()
            .map(|r| r.principal_id.clone())
            .unwrap_or_else(|| self.fallback_principal_id.clone());
        *guard = None;
        if !principal.is_empty() && let Some(run)=run_id {
            // The model may already have observed these messages. Keep the payload
            // for review without silently dispatching the action a second time.
            if let Err(err)=state.executions.db.lock().execute(
                "UPDATE session_inputs SET state=?1,reason_code=?2,updated_at_ms=?3 WHERE session_id=?4 AND principal_id=?5 AND run_id=?6 AND state='consumed'",
                rusqlite::params![if cancelled{"cancelled"}else{"rejected"},if cancelled{"stopped"}else{"claimed_needs_review"},ea_protocol::now_ms(),self.session_id,principal,run]){
                tracing::error!(%err,"input disposition failed");
            }
        }
        if cancelled && !principal.is_empty() {
            let _ = state
                .executions
                .cancel_unconsumed_inputs_for_session(&self.session_id, &principal);
        }
    }
}

pub(crate) fn receipt_from_record(record: &SessionInputRecord) -> SubmissionReceipt {
    SubmissionReceipt {
        accepted: true,
        client_turn_id: Some(record.client_message_id.clone()),
        session_id: record.session_id.clone(),
        server_seq: Some(record.server_seq),
        state: Some(record.state),
        run_id: record.run_id.clone(),
        reason_code: record.reason_code.clone(),
        is_duplicate: false,
        duplicate_event: None,
    }
}

fn input_accepted_msg(
    record: &SessionInputRecord,
    prompt: String,
    attachments: Vec<AttachmentRef>,
    pending_attachments: Vec<PendingAttachmentSpec>,
    author: Option<MessageAuthor>,
) -> EventMsg {
    EventMsg::InputAccepted {
        client_turn_id: record.client_message_id.clone(),
        session_id: record.session_id.clone(),
        server_seq: record.server_seq,
        state: record.state,
        run_id: record.run_id.clone(),
        reason_code: record.reason_code.clone(),
        client_stream_id: record.client_stream_id.clone(),
        client_seq: record.client_seq.and_then(|v| u64::try_from(v).ok()),
        prompt,
        attachments,
        pending_attachments,
        author,
    }
}

impl GatewayState {
    pub(crate) fn session_hub(&self, session_id: &str) -> Arc<ContinuousSessionHub> {
        self.session_hubs
            .entry(session_id.to_string())
            .or_default()
            .clone()
    }

    pub(crate) fn build_input_feed(&self, meta: &SessionMeta) -> Arc<dyn SessionInputFeed> {
        let hub = self.session_hub(&meta.session_id);
        Arc::new(GatewaySessionInputFeed::new(
            self.self_weak.clone(),
            meta.session_id.clone(),
            meta.caller_id.clone().unwrap_or_default(),
            hub,
        ))
    }

    pub(crate) fn clear_session_hub_if_stopped(&self, session_id: &str, cancel_inputs: bool) {
        if let Some(hub) = self.session_hubs.get(session_id).map(|h| h.clone()) {
            let mut guard = hub.lock.lock();
            let principal = guard.as_ref().map(|r| r.principal_id.clone());
            *guard = None;
            drop(guard);
            if cancel_inputs && let Some(principal_id) = principal.filter(|p| !p.is_empty()) {
                let _ = self
                    .executions
                    .cancel_unconsumed_inputs_for_session(session_id, &principal_id);
            }
            hub.bump_wake();
        }
    }

    pub(crate) fn mark_session_hub_stopped(&self, session_id: &str, caller_id: &str) {
        let hub = self.session_hub(session_id);
        let mut guard = hub.lock.lock();
        if let Some(reg) = guard.as_mut() {
            reg.explicit_stopped = true;
        }
        *guard = None;
        drop(guard);
        let _ = self
            .executions
            .cancel_unconsumed_inputs_for_session(session_id, caller_id);
        hub.bump_wake();
    }

    pub(crate) fn submit_continuous_user_turn(
        self: &Arc<Self>,
        handle: &SessionHandle,
        caller: &PrincipalRecord,
        bound_agent: Option<&AgentProfile>,
        meta: &SessionMeta,
        mut sub: Submission,
    ) -> Result<SubmissionReceipt, SubmissionRejection> {
        let Op::UserTurn {
            ref prompt,
            ref author,
            ref mentioned_agent_ids,
            reply_to_seq,
            ref attachments,
            ref mut client_turn_id,
            ref display_text,
            ref initiator,
            ref client_stream_id,
            client_seq,
            ref pending_attachments,
            ..
        } = sub.op
        else {
            return Err(SubmissionRejection::new(
                StatusCode::BAD_REQUEST,
                "invalid_input",
                "Expected user_turn op",
            ));
        };

        if prompt.trim().is_empty() && attachments.is_empty() && pending_attachments.is_empty() {
            return Err(SubmissionRejection::new(
                StatusCode::BAD_REQUEST,
                "empty_input",
                "Prompt or attachment is required",
            ));
        }

        if pending_attachments.len() > 32
            || pending_attachments
                .iter()
                .any(|p| p.attachment_id.trim().is_empty() || p.filename.trim().is_empty())
        {
            return Err(SubmissionRejection::new(
                StatusCode::BAD_REQUEST,
                "invalid_input",
                "Invalid pending attachment metadata",
            ));
        }

        let resolved_client_id = client_turn_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                if !sub.id.trim().is_empty() {
                    sub.id.clone()
                } else {
                    format!("msg_{}", Uuid::new_v4().simple())
                }
            });
        if resolved_client_id.len() > 256 {
            return Err(SubmissionRejection::new(
                StatusCode::BAD_REQUEST,
                "invalid_input",
                "client_turn_id exceeds 256 characters",
            )
            .with_client_turn_id(Some(resolved_client_id)));
        }
        *client_turn_id = Some(resolved_client_id.clone());
        sub.session_id.clone_from(&meta.session_id);

        let payload = StoredInputPayload {
            prompt: prompt.clone(),
            mentioned_agent_ids: mentioned_agent_ids.clone(),
            reply_to_seq,
            display_text: display_text.clone(),
            initiator: initiator.clone(),
            author: author.clone(),
        };
        let prompt_clone = prompt.clone();
        let atts_clone = attachments.clone();
        let pending_clone = pending_attachments.clone();
        let author_clone = author.clone();
        let client_stream_clone = client_stream_id.clone();

        let hub = self.session_hub(&meta.session_id);
        let mut guard = hub.lock.lock();
        if let Some(existing) = guard.as_ref()
            && !existing.explicit_stopped
            && !existing.legacy_mode
        {
            if existing.principal_id != caller.id {
                return Err(SubmissionRejection::new(
                    StatusCode::FORBIDDEN,
                    "forbidden_other_user_run",
                    "Cannot inject into another employee's active task",
                )
                .with_client_turn_id(Some(resolved_client_id)));
            }
            let existing_run_id = existing.run_id.clone();
            let reason_code = if bound_agent
                .is_some_and(|a| a.kind == AgentKind::TeamBot && meta.source_repo_cwd.is_none())
                && self.team_bot_queues.lane_busy_for_meta(meta)
                && !self
                    .team_bot_queues
                    .active_in_session(&meta.agent_id.clone().unwrap_or_default(), &meta.session_id)
            {
                Some("queued_behind_own_pending".to_string())
            } else {
                None
            };
            let outcome = self
                .executions
                .record_session_input(
                    &caller.id,
                    &meta.session_id,
                    &resolved_client_id,
                    client_stream_clone.as_deref(),
                    client_seq,
                    &payload,
                    &atts_clone,
                    &pending_clone,
                    SessionInputState::Attached,
                    existing_run_id.as_deref(),
                    reason_code.as_deref(),
                )
                .map_err(|e| {
                    SubmissionRejection::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "persistence_error",
                        e.to_string(),
                    )
                    .with_client_turn_id(Some(resolved_client_id.clone()))
                })?;

            return match outcome {
                SessionInputRecordOutcome::Conflict => Err(SubmissionRejection::new(
                    StatusCode::CONFLICT,
                    "request_key_conflict",
                    "request_key_conflict",
                )
                .with_client_turn_id(Some(resolved_client_id))),
                SessionInputRecordOutcome::Duplicate(rec) => {
                    let mut receipt = receipt_from_record(&rec);
                    receipt.is_duplicate = true;
                    receipt.duplicate_event = Some(input_accepted_msg(
                        &rec,
                        prompt_clone,
                        atts_clone,
                        pending_clone,
                        author_clone,
                    ));
                    Ok(receipt)
                }
                SessionInputRecordOutcome::Inserted(rec) => {
                    drop(guard);
                    hub.bump_wake();
                    handle.emit_event_msg(input_accepted_msg(
                        &rec,
                        prompt_clone,
                        atts_clone,
                        pending_clone,
                        author_clone,
                    ));
                    Ok(receipt_from_record(&rec))
                }
            };
        }

        let is_team_bot_lane = bound_agent
            .is_some_and(|a| a.kind == AgentKind::TeamBot && meta.source_repo_cwd.is_none());
        let purpose = ea_llm::Run::current().map_or(ea_llm::Purpose::Main, |r| r.context.purpose);
        let mut run = if purpose == ea_llm::Purpose::Delegation {
            ea_llm::Run::current().expect("delegation scope")
        } else {
            ea_llm::Run::child(purpose)
        };
        run.context.session_id = Some(meta.session_id.clone());
        run.context.principal_id = Some(caller.id.clone());
        run.context.agent_id = meta.agent_id.clone();
        let initial_run_id = run.context.run_id.to_string();
        let reason_code = if is_team_bot_lane && self.team_bot_queues.lane_busy_for_meta(meta) {
            Some("waiting_bot_busy".to_string())
        } else {
            None
        };

        let outcome = self
            .executions
            .record_session_input(
                &caller.id,
                &meta.session_id,
                &resolved_client_id,
                client_stream_clone.as_deref(),
                client_seq,
                &payload,
                &atts_clone,
                &pending_clone,
                SessionInputState::Received,
                Some(&initial_run_id),
                reason_code.as_deref(),
            )
            .map_err(|e| {
                SubmissionRejection::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "persistence_error",
                    e.to_string(),
                )
                .with_client_turn_id(Some(resolved_client_id.clone()))
            })?;

        match outcome {
            SessionInputRecordOutcome::Conflict => Err(SubmissionRejection::new(
                StatusCode::CONFLICT,
                "request_key_conflict",
                "request_key_conflict",
            )
            .with_client_turn_id(Some(resolved_client_id))),
            SessionInputRecordOutcome::Duplicate(rec) => {
                let mut receipt = receipt_from_record(&rec);
                receipt.is_duplicate = true;
                receipt.duplicate_event = Some(input_accepted_msg(
                    &rec,
                    prompt_clone,
                    atts_clone,
                    pending_clone,
                    author_clone,
                ));
                Ok(receipt)
            }
            SessionInputRecordOutcome::Inserted(rec) => {
                if is_team_bot_lane {
                    let agent = bound_agent.expect("is_team_bot_lane checked");
                    match self.team_bot_queues.submit_with_run(
                        self,
                        agent,
                        handle,
                        caller,
                        sub,
                        Some(run),
                    ) {
                        Ok((queue_id, actual_run_id)) => {
                            *guard = Some(ActiveTurnRegistration {
                                run_id: Some(actual_run_id),
                                queue_id: Some(queue_id),
                                principal_id: caller.id.clone(),
                                explicit_stopped: false,
                                legacy_mode: false,
                            });
                        }
                        Err(err) => {
                            let _ = self.executions.update_session_input_routing(
                                &caller.id,
                                &meta.session_id,
                                &resolved_client_id,
                                SessionInputState::Rejected,
                                None,
                                Some("queue_submit_failed"),
                            );
                            return Err(SubmissionRejection::new(
                                StatusCode::INTERNAL_SERVER_ERROR,
                                "queue_submit_failed",
                                err.to_string(),
                            )
                            .with_client_turn_id(Some(resolved_client_id)));
                        }
                    }
                } else {
                    *guard = Some(ActiveTurnRegistration {
                        run_id: Some(initial_run_id),
                        queue_id: None,
                        principal_id: caller.id.clone(),
                        explicit_stopped: false,
                        legacy_mode: false,
                    });
                    if let Err(err) = run.enter(|| handle.submit(sub)) {
                        *guard = None;
                        let _ = self.executions.update_session_input_routing(
                            &caller.id,
                            &meta.session_id,
                            &resolved_client_id,
                            SessionInputState::Rejected,
                            None,
                            Some("actor_stopped"),
                        );
                        return Err(SubmissionRejection::new(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "actor_stopped",
                            err.to_string(),
                        )
                        .with_client_turn_id(Some(resolved_client_id)));
                    }
                }
                drop(guard);
                handle.emit_event_msg(input_accepted_msg(
                    &rec,
                    prompt_clone,
                    atts_clone,
                    pending_clone,
                    author_clone,
                ));
                Ok(receipt_from_record(&rec))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn handle_attachment_ready(
        self: &Arc<Self>,
        handle: &SessionHandle,
        caller: &PrincipalRecord,
        meta: &SessionMeta,
        client_turn_id: &str,
        attachment_id: &str,
        state: InputAttachmentState,
        attachment: Option<AttachmentRef>,
        error: Option<String>,
    ) -> Result<(), SubmissionRejection> {
        let resolved_attachment = match (state, attachment) {
            (InputAttachmentState::Ready, Some(att)) => {
                let mut list = vec![att];
                let validated = attachments::resolve_turn_attachments(
                    &self.data_dir,
                    &meta.session_id,
                    &list,
                )
                .map_err(|msg| {
                    SubmissionRejection::new(StatusCode::BAD_REQUEST, "invalid_attachment", msg)
                        .with_client_turn_id(Some(client_turn_id.to_string()))
                })?;
                list = validated;
                list.into_iter().next()
            }
            (InputAttachmentState::Ready, None) => {
                return Err(SubmissionRejection::new(
                    StatusCode::BAD_REQUEST,
                    "invalid_attachment",
                    "Attachment reference is required when state=ready",
                )
                .with_client_turn_id(Some(client_turn_id.to_string())));
            }
            (_, opt) => opt,
        };

        let outcome = self
            .executions
            .update_session_input_attachment(
                &caller.id,
                &meta.session_id,
                client_turn_id,
                attachment_id,
                state,
                resolved_attachment.as_ref(),
                error.as_deref(),
            )
            .map_err(|e| {
                SubmissionRejection::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "persistence_error",
                    e.to_string(),
                )
            })?
            .ok_or_else(|| {
                SubmissionRejection::new(
                    StatusCode::NOT_FOUND,
                    "input_or_attachment_not_found",
                    "Pending message attachment slot not found",
                )
            })?;

        handle.emit_event_msg(EventMsg::InputAttachmentUpdated {
            client_turn_id: client_turn_id.to_string(),
            session_id: meta.session_id.clone(),
            attachment_id: attachment_id.to_string(),
            state,
            attachment: outcome.attachment.clone(),
            error: outcome.error.clone(),
        });

        let hub = self.session_hub(&meta.session_id);
        let is_active_now = {
            let guard = hub.lock.lock();
            guard
                .as_ref()
                .is_some_and(|reg| !reg.explicit_stopped && reg.principal_id == caller.id)
        };
        if is_active_now {
            hub.bump_wake();
            return Ok(());
        }

        // If the original turn already finished while this file was uploading, deliver the ready
        // attachment automatically in a seamless follow-up turn.
        if state == InputAttachmentState::Ready
            && outcome.input_state == SessionInputState::Completed
            && let Some(att) = outcome.attachment
        {
            let bound_agent = meta
                .agent_id
                .as_deref()
                .and_then(|aid| self.agent_store.get(aid).ok().flatten());
            let follow_id = format!("att_{client_turn_id}_{attachment_id}");
            let follow_sub = Submission {
                id: format!("sub_{}", Uuid::new_v4().simple()),
                session_id: meta.session_id.clone(),
                op: Op::UserTurn {
                    prompt: format!(
                        "Attached file `{}` from an earlier message finished uploading.",
                        att.filename
                    ),
                    author: outcome.input_payload.author.clone(),
                    mentioned_agent_ids: outcome.input_payload.mentioned_agent_ids.clone(),
                    reply_to_seq: outcome.input_payload.reply_to_seq,
                    attachments: vec![att],
                    client_turn_id: Some(follow_id),
                    display_text: None,
                    initiator: outcome.input_payload.initiator.clone(),
                    delivery_mode: None,
                    in_reply_to_message_id: None,
                    client_stream_id: None,
                    client_seq: None,
                    pending_attachments: Vec::new(),
                },
            };
            let _ = self.submit_continuous_user_turn(
                handle,
                caller,
                bound_agent.as_ref(),
                meta,
                follow_sub,
            );
        }
        Ok(())
    }
}
