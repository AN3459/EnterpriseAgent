//! Durable admission and fenced transitions. Live handles are never serialized.
use ea_protocol::{Op, SessionMeta, Submission, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use uuid::Uuid;

pub(crate) struct ExecutionStore {
    pub db: Mutex<Connection>,
    pub recovered: tokio::sync::OnceCell<()>,
    owner: String,
}
pub(crate) fn request_key(sub: &Submission) -> Option<String> {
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
        tx.execute_batch(include_str!("execution.sql"))?;
        // Only never-started inputs are safe to replay. An interrupted write or a
        // lost approval channel needs reconciliation before any further execution.
        tx.execute("UPDATE task_runs SET state='needs_review', revision=revision+1, updated_at_ms=? WHERE state IN ('running','waiting_approval','verifying') OR (state='queued' AND deadline<=?)",params![now_ms(),now_ms()])?;
        tx.execute(
            "UPDATE connector_receipts SET status='unknown' WHERE status='in_flight'",
            [],
        )?;
        tx.commit()?;
        Ok(Self {
            db: Mutex::new(db),
            owner: Uuid::new_v4().to_string(),
            recovered: Default::default(),
        })
    }
    pub fn retain_session(&self, id: &str) -> bool {
        self.db.lock().query_row("SELECT EXISTS(SELECT 1 FROM task_runs r WHERE session_id=? AND
 (state IN ('queued','running','waiting_approval','needs_review') OR EXISTS(SELECT 1 FROM delivery_outbox o WHERE o.run_id=r.run_id AND o.state='pending')))",[id],|r|r.get(0)).unwrap_or(true)
    }
    pub fn lookup(&self, sid: &str, actor: &str, key: &str) -> Option<String> {
        self.db.lock().query_row("SELECT run_id FROM task_runs WHERE session_id=? AND requester_id=? AND source='human' AND request_key=?",params![sid,actor,key],|r|r.get(0)).ok()
    }
    pub fn accept(
        &self,
        meta: &SessionMeta,
        caller: &str,
        sub: &Submission,
        queue: &str,
        run: &ea_llm::Run,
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
        if let Some(previous)=tx.query_row("SELECT input_digest FROM task_runs WHERE session_id=? AND requester_id=? AND source='human' AND request_key=?",params![meta.session_id,caller,key],|r|r.get::<_,String>(0)).optional()?{
 anyhow::ensure!(previous==digest,"request_key_conflict");
 return Ok(false);
 }
        let id = run.context.run_id.to_string();
        let now = now_ms();
        tx.execute("INSERT INTO task_runs(run_id,root_run_id,task_id,session_id,requester_id,agent_id,department_id,project_id,source,request_key,input_digest,payload_json,state,deadline,created_at_ms,updated_at_ms)
 VALUES(?,?,?,?,?,?,?,?,'human',?,?,?,'queued',?,?,?)",params![id,run.context.root_run_id.to_string(),meta.task_id,meta.session_id,caller,meta.agent_id,meta.department_id,meta.project_id,key,digest,serde_json::to_string(sub)?,now+3600000,now,now])?;
        tx.execute(
            "INSERT INTO queue_entries(queue_id,run_id,lane_id) VALUES(?,?,?)",
            params![queue, id, meta.agent_id],
        )?;
        tx.commit()?;
        Ok(true)
    }
    pub fn claim(&self, queue: &str) -> rusqlite::Result<Option<i64>> {
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        if tx.execute("UPDATE task_runs SET state='running',revision=revision+1,updated_at_ms=?1 WHERE run_id=(SELECT run_id FROM queue_entries WHERE queue_id=?2) AND state='queued' AND deadline>?1",params![now,queue])?!=1{return Ok(None)}
        let epoch=tx.query_row("UPDATE queue_entries SET lease_owner=?,lease_epoch=lease_epoch+1,lease_until=? WHERE queue_id=? AND lease_owner IS NULL RETURNING lease_epoch",params![self.owner,now+660000,queue],|r|r.get(0))?;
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
        self.db.lock().execute("UPDATE task_runs SET state=?1,revision=revision+1,updated_at_ms=?2,result_json=?3 WHERE state=?4
 AND run_id=(SELECT run_id FROM queue_entries WHERE queue_id=?5 AND lease_epoch=?6 AND lease_owner=?7 AND lease_until>?2)",
 params![to,now_ms(),result.map(|v|v.to_string()),from,queue,epoch,self.owner]).is_ok_and(|n|n==1)
    }
    pub fn finish(
        &self,
        queue: &str,
        epoch: i64,
        end: &ea_protocol::TurnEndStatus,
        run: &ea_llm::Run,
    ) {
        use ea_protocol::TurnEndStatus;
        let state = match end {
            TurnEndStatus::Interrupted => "interrupted",
            TurnEndStatus::Failed { error } if error.contains("budget") => "budget_exceeded",
            TurnEndStatus::Failed { .. } => "failed",
            TurnEndStatus::Completed => "needs_review",
        };
        let evidence = json!({"turn_finished":matches!(end,TurnEndStatus::Completed),"verified":false,"usage":run.usage()});
        if !self.transition(queue, epoch, "running", state, Some(evidence.clone())) {
            self.transition(queue, epoch, "waiting_approval", state, Some(evidence));
        }
    }
}
