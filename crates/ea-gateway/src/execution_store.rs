//! Durable admission and fenced transitions. Live handles are never serialized.
use ea_core::{ClaimedInputBatch, NewlyReadyAttachment, PendingUserInput};
use ea_protocol::{
    AttachmentRef, InputAttachmentState, MessageAuthor, Op, PendingAttachmentSpec,
    SessionInputState, SessionMeta, Submission, now_ms,
};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StoredInputPayload {
    pub prompt: String,
    #[serde(default)]
    pub mentioned_agent_ids: Vec<String>,
    #[serde(default)]
    pub reply_to_seq: Option<u64>,
    #[serde(default)]
    pub display_text: Option<String>,
    #[serde(default)]
    pub initiator: Option<String>,
    #[serde(default)]
    pub author: Option<MessageAuthor>,
}

#[derive(Debug, Clone)]
pub(crate) struct SessionInputRecord {
    #[allow(dead_code)]
    pub principal_id: String,
    pub session_id: String,
    pub client_message_id: String,
    pub client_stream_id: Option<String>,
    pub client_seq: Option<i64>,
    pub server_seq: u64,
    pub state: SessionInputState,
    pub run_id: Option<String>,
    pub reason_code: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum SessionInputRecordOutcome {
    Inserted(SessionInputRecord),
    Duplicate(SessionInputRecord),
    Conflict,
}

#[derive(Debug, Clone)]
pub(crate) struct UpdatedAttachmentOutcome {
    #[allow(dead_code)]
    pub state: InputAttachmentState,
    pub attachment: Option<AttachmentRef>,
    pub error: Option<String>,
    pub input_state: SessionInputState,
    #[allow(dead_code)]
    pub input_run_id: Option<String>,
    pub input_payload: StoredInputPayload,
}

fn parse_input_state(raw: &str) -> SessionInputState {
    match raw {
        "received" => SessionInputState::Received,
        "attached" => SessionInputState::Attached,
        "consumed" => SessionInputState::Consumed,
        "completed" => SessionInputState::Completed,
        "rejected" => SessionInputState::Rejected,
        "cancelled" => SessionInputState::Cancelled,
        _ => SessionInputState::Received,
    }
}

fn input_state_str(state: SessionInputState) -> &'static str {
    match state {
        SessionInputState::Received => "received",
        SessionInputState::Attached => "attached",
        SessionInputState::Consumed => "consumed",
        SessionInputState::Completed => "completed",
        SessionInputState::Rejected => "rejected",
        SessionInputState::Cancelled => "cancelled",
    }
}

fn parse_attachment_state(raw: &str) -> InputAttachmentState {
    match raw {
        "uploading" => InputAttachmentState::Uploading,
        "ready" => InputAttachmentState::Ready,
        "failed" => InputAttachmentState::Failed,
        "removed" => InputAttachmentState::Removed,
        _ => InputAttachmentState::Uploading,
    }
}

fn attachment_state_str(state: InputAttachmentState) -> &'static str {
    match state {
        InputAttachmentState::Uploading => "uploading",
        InputAttachmentState::Ready => "ready",
        InputAttachmentState::Failed => "failed",
        InputAttachmentState::Removed => "removed",
    }
}

pub(crate) struct ExecutionStore {
    pub db: Mutex<Connection>,
    pub(super) settled: tokio::sync::Notify,
    pub recovered: tokio::sync::OnceCell<()>,
    pub(super) owner: String,
}
pub(crate) fn request_key(sub: &Submission) -> Option<String> {
    if matches!(sub.op, Op::Steer { .. }) {
        return Some(sub.id.clone());
    }
    let Op::UserTurn { client_turn_id, .. } = &sub.op else {
        return None;
    };
    Some(
        client_turn_id
            .as_deref()
            .filter(|k| !k.trim().is_empty())
            .unwrap_or(&sub.id)
            .to_owned(),
    )
}
fn attachment_hashes(sid:&str,items:&[AttachmentRef])->anyhow::Result<String>{
    let mut hash=blake3::Hasher::new();
    for item in items{
        let p=std::path::Path::new(&item.storage_path);
        let meta=std::fs::symlink_metadata(p)?;
        anyhow::ensure!(sid==item.session_id && meta.is_file() && meta.len()==item.byte_size,"attachment_invalid");
        hash.update(item.attachment_id.as_bytes());
        hash.update_reader(std::fs::File::open(p)?)?;
    }
    Ok(hash.finalize().to_hex().to_string())
}
pub(crate) enum Acceptance {
    Created(String),
    Existing(String),
}

impl ExecutionStore {

    pub fn open(path: &std::path::Path) -> anyhow::Result<Self> {
        let mut db = xai_sqlite_journal::JournalMode::for_db_path(path).open(path)?;
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = tx.execute("DROP TRIGGER IF EXISTS record_run_transition", []);
        tx.execute_batch(include_str!("execution.sql"))?;
        tx.execute_batch(include_str!("desktop.sql"))?;
        for stmt in [
            "ALTER TABLE approval_requests ADD COLUMN category TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE approval_requests ADD COLUMN action_summary TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE approval_requests ADD COLUMN baseline_digest TEXT",
            "ALTER TABLE approval_requests ADD COLUMN reconstructible_json TEXT",
        ] {
            let _ = tx.execute(stmt, []);
        }
        tx.execute("UPDATE desktop_requests SET state='quarantined' WHERE state IN ('reserving','active','releasing')",[])?;
        tx.execute("UPDATE desktop_hosts SET state='offline' WHERE state='ready'",[])?;
        tx.execute("UPDATE task_runs SET state='needs_review', revision=revision+1 WHERE state='queued' AND run_id IN (SELECT run_id FROM unresolved_computer_runs)",[])?;
        // Only single, private, read-only tasks may resume automatically.
        // Other lanes use their own fenced queue and reconciliation service.
        tx.execute("UPDATE session_inputs AS i SET state='received',reason_code='recover_read_only'
            WHERE state='consumed' AND consumed_step=0 AND run_id IS NOT NULL AND attachments_json='[]'
              AND pending_attachment_count=0 AND created_at_ms>?1
              AND NOT EXISTS(SELECT 1 FROM task_runs t WHERE t.run_id=i.run_id)
              AND NOT EXISTS(SELECT 1 FROM session_input_attachments a WHERE a.session_id=i.session_id AND a.client_message_id=i.client_message_id)
              AND NOT EXISTS(SELECT 1 FROM session_inputs j WHERE j.session_id=i.session_id AND j.server_seq<>i.server_seq AND (j.run_id=i.run_id OR j.server_seq>i.server_seq))
              AND NOT EXISTS(SELECT 1 FROM task_action_receipts a WHERE a.run_id=i.run_id)
              AND EXISTS(SELECT 1 FROM task_segments s WHERE s.session_id=i.session_id AND s.run_id=i.run_id AND s.root_run_id=i.run_id AND s.phase='returned' AND s.input_seq=i.server_seq
                  AND s.segment_no BETWEEN 1 AND 4
                  AND s.segment_no=(SELECT MAX(prev.segment_no) FROM task_segments prev WHERE prev.run_id=i.run_id)
                  AND s.segment_no=(SELECT COUNT(*) FROM task_segments prev WHERE prev.run_id=i.run_id AND prev.session_id=i.session_id)
                  AND NOT EXISTS(SELECT 1 FROM task_segments older WHERE older.run_id=i.run_id AND older.segment_no<s.segment_no AND older.phase<>'handoff'))",[now_ms()-3_600_000])?;
        tx.execute("UPDATE session_inputs AS i SET state='received',reason_code='recover_unseen'
            WHERE state='consumed' AND reason_code='claimed_before_snapshot' AND created_at_ms>?1
              AND NOT EXISTS(SELECT 1 FROM task_runs t WHERE t.run_id=i.run_id)
              AND NOT EXISTS(SELECT 1 FROM task_segments s WHERE s.run_id=i.run_id)",[now_ms()-3_600_000])?;
        tx.execute("UPDATE session_inputs SET reason_code='claimed_needs_review',state='rejected',updated_at_ms=? WHERE state='consumed' AND NOT EXISTS(SELECT 1 FROM task_runs t WHERE t.run_id=session_inputs.run_id AND t.state='queued')",[now_ms()])?;
        // Classify the entire restart batch before a text turn can claim later
        // attachments. Never invalidate unrelated messages in the same session.
        tx.execute("UPDATE session_inputs SET state='rejected',reason_code='attachment_revalidation_required',updated_at_ms=? WHERE state IN ('received','attached')
            AND (pending_attachment_count>0 OR EXISTS(SELECT 1 FROM session_input_attachments a WHERE a.session_id=session_inputs.session_id AND a.principal_id=session_inputs.principal_id AND a.client_message_id=session_inputs.client_message_id AND a.state IN ('ready','uploading')))",[now_ms()])?;
        let mut query=tx.prepare("SELECT i.session_id,i.principal_id,i.client_message_id,i.attachments_json,d.digest FROM session_inputs i LEFT JOIN input_file_digests d USING(session_id,principal_id,client_message_id) WHERE i.state IN ('received','attached') AND i.attachments_json!='[]'")?;
        let rows=query.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,Option<String>>(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        drop(query);
        for (sid,pid,mid,json,expected) in rows {
            let valid=serde_json::from_str::<Vec<AttachmentRef>>(&json).ok().and_then(|items|{
                let resolved=crate::attachments::resolve_turn_attachments(path.parent()?,&sid,&items).ok()?;
                if resolved!=items{return None;}
                attachment_hashes(&sid,&resolved).ok()
            });
            if valid.is_none() || valid!=expected{
                tx.execute("UPDATE session_inputs SET state='rejected',reason_code='attachment_revalidation_required',updated_at_ms=? WHERE session_id=? AND principal_id=? AND client_message_id=?",params![now_ms(),sid,pid,mid])?;
            }
        }
        // Only never-started inputs are safe to replay. An interrupted write or a
        // lost approval channel needs reconciliation before any further execution.
        tx.execute("UPDATE task_runs SET state='needs_review', revision=revision+1, updated_at_ms=? WHERE state IN ('accepted','running','waiting_approval','waiting_child','verifying') OR (state='queued' AND deadline<=?)",params![now_ms(),now_ms()])?;
        tx.execute(
            "UPDATE run_links SET kind='uncertain' WHERE kind='steer'",
            [],
        )?;
        tx.execute(
            "UPDATE connector_receipts SET status='unknown' WHERE status='in_flight'",
            [],
        )?;
        tx.commit()?;
        Ok(Self {
            db: Mutex::new(db),
            owner: Uuid::new_v4().to_string(),
            settled: Default::default(),
            recovered: Default::default(),
        })
    }
    pub fn retain_session(&self, id: &str) -> bool {
        self.db.lock().query_row("SELECT EXISTS(SELECT 1 FROM task_runs r WHERE session_id=? AND
 (state IN ('accepted','queued','running','waiting_approval','needs_review') OR EXISTS(SELECT 1 FROM delivery_outbox o WHERE o.run_id=r.run_id AND o.state='pending')))",[id],|r|r.get(0)).unwrap_or(true)
    }
    pub fn lookup(&self, sid: &str, actor: &str, key: &str) -> Option<String> {
        self.lookup_by_source(sid, actor, "human", key)
    }
    pub fn lookup_by_source(&self, sid: &str, actor: &str, source: &str, key: &str) -> Option<String> {
        self.db.lock().query_row(
            "SELECT run_id FROM task_runs WHERE session_id=? AND requester_id=? AND source=? AND request_key=?",
            params![sid, actor, source, key],
            |r| r.get(0),
        ).ok()
    }
    pub fn run_state_by_id(&self, run_id: &str) -> Option<String> {
        self.db
            .lock()
            .query_row("SELECT state FROM task_runs WHERE run_id=?", [run_id], |r| r.get(0))
            .ok()
    }
    pub(crate) fn lane_id_for(meta: &SessionMeta) -> String {
        if meta.department_id.is_some() && meta.mode == ea_protocol::AgentMode::Plan {
            format!("{}:ro:{}", meta.agent_id.as_deref().unwrap_or(""), meta.session_id)
        } else {
            meta.agent_id.clone().unwrap_or_default()
        }
    }
    pub fn duplicate_input(
        &self,
        sid: &str,
        caller: &str,
        sub: &Submission,
    ) -> anyhow::Result<bool> {
        let key = request_key(sub).ok_or_else(|| anyhow::anyhow!("Missing request key"))?;
        let previous=self.db.lock().query_row(
            "SELECT input_digest FROM task_runs WHERE session_id=? AND requester_id=? AND source='human' AND request_key=?",
            params![sid,caller,key],|r|r.get::<_,String>(0)).optional()?;
        let Some(previous) = previous else {
            return Ok(false);
        };
        anyhow::ensure!(
            previous
                == blake3::hash(&serde_json::to_vec(&sub.op)?)
                    .to_hex()
                    .as_str(),
            "request_key_conflict"
        );
        Ok(true)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn accept(
        &self,
        meta: &SessionMeta,
        caller: &str,
        sub: &Submission,
        queue: &str,
        run: &ea_llm::Run,
        source: &str,
        parent: Option<&str>,
        delegation: Option<&crate::run_deliveries::Delegation<'_>>,
        inbox: Option<&crate::bot_delivery_projection::InboxAdmission<'_>>,
        limits: crate::collaboration::Limits,
    ) -> anyhow::Result<Acceptance> {
        let key = request_key(sub).ok_or_else(|| anyhow::anyhow!("Missing request key"))?;
        anyhow::ensure!(
            !key.trim().is_empty() && key.len() <= 256,
            "Invalid request key"
        );
        let digest = blake3::hash(&serde_json::to_vec(&sub.op)?)
            .to_hex()
            .to_string();
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((previous,id)) = tx.query_row(
            "SELECT input_digest,run_id FROM task_runs WHERE session_id=? AND requester_id=? AND source=? AND request_key=?",
            params![meta.session_id,caller,source,key],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))
        ).optional()? {
            anyhow::ensure!(previous==digest,"request_key_conflict");
            if let Some(inbox)=inbox { inbox.bind(&tx,&id,sub)?; }
            tx.commit()?;
            return Ok(Acceptance::Existing(id));
        }
        if meta.session_id.starts_with("wfs_rd_") {
            let active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM rd_gate_sessions s JOIN rd_pipeline_runs p USING(workflow_run_id)
                JOIN workflow_runs w USING(workflow_run_id) WHERE s.session_id=? AND p.verdict='running' AND w.state='running'
                AND p.department_id=? AND p.requester_id=?)",params![meta.session_id,meta.department_id,caller],|r|r.get(0))?;
            anyhow::ensure!(active, "stale pipeline gate");
        }
        let id = run.context.run_id.to_string();
        let now = now_ms();
        tx.execute("INSERT INTO task_runs(run_id,root_run_id,task_id,session_id,requester_id,agent_id,department_id,project_id,source,request_key,input_digest,payload_json,state,deadline,created_at_ms,updated_at_ms)
 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",params![id,run.context.root_run_id.to_string(),meta.task_id,meta.session_id,caller,meta.agent_id,meta.department_id,meta.project_id,source,key,digest,serde_json::to_string(sub)?,if parent.is_some() {"accepted"} else {"queued"},now+3600000,now,now])?;
        tx.execute(
            "INSERT INTO queue_entries(queue_id,run_id,lane_id) VALUES(?,?,?)",
            params![queue, id, Self::lane_id_for(meta)],
        )?;
        if let Some(inbox)=inbox {inbox.bind(&tx,&id,sub)?;}
        if let Some(link) = delegation {
            link.bind(&tx, &id, &self.owner)?;
        } else if source == "callback" {
            crate::run_deliveries::bind_callback(&tx, &id, &key)?;
        }
        if let Some(parent) = parent {
            let linked=tx.execute("INSERT INTO run_links(run_id,parent_run_id,kind)
                SELECT ?1,r.run_id,'steer' FROM task_runs r JOIN queue_entries q USING(run_id)
                WHERE q.queue_id=?2 AND r.session_id=?3 AND r.requester_id=?4
                AND r.state IN ('running','waiting_approval') AND q.lease_owner=?5 AND q.lease_until>?6 AND r.deadline>?6",
                params![id,parent,meta.session_id,caller,self.owner,now])?;
            anyhow::ensure!(linked == 1, "Steer target is no longer active");
        }
        crate::collaboration::admit_run(
            &tx,
            limits,
            run,
            caller,
            meta,
            source,
            &key,
            &digest,
            delegation,
            inbox.map(|i| i.message_id),
        )?;
        tx.commit()?;
        Ok(Acceptance::Created(id))
    }
    pub fn claim(&self, queue: &str) -> rusqlite::Result<Option<i64>> {
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        if tx.execute("UPDATE task_runs SET state='running',revision=revision+1,updated_at_ms=?1 WHERE run_id=(SELECT run_id FROM queue_entries WHERE queue_id=?2) AND state='queued' AND deadline>?1 AND run_id NOT IN (SELECT run_id FROM unresolved_computer_runs)",params![now,queue])?!=1{return Ok(None)}
        if let Some(id) = tx.query_row(
            "SELECT d.delivery_id FROM queue_entries q JOIN bot_deliveries d USING(run_id)
             WHERE q.queue_id=?", [queue],|r| r.get::<_,String>(0)).optional()?
            && crate::bot_conversations::check_dispatch_tx(&tx,&id).is_err() {
            return Ok(None);
        }
        if crate::collaboration::check_claim(&tx, queue).is_err() {
            return Ok(None);
        }
        if !crate::run_deliveries::claim_callback(&tx, queue)? {
            return Ok(None);
        }
        let epoch=tx.query_row("UPDATE queue_entries SET lease_owner=?,lease_epoch=lease_epoch+1,lease_until=? WHERE queue_id=? AND lease_owner IS NULL RETURNING lease_epoch",params![self.owner,now+3660000,queue],|r|r.get(0))?;
        tx.commit()?;
        Ok(Some(epoch))
    }
    pub fn reject_queued(&self, queue: &str, state: &str) {
        let _=self.db.lock().execute("UPDATE task_runs SET state=?,revision=revision+1,updated_at_ms=? WHERE run_id=(SELECT run_id FROM queue_entries WHERE queue_id=?) AND state='queued'",params![state,now_ms(),queue]);
    }
    pub fn transition(
        &self,
        queue: &str,
        epoch: i64,
        from: &str,
        to: &str,
        result: Option<Value>,
    ) -> bool {
        self.db.lock().execute("UPDATE task_runs SET state=?1,revision=revision+1,updated_at_ms=?2,result_json=?3 WHERE state=?4 AND deadline>?2
 AND run_id=(SELECT run_id FROM queue_entries WHERE queue_id=?5 AND lease_epoch=?6 AND lease_owner=?7 AND lease_until>?2)",
 params![to,now_ms(),result.map(|v|v.to_string()),from,queue,epoch,self.owner]).is_ok_and(|n|n==1)
    }
    pub fn restore_ids(&self, queue: &str, run: &mut ea_llm::Run) -> anyhow::Result<()> {
        let (id, root): (String, String) = self.db.lock().query_row(
            "SELECT r.run_id,r.root_run_id FROM task_runs r JOIN queue_entries q USING(run_id)
           WHERE q.queue_id=? AND r.state='queued'",
            [queue],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        run.context.run_id = id.parse()?;
        run.context.root_run_id = root.parse()?;
        Ok(())
    }

    // Fence late results even if an approval prompt or resolution was lost
    // from the broadcast stream. No retry of an already-started action.
    pub fn expire(&self, queue: &str, epoch: i64) -> rusqlite::Result<bool> {
        self.db.lock().execute("UPDATE task_runs SET state='needs_review',revision=revision+1,updated_at_ms=?1
          WHERE state IN ('running','waiting_approval','waiting_child') AND run_id IN (
            SELECT q.run_id FROM queue_entries q WHERE q.queue_id=?2 AND q.lease_epoch=?3
            AND (q.lease_until<=?1 OR task_runs.deadline<=?1 OR EXISTS (
              SELECT 1 FROM approval_requests a WHERE a.run_id=q.run_id AND a.status='pending' AND a.deadline<=?1)))",
            params![now_ms(),queue,epoch]).map(|n|n==1)
    }

    pub fn set_waiting_child(&self, run_id: &str, waiting: bool) -> bool {
        let (from, to) = if waiting {
            ("running", "waiting_child")
        } else {
            ("waiting_child", "running")
        };
        let now = now_ms();
        self.db
            .lock()
            .execute(
                "UPDATE task_runs SET state=?1,revision=revision+1,updated_at_ms=?2
                 WHERE run_id=?3 AND state=?4 AND deadline>?2
                   AND EXISTS(SELECT 1 FROM queue_entries q WHERE q.run_id=task_runs.run_id
                              AND q.lease_owner=?5 AND q.lease_until>?2)",
                params![to, now, run_id, from, self.owner],
            )
            .is_ok_and(|n| n == 1)
    }

    pub fn queue_status(&self, queue: &str) -> String {
        self.db
            .lock()
            .query_row(
                "SELECT state FROM task_runs JOIN queue_entries USING(run_id) WHERE queue_id=?",
                [queue],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| "needs_review".into())
    }

    pub fn finish(
        &self,
        queue: &str,
        epoch: i64,
        end: &ea_protocol::TurnEndStatus,
        run: &ea_llm::Run,
        cwd: &std::path::Path,
        artifact_version: Option<String>,
        audience_scope: Option<String>,
    ) {
        use ea_protocol::TurnEndStatus;
        if self.expire(queue, epoch).unwrap_or(true) {
            return;
        }
        use ea_protocol::{RunFailure, RunState};
        let target = run
            .context
            .session_id
            .as_deref()
            .filter(|sid| sid.starts_with("wfs_rd_"))
            .map(|sid| {
                self.db
                    .lock()
                    .query_row(
                        "SELECT target_sha FROM rd_gate_sessions WHERE session_id=?",
                        [sid],
                        |r| r.get::<_, String>(0),
                    )
                    .unwrap_or_default()
            });
        let mut evidence = run.evidence();
        let (status, reason) = match end {
            TurnEndStatus::Interrupted => (RunState::Interrupted, Some(RunFailure::Interrupted)),
            TurnEndStatus::Failed { error } if error.starts_with("budget_exceeded:") => {
                (RunState::BudgetExceeded, Some(RunFailure::BudgetExceeded))
            }
            TurnEndStatus::Failed { error } if matches!(error.as_str(),"tool_verification_failed"|"duplicate_effect_needs_review"|"task_needs_review") || evidence.truncated => {
                evidence.verification=crate::run_verifiers::evaluate_run_verification(&evidence,cwd,artifact_version,audience_scope,target.as_deref());
                evidence.verified=false;
                (RunState::NeedsReview,Some(if evidence.truncated {RunFailure::OutputTruncated}else{RunFailure::ToolError}))
            }
            TurnEndStatus::Failed { .. } => (RunState::Failed, Some(RunFailure::TurnFailed)),
            TurnEndStatus::Completed => {
                evidence.turn_finished = true;
                if self.db.lock().query_row("SELECT EXISTS(SELECT 1 FROM unresolved_computer_runs a JOIN queue_entries q USING(run_id) WHERE q.queue_id=?)",[queue],|r|r.get::<_,bool>(0)).unwrap_or(true) {
                    evidence.verified=false;
                    (RunState::NeedsReview,Some(RunFailure::ToolError))
                } else if evidence.truncated {
                    evidence.verified = false;
                    (RunState::NeedsReview, Some(RunFailure::OutputTruncated))
                } else if evidence.tools.iter().any(|t| t.reported_error) {
                    // Keep missing domain checks visible even when policy blocked the tool.
                    evidence.verification = crate::run_verifiers::evaluate_run_verification(
                        &evidence, cwd, artifact_version, audience_scope, target.as_deref(),
                    );
                    evidence.verified = false;
                    (RunState::NeedsReview, Some(RunFailure::ToolError))
                } else {
                    let report = crate::run_verifiers::evaluate_run_verification(
                        &evidence,
                        cwd,
                        artifact_version,
                        audience_scope,
                        target.as_deref(),
                    );
                    let verified_ok = report
                        .as_ref()
                        .is_some_and(|r| r.passed && r.independent_evidence);
                    evidence.verification = report;
                    if verified_ok {
                        evidence.verified = true;
                        (RunState::Completed, None)
                    } else {
                        evidence.verified = false;
                        (RunState::NeedsReview, Some(RunFailure::MissingVerification))
                    }
                }
            }
        };
        evidence.failure = reason;
        let evidence = json!(evidence);
        if status == RunState::Completed {
            let entered_verifying = self.transition(queue, epoch, "running", "verifying", None)
                || self.transition(queue, epoch, "waiting_approval", "verifying", None);
            if entered_verifying {
                self.transition(queue, epoch, "verifying", "completed", Some(evidence));
            }
        } else {
            let status_json = json!(status);
            let state = status_json.as_str().expect("run states serialize as strings");
            if !self.transition(queue, epoch, "running", state, Some(evidence.clone())) {
                self.transition(queue, epoch, "waiting_approval", state, Some(evidence));
            }
        }
        self.settled.notify_waiters();
    }
}

impl ExecutionStore {
    // If a worker disappears before reporting which inputs it drained, startup
    // treats every unresolved link as uncertain. Never replay an inferred write.
    pub fn settle_steers(
        &self,
        parent: &str,
        remaining: &[String],
        matched: bool,
    ) -> anyhow::Result<()> {
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (id,status,has_result):(String,String,bool)=tx.query_row(
            "SELECT r.run_id,state,result_json IS NOT NULL FROM task_runs r JOIN queue_entries q USING(run_id) WHERE q.queue_id=?",
            [parent],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?)))?;
        let now = now_ms();
        if matched && has_result {
            for queue in remaining {
                let changed = tx.execute(
                    "UPDATE run_links SET kind='fallback' WHERE parent_run_id=? AND kind='steer'
                    AND run_id=(SELECT run_id FROM queue_entries WHERE queue_id=?)",
                    params![id, queue],
                )?;
                anyhow::ensure!(changed == 1, "Invalid fallback binding");
            }
        }
        tx.execute(
            "UPDATE run_links SET kind=? WHERE parent_run_id=? AND kind='steer'",
            params![
                if matched && has_result {
                    "interjected"
                } else {
                    "uncertain"
                },
                id
            ],
        )?;
        tx.execute("UPDATE task_runs SET state=CASE
                WHEN l.kind='fallback' THEN 'queued'
                WHEN l.kind='interjected' THEN ?1
                WHEN ?1='cancelled' THEN 'cancelled' ELSE 'needs_review' END,
                revision=revision+1,updated_at_ms=?2,
                result_json=CASE WHEN l.kind='interjected' THEN (SELECT result_json FROM task_runs WHERE run_id=?3) END
            FROM run_links l WHERE task_runs.run_id=l.run_id AND l.parent_run_id=?3 AND task_runs.state='accepted'",
            params![status,now,id])?;
        tx.commit()?;
        Ok(())
    }
}

impl ExecutionStore {
    // Keep the user's open/done choice independent of the latest model turn.
    // An earlier active execution takes precedence over newer queued inputs.
    pub fn task_runtime(
        &self,
        task: &crate::tasks::AgentTaskRecord,
    ) -> rusqlite::Result<Option<String>> {
        self.db
            .lock()
            .query_row(
                "SELECT r.state FROM task_runs r JOIN queue_entries q USING(run_id)
             WHERE r.task_id=? AND r.requester_id=? AND r.agent_id=? AND r.session_id=?
             ORDER BY CASE WHEN r.state IN ('waiting_input','waiting_approval') THEN 0
                           WHEN r.state IN ('running','verifying','waiting_child') THEN 1
                           WHEN r.state IN ('accepted','queued') THEN 2 ELSE 3 END,
                      q.enqueue_seq DESC LIMIT 1",
                params![
                    task.task_id,
                    task.owner_principal_id,
                    task.agent_id,
                    task.thread_session_id
                ],
                |row| row.get(0),
            )
            .optional()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_session_input(
        &self,
        principal_id: &str,
        session_id: &str,
        client_message_id: &str,
        client_stream_id: Option<&str>,
        client_seq: Option<u64>,
        payload: &StoredInputPayload,
        attachments: &[AttachmentRef],
        pending_attachments: &[PendingAttachmentSpec],
        initial_state: SessionInputState,
        run_id: Option<&str>,
        reason_code: Option<&str>,
    ) -> anyhow::Result<SessionInputRecordOutcome> {
        let payload_json = serde_json::to_string(payload)?;
        let attachments_json = serde_json::to_string(attachments)?;
        let file_digest=if attachments.is_empty(){None}else{Some(attachment_hashes(session_id,attachments)?)};
        let digest_bytes = serde_json::to_vec(&(payload, attachments, pending_attachments))?;
        let digest = blake3::hash(&digest_bytes).to_hex().to_string();
        let now = now_ms();
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((existing_digest, server_seq, state_str, run_id_opt, reason_opt, stream_opt, cseq_opt)) = tx
            .query_row(
                "SELECT payload_digest, server_seq, state, run_id, reason_code, client_stream_id, client_seq
                 FROM session_inputs
                 WHERE principal_id=?1 AND session_id=?2 AND client_message_id=?3",
                params![principal_id, session_id, client_message_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<i64>>(6)?,
                    ))
                },
            )
            .optional()?
        {
            if existing_digest != digest {
                return Ok(SessionInputRecordOutcome::Conflict);
            }
            return Ok(SessionInputRecordOutcome::Duplicate(SessionInputRecord {
                principal_id: principal_id.to_string(),
                session_id: session_id.to_string(),
                client_message_id: client_message_id.to_string(),
                client_stream_id: stream_opt,
                client_seq: cseq_opt,
                server_seq: server_seq.max(0) as u64,
                state: parse_input_state(&state_str),
                run_id: run_id_opt,
                reason_code: reason_opt,
            }));
        }
        let next_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(server_seq), 0) + 1 FROM session_inputs WHERE session_id=?1",
            [session_id],
            |r| r.get(0),
        )?;
        let state_str = input_state_str(initial_state);
        tx.execute(
            "INSERT INTO session_inputs(
                principal_id, session_id, client_message_id, client_stream_id, client_seq,
                server_seq, payload_json, payload_digest, attachments_json, pending_attachment_count,
                run_id, state, reason_code, created_at_ms, updated_at_ms
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?14)",
            params![
                principal_id,
                session_id,
                client_message_id,
                client_stream_id,
                client_seq.map(|v| v as i64),
                next_seq,
                payload_json,
                digest,
                attachments_json,
                pending_attachments.len() as i64,
                run_id,
                state_str,
                reason_code,
                now,
            ],
        )?;
        if let Some(d)=file_digest{
            tx.execute("INSERT INTO input_file_digests(session_id,principal_id,client_message_id,digest) VALUES(?,?,?,?)",params![session_id,principal_id,client_message_id,d])?;
        }
        for spec in pending_attachments {
            tx.execute(
                "INSERT INTO session_input_attachments(
                    principal_id, session_id, client_message_id, attachment_id,
                    filename, mime_type, byte_size, expected_digest, state, updated_at_ms
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'uploading',?9)
                 ON CONFLICT(principal_id, session_id, client_message_id, attachment_id) DO NOTHING",
                params![
                    principal_id,
                    session_id,
                    client_message_id,
                    spec.attachment_id,
                    spec.filename,
                    spec.mime_type,
                    spec.byte_size as i64,
                    spec.expected_digest,
                    now,
                ],
            )?;
        }
        if !matches!(
            initial_state,
            SessionInputState::Rejected | SessionInputState::Cancelled
        ) {
            crate::collaboration::hold_input(
                &tx,
                principal_id,
                session_id,
                run_id,
                client_message_id,
            )?;
        }
        tx.commit()?;
        Ok(SessionInputRecordOutcome::Inserted(SessionInputRecord {
            principal_id: principal_id.to_string(),
            session_id: session_id.to_string(),
            client_message_id: client_message_id.to_string(),
            client_stream_id: client_stream_id.map(str::to_owned),
            client_seq: client_seq.map(|v| v as i64),
            server_seq: next_seq.max(0) as u64,
            state: initial_state,
            run_id: run_id.map(str::to_owned),
            reason_code: reason_code.map(str::to_owned),
        }))
    }

    pub fn update_session_input_routing(
        &self,
        principal_id: &str,
        session_id: &str,
        client_message_id: &str,
        state: SessionInputState,
        run_id: Option<&str>,
        reason_code: Option<&str>,
    ) -> anyhow::Result<()> {
        let now = now_ms();
        self.db.lock().execute(
            "UPDATE session_inputs
             SET state=?1, run_id=COALESCE(?2, run_id), reason_code=?3, updated_at_ms=?4
             WHERE principal_id=?5 AND session_id=?6 AND client_message_id=?7
               AND state IN ('received','attached')",
            params![
                input_state_str(state),
                run_id,
                reason_code,
                now,
                principal_id,
                session_id,
                client_message_id,
            ],
        )?;
        Ok(())
    }

    pub fn get_session_input(
        &self,
        principal_id: &str,
        session_id: &str,
        client_message_id: &str,
    ) -> anyhow::Result<Option<SessionInputRecord>> {
        self.db
            .lock()
            .query_row(
                "SELECT client_stream_id, client_seq, server_seq, state, run_id, reason_code
                 FROM session_inputs
                 WHERE principal_id=?1 AND session_id=?2 AND client_message_id=?3",
                params![principal_id, session_id, client_message_id],
                |r| {
                    Ok(SessionInputRecord {
                        principal_id: principal_id.to_string(),
                        session_id: session_id.to_string(),
                        client_message_id: client_message_id.to_string(),
                        client_stream_id: r.get(0)?,
                        client_seq: r.get(1)?,
                        server_seq: r.get::<_, i64>(2)?.max(0) as u64,
                        state: parse_input_state(&r.get::<_, String>(3)?),
                        run_id: r.get(4)?,
                        reason_code: r.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn has_unconsumed_inputs_or_ready_attachments(
        &self,
        session_id: &str,
        principal_id: &str,
    ) -> bool {
        let db = self.db.lock();
        db.query_row(
            "SELECT
                EXISTS(
                    SELECT 1 FROM session_inputs
                    WHERE session_id=?1 AND principal_id=?2 AND state IN ('received','attached')
                )
                OR EXISTS(
                    SELECT 1 FROM session_input_attachments a
                    JOIN session_inputs i
                      ON a.principal_id=i.principal_id
                     AND a.session_id=i.session_id
                     AND a.client_message_id=i.client_message_id
                    WHERE i.session_id=?1 AND i.principal_id=?2
                      AND i.state IN ('consumed','completed')
                      AND a.state='ready' AND a.delivered_to_model=0
                )",
            params![session_id, principal_id],
            |r| r.get::<_, bool>(0),
        )
        .unwrap_or(false)
    }

    pub fn claim_unconsumed_inputs(
        &self,
        session_id: &str,
        principal_id: &str,
        run_id: Option<&str>,
        step: u32,
        skip_client_message_id: Option<&str>,
    ) -> anyhow::Result<ClaimedInputBatch> {
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        let mut stmt = tx.prepare(
            "SELECT client_message_id, server_seq, payload_json, attachments_json
             FROM session_inputs
             WHERE session_id=?1 AND principal_id=?2 AND state IN ('received','attached')
             ORDER BY server_seq ASC",
        )?;
        let rows = stmt
            .query_map(params![session_id, principal_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);

        let mut inputs = Vec::new();
        for (client_message_id, server_seq, payload_json, attachments_json) in rows {
            tx.execute(
                "UPDATE session_inputs
                 SET state='consumed', reason_code=CASE WHEN ?1=0 AND ?2 IS NOT NULL THEN 'claimed_before_snapshot' ELSE reason_code END, consumed_step=?1, run_id=COALESCE(?2, run_id), updated_at_ms=?3
                 WHERE principal_id=?4 AND session_id=?5 AND client_message_id=?6",
                params![step as i64, run_id, now, principal_id, session_id, client_message_id],
            )?;
            let is_skipped = skip_client_message_id == Some(client_message_id.as_str());
            if is_skipped {
                continue;
            }
            let payload: StoredInputPayload = serde_json::from_str(&payload_json)?;
            let mut attachments: Vec<AttachmentRef> = serde_json::from_str(&attachments_json)?;
            let mut uploading = Vec::new();
            let mut failed = Vec::new();
            let mut att_stmt = tx.prepare(
                "SELECT attachment_id, filename, mime_type, byte_size, expected_digest, state, attachment_ref_json, error
                 FROM session_input_attachments
                 WHERE principal_id=?1 AND session_id=?2 AND client_message_id=?3
                 ORDER BY attachment_id ASC",
            )?;
            let att_rows = att_stmt
                .query_map(params![principal_id, session_id, client_message_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, Option<String>>(6)?,
                        r.get::<_, Option<String>>(7)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            drop(att_stmt);
            for (att_id, filename, mime_type, byte_size, expected_digest, att_state, ref_json, err) in att_rows {
                match parse_attachment_state(&att_state) {
                    InputAttachmentState::Uploading => {
                        uploading.push(PendingAttachmentSpec {
                            attachment_id: att_id,
                            filename,
                            mime_type,
                            byte_size: byte_size.max(0) as u64,
                            expected_digest,
                        });
                    }
                    InputAttachmentState::Ready => {
                        if let Some(json_str) = ref_json
                            && let Ok(att_ref) = serde_json::from_str::<AttachmentRef>(&json_str)
                        {
                            if !attachments.iter().any(|a| a.attachment_id == att_ref.attachment_id) {
                                attachments.push(att_ref);
                            }
                            tx.execute(
                                "UPDATE session_input_attachments SET delivered_to_model=1
                                 WHERE principal_id=?1 AND session_id=?2 AND client_message_id=?3 AND attachment_id=?4",
                                params![principal_id, session_id, client_message_id, att_id],
                            )?;
                        }
                    }
                    InputAttachmentState::Failed => {
                        failed.push((att_id, err.unwrap_or_else(|| "Upload failed".to_string())));
                    }
                    InputAttachmentState::Removed => {}
                }
            }
            inputs.push(PendingUserInput {
                client_message_id,
                server_seq: server_seq.max(0) as u64,
                prompt: payload.prompt,
                attachments,
                uploading_attachments: uploading,
                failed_attachments: failed,
                author: payload.author,
            });
        }

        // Also claim any newly ready attachments on already-consumed inputs (including skipped step-0 prompt)
        // so higher server_seq text messages never mask a slow attachment finishing later.
        let mut ready_stmt = tx.prepare(
            "SELECT a.client_message_id, a.attachment_id, a.attachment_ref_json
             FROM session_input_attachments a
             JOIN session_inputs i
               ON a.principal_id=i.principal_id
              AND a.session_id=i.session_id
              AND a.client_message_id=i.client_message_id
             WHERE i.session_id=?1 AND i.principal_id=?2
               AND i.state IN ('consumed','completed')
               AND a.state='ready' AND a.delivered_to_model=0
             ORDER BY i.server_seq ASC, a.attachment_id ASC",
        )?;
        let ready_rows = ready_stmt
            .query_map(params![session_id, principal_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(ready_stmt);

        let mut newly_ready_attachments = Vec::new();
        for (client_msg_id, att_id, ref_json) in ready_rows {
            tx.execute(
                "UPDATE session_input_attachments SET delivered_to_model=1
                 WHERE principal_id=?1 AND session_id=?2 AND client_message_id=?3 AND attachment_id=?4",
                params![principal_id, session_id, client_msg_id, att_id],
            )?;
            if let Some(json_str) = ref_json
                && let Ok(attachment) = serde_json::from_str::<AttachmentRef>(&json_str)
            {
                newly_ready_attachments.push(NewlyReadyAttachment {
                    client_message_id: client_msg_id,
                    attachment_id: att_id,
                    attachment,
                });
            }
        }
        tx.commit()?;
        Ok(ClaimedInputBatch {
            inputs,
            newly_ready_attachments,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_session_input_attachment(
        &self,
        principal_id: &str,
        session_id: &str,
        client_message_id: &str,
        attachment_id: &str,
        state: InputAttachmentState,
        attachment: Option<&AttachmentRef>,
        error: Option<&str>,
    ) -> anyhow::Result<Option<UpdatedAttachmentOutcome>> {
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = tx
            .query_row(
                "SELECT i.state, i.run_id, i.payload_json, a.state, a.attachment_ref_json
                 FROM session_inputs i
                 JOIN session_input_attachments a
                   ON a.principal_id=i.principal_id
                  AND a.session_id=i.session_id
                  AND a.client_message_id=i.client_message_id
                 WHERE i.principal_id=?1 AND i.session_id=?2
                   AND i.client_message_id=?3 AND a.attachment_id=?4",
                params![principal_id, session_id, client_message_id, attachment_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((in_state_str, in_run_id, payload_json, cur_att_state, cur_ref_json)) = row else {
            return Ok(None);
        };
        let input_payload: StoredInputPayload = serde_json::from_str(&payload_json)?;
        let cur_state = parse_attachment_state(&cur_att_state);
        if cur_state == state
            && (state != InputAttachmentState::Ready
                || cur_ref_json.is_some())
        {
            return Ok(Some(UpdatedAttachmentOutcome {
                state,
                attachment: cur_ref_json.and_then(|s| serde_json::from_str(&s).ok()),
                error: error.map(str::to_owned),
                input_state: parse_input_state(&in_state_str),
                input_run_id: in_run_id,
                input_payload,
            }));
        }
        let now = now_ms();
        let ref_json = attachment.map(serde_json::to_string).transpose()?;
        tx.execute(
            "UPDATE session_input_attachments
             SET state=?1, attachment_ref_json=COALESCE(?2, attachment_ref_json), error=?3, updated_at_ms=?4
             WHERE principal_id=?5 AND session_id=?6 AND client_message_id=?7 AND attachment_id=?8",
            params![
                attachment_state_str(state),
                ref_json,
                error,
                now,
                principal_id,
                session_id,
                client_message_id,
                attachment_id,
            ],
        )?;
        tx.execute(
            "UPDATE session_inputs
             SET pending_attachment_count=(
                 SELECT COUNT(*) FROM session_input_attachments
                 WHERE principal_id=?1 AND session_id=?2 AND client_message_id=?3 AND state='uploading'
             ), updated_at_ms=?4
             WHERE principal_id=?1 AND session_id=?2 AND client_message_id=?3",
            params![principal_id, session_id, client_message_id, now],
        )?;
        tx.commit()?;
        Ok(Some(UpdatedAttachmentOutcome {
            state,
            attachment: attachment.cloned(),
            error: error.map(str::to_owned),
            input_state: parse_input_state(&in_state_str),
            input_run_id: in_run_id,
            input_payload,
        }))
    }

    pub fn invalidate_pending_approvals_for_session(
        &self,
        session_id: &str,
        _reason: &str,
    ) -> anyhow::Result<Vec<String>> {
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        let mut stmt = tx.prepare(
            "SELECT a.approval_id
             FROM approval_requests a
             JOIN task_runs r ON a.run_id=r.run_id
             WHERE r.session_id=?1 AND a.status='pending'",
        )?;
        let ids = stmt
            .query_map([session_id], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        tx.execute(
            "UPDATE approval_requests
             SET status='invalidated', consumed_at_ms=?1
             WHERE status='pending'
               AND run_id IN (SELECT run_id FROM task_runs WHERE session_id=?2)",
            params![now, session_id],
        )?;
        tx.execute(
            "UPDATE task_runs
             SET state='running', revision=revision+1, updated_at_ms=?1
             WHERE session_id=?2 AND state='waiting_approval'",
            params![now, session_id],
        )?;
        tx.commit()?;
        Ok(ids)
    }

    pub fn complete_session_inputs_for_run(
        &self,
        session_id: &str,
        principal_id: &str,
        run_id: Option<&str>,
    ) -> anyhow::Result<()> {
        let now = now_ms();
        self.db.lock().execute(
            "UPDATE session_inputs
             SET state='completed', updated_at_ms=?1
             WHERE session_id=?2 AND principal_id=?3
               AND state='consumed'
               AND (?4 IS NULL OR run_id IS NULL OR run_id=?4)",
            params![now, session_id, principal_id, run_id],
        )?;
        Ok(())
    }

    pub fn cancel_unconsumed_inputs_for_session(
        &self,
        session_id: &str,
        principal_id: &str,
    ) -> anyhow::Result<()> {
        let now = now_ms();
        self.db.lock().execute(
            "UPDATE session_inputs
             SET state='cancelled', updated_at_ms=?1
             WHERE session_id=?2 AND principal_id=?3
               AND state IN ('received','attached')",
            params![now, session_id, principal_id],
        )?;
        Ok(())
    }

    pub fn list_pending_session_inputs_for_recovery(&self) -> anyhow::Result<Vec<(String, String, String, StoredInputPayload, String)>> {
        let db = self.db.lock();
        let mut stmt = db.prepare(
            "SELECT i.session_id, i.principal_id, i.client_message_id, i.payload_json, i.attachments_json
             FROM session_inputs i
             WHERE i.state IN ('received','attached')
               AND NOT EXISTS(
                   SELECT 1 FROM task_runs r
                   WHERE r.run_id=i.run_id AND r.state IN ('queued','running','waiting_approval')
               )
             ORDER BY i.created_at_ms ASC, i.server_seq ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (sid, pid, mid, payload_json, atts_json) in rows {
            if let Ok(payload) = serde_json::from_str::<StoredInputPayload>(&payload_json) {
                out.push((sid, pid, mid, payload, atts_json));
            }
        }
        Ok(out)
    }

    pub fn list_pending_outbox(&self, now: i64, limit: usize) -> anyhow::Result<Vec<(String, String, String, String, String, String, String, Option<String>)>> {
        let db = self.db.lock();
        let mut stmt = db.prepare(
            "SELECT o.event_key, o.run_id, o.recipient_id, r.session_id, r.agent_id, r.department_id, r.source, r.state
             FROM delivery_outbox o
             JOIN task_runs r ON r.run_id=o.run_id
             WHERE o.state='pending' AND o.next_attempt_ms <= ?1
             ORDER BY o.next_attempt_ms ASC
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![now, limit.clamp(1, 200) as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, Option<String>>(7)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn is_child_delivery_run(&self, run_id: &str) -> bool {
        self.db
            .lock()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM run_deliveries WHERE child_run_id=?1 OR callback_run_id=?1)",
                [run_id],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
    }

    pub fn mark_outbox_delivered(&self, event_key: &str) -> anyhow::Result<()> {
        self.db.lock().execute(
            "UPDATE delivery_outbox SET state='delivered', attempts=attempts+1 WHERE event_key=?1",
            [event_key],
        )?;
        Ok(())
    }

    pub fn mark_outbox_retry(&self, event_key: &str, next_attempt_ms: i64) -> anyhow::Result<()> {
        self.db.lock().execute(
            "UPDATE delivery_outbox SET attempts=attempts+1, next_attempt_ms=?2 WHERE event_key=?1",
            params![event_key, next_attempt_ms],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod restart_contract {
    use super::*;

    #[tokio::test]
    async fn restart_classifies_claims_and_checks_attachment_content() {
        let dir=tempfile::tempdir().unwrap();
        let state=crate::GatewayState::initialize(dir.path().into(),None).unwrap();
        let actor="usr_alice";
        let mut cases=Vec::new();
        for (name,reason) in [("unseen","recover_unseen"),("read","recover_read_only"),("second","recover_read_only"),
            ("dispatch","claimed_needs_review"),("file",""),("changed","attachment_revalidation_required")]{
            let meta=state.create_session_for_agent(None,None,None,Some(ea_protocol::ProviderConfig::mock_default()),None,None,Some(actor.into()),None).await.unwrap();
            let sid=&meta.session_id;
            let files=if matches!(name,"file"|"changed"){
                vec![ea_core::attachments::store(dir.path(),sid,"notes.txt",None,b"text").unwrap()]
            }else{vec![]};
            let run=ea_llm::Run::new(ea_llm::Purpose::Main);
            let rid=run.context.run_id.to_string();
            let payload=serde_json::from_value(json!({"prompt":name})).unwrap();
            state.executions.record_session_input(actor,sid,name,None,None,&payload,&files,&[],SessionInputState::Received,Some(&rid),None).unwrap();
            if name=="changed"{std::fs::write(&files[0].storage_path,b"fake").unwrap();}
            if files.is_empty(){
                let feed=state.build_input_feed(&meta);
                feed.claim_pending(Some(&rid),0,Some(name)).unwrap();
                if name=="second" {
                    run.configure_segments(3);
                    feed.record_segment(ea_core::session::SegmentRecord{
                        task:name,root:rid.clone(),run:rid.clone(),revision:1,phase:"handoff",
                        budget:&run.snapshot(),receipts:&[("skipped".to_owned(), None)].into(),skipped:&Default::default(),
                    }).unwrap();
                    assert!(run.advance_segment(3));
                }
                if name!="unseen"{
                    feed.record_segment(ea_core::session::SegmentRecord{
                        task:name,root:rid.clone(),run:rid,revision:2,phase:if matches!(name,"read"|"second"){"returned"}else{"dispatch"},
                        budget:&run.snapshot(),receipts:&Default::default(),
                        skipped:&if name=="second" { ["skipped".to_owned()].into() } else { Default::default() },
                    }).unwrap();
                }
            }
            cases.push((sid.clone(),name,reason));
            state.sessions.get(sid).unwrap().shutdown();
        }
        drop(state);
        let recovered=crate::GatewayState::initialize(dir.path().into(),None).unwrap();
        for (sid,name,reason) in cases{
            let record=recovered.executions.get_session_input(actor,&sid,name).unwrap().unwrap();
            assert_eq!(record.reason_code.as_deref().unwrap_or(""),reason,"{name}");
            assert_eq!(record.state,if matches!(name,"dispatch"|"changed"){SessionInputState::Rejected}else{SessionInputState::Received});
        }
    }
}
