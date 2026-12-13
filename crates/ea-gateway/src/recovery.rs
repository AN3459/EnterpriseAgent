use crate::{GatewayState, WorkspaceResolver};
use ea_protocol::{Op, Submission};
use std::sync::Arc;

impl GatewayState {
    pub(crate) async fn recover_runs(self: &Arc<Self>) -> anyhow::Result<()> {
        self.executions.recovered.get_or_try_init(||async {
            let pending={
                let db=self.executions.db.lock();
                let mut stmt=db.prepare("SELECT q.queue_id,r.session_id,r.requester_id,r.agent_id,r.payload_json,r.input_digest
                FROM task_runs r JOIN queue_entries q ON q.run_id=r.run_id WHERE r.state='queued' ORDER BY q.enqueue_seq")?;
                stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            for (id,sid,owner,agent,payload,digest) in pending {
                let replay=async {
                    let mut sub:Submission=serde_json::from_str(&payload)?;
                    anyhow::ensure!(blake3::hash(&serde_json::to_vec(&sub.op)?).to_hex().as_str()==digest && sub.session_id==sid,"Invalid saved input");
                    let caller=self.agent_store.list_principals()?.into_iter().find(|p|p.id==owner).ok_or_else(||anyhow::anyhow!("Missing requester"))?;
                    let profile=self.agent_store.get(&agent)?.filter(|p|p.is_visible_to_principal(&caller)).ok_or_else(||anyhow::anyhow!("Missing job"))?;
                    let meta=self.session_store.get(&sid)?.ok_or_else(||anyhow::anyhow!("Missing session"))?;
                    anyhow::ensure!(meta.department_id.is_some() && meta.agent_id.as_ref()==Some(&agent) && self.can_read_session(&caller,&meta) && WorkspaceResolver(self).check(&meta),"Access revoked");
                    let Op::UserTurn{attachments,..}=&mut sub.op else {anyhow::bail!("Unsupported saved operation")};
                    let current=crate::attachments::resolve_turn_attachments(&self.data_dir,&sid,attachments).map_err(anyhow::Error::msg)?;
                    anyhow::ensure!(current==*attachments && attachments.is_empty(),"Review attached inputs before replay");
                    let handle=self.ensure_session_loaded(&sid).await.ok_or_else(||anyhow::anyhow!("Unavailable session"))?;
                    self.team_bot_queues.submit_inner(self,&profile,&handle,&caller,sub,None,Some(&id))
                }.await;
                if replay.is_err(){self.executions.reject_queued(&id,"needs_review");}
            }
            Ok::<(),anyhow::Error>(())
        }).await?;
        Ok(())
    }
}
