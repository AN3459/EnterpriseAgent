//! Durable admission and fenced transitions. Live handles are never serialized.
use ea_protocol::{Op, SessionMeta, Submission, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use uuid::Uuid;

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
impl ExecutionStore {
    pub fn open(path: &std::path::Path) -> anyhow::Result<Self> {
        let mut db = xai_sqlite_journal::JournalMode::for_db_path(path).open(path)?;
        db.pragma_update(None, "foreign_keys", true)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = tx.execute("DROP TRIGGER IF EXISTS record_run_transition", []);
        tx.execute_batch(include_str!("execution.sql"))?;
        for stmt in [
            "ALTER TABLE approval_requests ADD COLUMN category TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE approval_requests ADD COLUMN action_summary TEXT NOT NULL DEFAULT ''",
            "ALTER TABLE approval_requests ADD COLUMN baseline_digest TEXT",
            "ALTER TABLE approval_requests ADD COLUMN reconstructible_json TEXT",
        ] {
            let _ = tx.execute(stmt, []);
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
    ) -> anyhow::Result<bool> {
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
        if let Some(previous) = tx.query_row(
            "SELECT input_digest FROM task_runs WHERE session_id=? AND requester_id=? AND source=? AND request_key=?",
            params![meta.session_id,caller,source,key],
            |r|r.get::<_,String>(0)
        ).optional()? {
            anyhow::ensure!(previous==digest,"request_key_conflict");
            return Ok(false);
        }
        let id = run.context.run_id.to_string();
        let now = now_ms();
        tx.execute("INSERT INTO task_runs(run_id,root_run_id,task_id,session_id,requester_id,agent_id,department_id,project_id,source,request_key,input_digest,payload_json,state,deadline,created_at_ms,updated_at_ms)
 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",params![id,run.context.root_run_id.to_string(),meta.task_id,meta.session_id,caller,meta.agent_id,meta.department_id,meta.project_id,source,key,digest,serde_json::to_string(sub)?,if parent.is_some() {"accepted"} else {"queued"},now+3600000,now,now])?;
        tx.execute(
            "INSERT INTO queue_entries(queue_id,run_id,lane_id) VALUES(?,?,?)",
            params![queue, id, Self::lane_id_for(meta)],
        )?;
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
        tx.commit()?;
        Ok(true)
    }
    pub fn claim(&self, queue: &str) -> rusqlite::Result<Option<i64>> {
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        if tx.execute("UPDATE task_runs SET state='running',revision=revision+1,updated_at_ms=?1 WHERE run_id=(SELECT run_id FROM queue_entries WHERE queue_id=?2) AND state='queued' AND deadline>?1",params![now,queue])?!=1{return Ok(None)}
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
        let mut evidence = run.evidence();
        let (status, reason) = match end {
            TurnEndStatus::Interrupted => (RunState::Interrupted, Some(RunFailure::Interrupted)),
            TurnEndStatus::Failed { error } if error.starts_with("budget_exceeded:") => {
                (RunState::BudgetExceeded, Some(RunFailure::BudgetExceeded))
            }
            TurnEndStatus::Failed { .. } => (RunState::Failed, Some(RunFailure::TurnFailed)),
            TurnEndStatus::Completed => {
                evidence.turn_finished = true;
                if evidence.truncated {
                    evidence.verified = false;
                    (RunState::NeedsReview, Some(RunFailure::OutputTruncated))
                } else if evidence.tools.iter().any(|t| t.reported_error) {
                    evidence.verified = false;
                    (RunState::NeedsReview, Some(RunFailure::ToolError))
                } else {
                    let report = crate::run_verifiers::evaluate_run_verification(
                        &evidence,
                        cwd,
                        artifact_version,
                        audience_scope,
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
}
