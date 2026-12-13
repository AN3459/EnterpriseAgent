//! Department deliveries are bound to the actual live sender and child runs.
//! Callback admission and the one-time consumption of a delivery share a transaction.
use ea_protocol::now_ms;
use rusqlite::{Transaction, params};

// Check once before provisioning a target workspace, then again while holding
// the admission write transaction. Concurrent requests can pass the first read.
pub(crate) fn check_edge(
    db: &rusqlite::Connection,
    parent: &str,
    sender: &str,
    target: &str,
    limit: u32,
) -> anyhow::Result<()> {
    let (duplicate, cycle, depth, count): (bool, bool, i64, i64) = db.query_row(
        "WITH RECURSIVE
         live(src,dst,root) AS (
           SELECT p.agent_id,c.agent_id,p.root_run_id
           FROM run_deliveries d JOIN task_runs p ON p.run_id=d.parent_run_id
           JOIN task_runs c ON c.run_id=d.child_run_id
           WHERE p.state IN ('running','waiting_approval','waiting_child')
             AND c.state IN ('queued','running','waiting_approval','waiting_child')
         ),
         reachable(agent) AS (
           SELECT ?3 UNION SELECT l.dst FROM live l JOIN reachable r ON r.agent=l.src
         ),
         ancestors(id) AS (
           SELECT ?1 UNION SELECT d.parent_run_id FROM run_deliveries d
           JOIN ancestors a ON d.child_run_id=a.id
         )
         SELECT EXISTS(SELECT 1 FROM live WHERE src=?2 AND dst=?3 AND root=r.root_run_id),
                EXISTS(SELECT 1 FROM reachable WHERE agent=?2),
                (SELECT count(*) FROM ancestors),
                (SELECT count(*) FROM run_deliveries d JOIN task_runs p ON p.run_id=d.parent_run_id
                 WHERE p.root_run_id=r.root_run_id)
         FROM task_runs r WHERE r.run_id=?1 AND r.agent_id=?2 AND r.state='running'",
        params![parent, sender, target],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    anyhow::ensure!(!duplicate, "Duplicate active delegation");
    anyhow::ensure!(!cycle, "Delegation cycle");
    anyhow::ensure!(depth <= 4, "Delegation depth exceeded");
    anyhow::ensure!(count < i64::from(limit), "Delegation budget exceeded");
    Ok(())
}

pub(crate) struct Delegation<'a> {
    pub sender: &'a str,
    pub target: &'a str,
    pub limit: u32,
    pub parent: String,
    pub session: &'a str,
    pub delivery: &'a str,
    pub mode: &'a str,
    pub timeout_secs: u64,
}

impl Delegation<'_> {
    pub fn bind(&self, tx: &Transaction<'_>, child: &str, owner: &str) -> anyhow::Result<()> {
        check_edge(tx, &self.parent, self.sender, self.target, self.limit)?;
        let now = now_ms();
        let count = tx.execute(
            "INSERT INTO run_deliveries(delivery_id,parent_run_id,child_run_id,deadline,mode)
            SELECT ?1,p.run_id,c.run_id,min(p.deadline,?2),?3
            FROM task_runs p JOIN queue_entries q USING(run_id) JOIN task_runs c ON c.run_id=?4
            WHERE p.run_id=?5 AND p.session_id=?6 AND p.requester_id=c.requester_id
              AND p.root_run_id=c.root_run_id AND p.department_id=c.department_id
              AND p.project_id IS c.project_id AND p.agent_id<>c.agent_id AND p.state='running'
              AND p.deadline>?7 AND q.lease_owner=?8 AND q.lease_until>?7
              AND c.agent_id=?9 AND c.request_key='bot_ct_'||?1 AND c.source='delegation'",
            params![
                self.delivery,
                now + (self.timeout_secs.clamp(1, 3600) * 1000) as i64,
                self.mode,
                child,
                self.parent,
                self.session,
                now,
                owner,
                self.target
            ],
        )?;
        anyhow::ensure!(
            count == 1,
            "Delegation requires a live sender in the same scope"
        );
        Ok(())
    }
}

pub(crate) fn bind_callback(tx: &Transaction<'_>, id: &str, key: &str) -> anyhow::Result<()> {
    let delivery = key
        .strip_prefix("cb_turn_")
        .ok_or_else(|| anyhow::anyhow!("Missing delivery identity"))?;
    let count=tx.execute("UPDATE run_deliveries SET callback_run_id=?1,status='queued'
        WHERE delivery_id=?2 AND mode='async' AND deadline>?3 AND status='dispatched'
        AND callback_run_id IS NULL AND EXISTS (
          SELECT 1 FROM task_runs p JOIN task_runs c ON c.run_id=?1
          WHERE p.run_id=run_deliveries.parent_run_id AND p.session_id=c.session_id
            AND p.requester_id=c.requester_id AND p.department_id=c.department_id
            AND p.project_id IS c.project_id AND p.agent_id=c.agent_id AND p.root_run_id=c.root_run_id
            AND (p.state IN ('running','waiting_approval','waiting_child')
              OR (p.state IN ('needs_review','completed') AND json_extract(p.result_json,'$.turn_finished')=1)))",
        params![id,delivery,now_ms()])?;
    anyhow::ensure!(count == 1, "Delivery expired or invalidated");
    Ok(())
}

pub(crate) fn claim_callback(tx: &Transaction<'_>, queue: &str) -> rusqlite::Result<bool> {
    let callback: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_runs JOIN queue_entries USING(run_id)
        WHERE queue_id=? AND source='callback')",
        [queue],
        |r| r.get(0),
    )?;
    if !callback {
        return Ok(true);
    }
    tx.execute(
        "UPDATE run_deliveries SET status='consumed' WHERE callback_run_id=(
        SELECT run_id FROM queue_entries WHERE queue_id=?1) AND status='queued' AND deadline>?2
        AND EXISTS(SELECT 1 FROM task_runs r WHERE r.run_id=run_deliveries.child_run_id
          AND r.state IN ('needs_review','completed') AND json_extract(r.result_json,'$.turn_finished')=1)",
        params![queue, now_ms()],
    )
    .map(|n| n == 1)
}

impl crate::execution_store::ExecutionStore {
    // The actor emits TurnCompleted before the queue driver commits the result.
    // Wait for that commit before consuming the callback, including fast models.
    pub async fn child_finished(&self, delivery: &str) -> bool {
        let wait = async {
            loop {
                let committed = self.settled.notified();
                let state = self.db.lock().query_row(
                    "SELECT r.state,coalesce(json_extract(r.result_json,'$.turn_finished'),0)
                     FROM run_deliveries d JOIN task_runs r ON d.child_run_id=r.run_id
                     WHERE d.delivery_id=? AND d.status='dispatched' AND d.deadline>?",
                    params![delivery, now_ms()],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
                );
                match state {
                    Ok((s, true)) if matches!(s.as_str(), "needs_review" | "completed") => return true,
                    Ok((s, _)) if matches!(s.as_str(), "running" | "waiting_approval" | "verifying") => {
                        committed.await
                    }
                    _ => return false,
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), wait)
            .await
            .unwrap_or(false)
    }
}

impl crate::GatewayState {
    pub(crate) fn authorize_delivery(
        &self,
        delivery: &str,
        sender: &str,
    ) -> Result<(), ea_core::BotRouterError> {
        use rusqlite::OptionalExtension;
        let denied = || ea_core::BotRouterError::Unauthorized("Delivery unavailable".into());
        let binding=self.executions.db.lock().query_row(
            "SELECT p.agent_id,p.session_id,p.requester_id,c.session_id FROM run_deliveries d
             JOIN task_runs p ON d.parent_run_id=p.run_id JOIN task_runs c ON c.run_id=d.child_run_id
             WHERE d.delivery_id=?",[delivery],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,
                 r.get::<_,String>(2)?,r.get::<_,String>(3)?))).optional().map_err(|_|denied())?;
        let Some((agent, sid, owner, child)) = binding else {
            return Ok(());
        };
        let run = ea_llm::Run::current().ok_or_else(denied)?;
        if sender != agent
            || run.context.session_id.as_ref() != Some(&sid)
            || run.context.principal_id.as_ref() != Some(&owner)
        {
            return Err(denied());
        }
        let caller = self.agent_store.resolve_principal(&owner);
        for session in [&sid, &child] {
            let meta = self
                .session_store
                .get(session)
                .ok()
                .flatten()
                .ok_or_else(denied)?;
            let job = meta
                .agent_id
                .as_deref()
                .and_then(|id| self.agent_store.get(id).ok().flatten())
                .ok_or_else(denied)?;
            if !self.can_read_session(&caller, &meta)
                || !job.is_visible_to_principal(&caller)
                || !job.allow_bot_collaboration
                || !crate::WorkspaceResolver(self).check(&meta)
            {
                return Err(denied());
            }
        }
        Ok(())
    }
}
