//! Persist before publishing the prompt. The channel is valid only for the
//! original lease. Restart never reconstructs an approval from rollout text.
use crate::execution_store::ExecutionStore;
use ea_core::tools::ApprovalNotice;
use ea_protocol::{AgentProfile, DecisionKind, SessionMeta, now_ms};
use rusqlite::{TransactionBehavior, params};

fn scope(agent: &AgentProfile, meta: &SessionMeta) -> anyhow::Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(&(
        agent,
        &meta.department_id,
        &meta.project_id,
        &meta.cwd,
        &meta.caller_id,
    ))?)
    .to_hex()
    .to_string())
}
impl ExecutionStore {
    pub fn register_approval(
        &self,
        notice: &ApprovalNotice,
        agent: &AgentProfile,
        meta: &SessionMeta,
    ) -> anyhow::Result<()> {
        let digest = blake3::hash(&serde_json::to_vec(&(
            &notice.category,
            &notice.title,
            &notice.detail,
            &notice.target,
        ))?)
        .to_hex()
        .to_string();
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        let count=tx.execute("INSERT INTO approval_requests(approval_id,run_id,lease_epoch,action_digest,scope_digest,deadline)
        SELECT ?1,r.run_id,q.lease_epoch,?2,?3,min(r.deadline,q.lease_until,?4+300000)
        FROM task_runs r JOIN queue_entries q USING(run_id)
        WHERE r.session_id=?5 AND r.agent_id=?6 AND r.requester_id=?7 AND r.state IN ('running','waiting_approval')
        AND q.lease_owner=?8 AND q.lease_until>?4 AND r.deadline>?4",
        params![notice.approval_id,digest,scope(agent,meta)?,now,notice.session_id,agent.id,meta.caller_id,self.owner])?;
        anyhow::ensure!(count == 1, "No live execution for approval");
        tx.execute("UPDATE task_runs SET state='waiting_approval',revision=revision+1,updated_at_ms=?
        WHERE state='running' AND run_id=(SELECT run_id FROM approval_requests WHERE approval_id=?)",params![now,notice.approval_id])?;
        tx.commit()?;
        Ok(())
    }
    pub fn consume_approval(
        &self,
        id: &str,
        actor: &str,
        decision: &DecisionKind,
        agent: &AgentProfile,
        meta: &SessionMeta,
    ) -> anyhow::Result<()> {
        let status = match decision {
            DecisionKind::ApproveOnce => "approved",
            DecisionKind::Deny { .. } => "denied",
            _ => anyhow::bail!("Only single-use decisions are supported"),
        };
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        let changed=tx.execute("UPDATE approval_requests SET status=?1,approver_id=?2,consumed_at_ms=?3
        WHERE approval_id=?4 AND status='pending' AND deadline>?3 AND scope_digest=?5
        AND EXISTS(SELECT 1 FROM task_runs r JOIN queue_entries q USING(run_id)
          WHERE r.run_id=approval_requests.run_id AND r.session_id=?6 AND r.state='waiting_approval'
          AND q.lease_epoch=approval_requests.lease_epoch AND q.lease_owner=?7 AND q.lease_until>?3)",
        params![status,actor,now,id,scope(agent,meta)?,meta.session_id,self.owner])?;
        anyhow::ensure!(changed == 1, "Stale approval");
        tx.execute("UPDATE task_runs SET state='running',revision=revision+1,updated_at_ms=?
        WHERE run_id=(SELECT run_id FROM approval_requests WHERE approval_id=?)
        AND NOT EXISTS(SELECT 1 FROM approval_requests a WHERE a.run_id=task_runs.run_id AND a.status='pending')",params![now,id])?;
        tx.commit()?;
        Ok(())
    }
}
