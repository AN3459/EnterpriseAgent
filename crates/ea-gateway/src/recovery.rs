use crate::{GatewayState, WorkspaceResolver};
use ea_protocol::{Op, Submission};
use std::sync::Arc;

impl GatewayState {
    pub(crate) async fn recover_runs(self: &Arc<Self>) -> anyhow::Result<()> {
        self.executions
            .recovered
            .get_or_try_init(|| async {
                let pending = {
                    let db = self.executions.db.lock();
                    let mut stmt = db.prepare(
                        "SELECT q.queue_id FROM queue_entries q JOIN task_runs r USING(run_id)
                    LEFT JOIN run_links l USING(run_id) WHERE r.state='queued' ORDER BY CASE WHEN l.kind='fallback' THEN 0 ELSE 1 END,q.enqueue_seq",
                    )?;
                    stmt.query_map([], |r| r.get::<_, String>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()?
                };
                for id in pending {
                    self.replay_queued(&id).await;
                }
                Ok::<(), anyhow::Error>(())
            })
            .await?;
        Ok(())
    }

    pub(crate) async fn replay_queued(self: &Arc<Self>, id: &str) {
        if self.try_replay(id).await.is_err() {
            self.executions.reject_queued(id, "needs_review");
        }
    }

    async fn try_replay(self: &Arc<Self>, id: &str) -> anyhow::Result<()> {
        let (sid,owner,agent,payload,digest,department,project)=self.executions.db.lock().query_row(
            "SELECT r.session_id,r.requester_id,r.agent_id,r.payload_json,r.input_digest,r.department_id,r.project_id
             FROM task_runs r JOIN queue_entries q USING(run_id)
             WHERE q.queue_id=? AND r.state='queued' AND q.lease_epoch=0 AND r.source='human'",
            [id],|r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,
            r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,Option<String>>(6)?)))?;
        let sub: Submission = serde_json::from_str(&payload)?;
        anyhow::ensure!(
            blake3::hash(&serde_json::to_vec(&sub.op)?)
                .to_hex()
                .as_str()
                == digest
                && sub.session_id == sid,
            "Invalid saved input"
        );
        let caller = self
            .agent_store
            .list_principals()?
            .into_iter()
            .find(|p| p.id == owner)
            .ok_or_else(|| anyhow::anyhow!("Missing requester"))?;
        let profile = self
            .agent_store
            .get(&agent)?
            .filter(|p| p.is_visible_to_principal(&caller))
            .ok_or_else(|| anyhow::anyhow!("Missing job"))?;
        let meta = self
            .session_store
            .get(&sid)?
            .ok_or_else(|| anyhow::anyhow!("Missing session"))?;
        anyhow::ensure!(
            meta.department_id.as_ref() == Some(&department)
                && meta.project_id == project
                && meta.agent_id.as_ref() == Some(&agent)
                && meta.source_repo_cwd.is_none()
                && self.can_read_session(&caller, &meta)
                && WorkspaceResolver(self).check(&meta),
            "Access revoked"
        );
        anyhow::ensure!(
            matches!(&sub.op,Op::UserTurn{attachments,author:Some(_),initiator:None,..} if attachments.is_empty()),
            "Review attached inputs before replay"
        );
        let handle = self
            .ensure_session_loaded(&sid)
            .await
            .ok_or_else(|| anyhow::anyhow!("Unavailable session"))?;
        self.team_bot_queues.submit_inner(
            self,
            &profile,
            &handle,
            &caller,
            sub,
            None,
            Some(id),
            None,
        )
    }
}
