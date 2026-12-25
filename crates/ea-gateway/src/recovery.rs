use crate::{GatewayState, WorkspaceResolver};
use ea_protocol::{Op, Submission};
use std::sync::Arc;

impl GatewayState {
    pub(crate) async fn recover_runs(self: &Arc<Self>) -> anyhow::Result<()> {
        self.executions
            .recovered
            .get_or_try_init(|| async {
                crate::bot_conversations::recover_bot_deliveries_on_startup(self)?;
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
                if let Ok(pending_inputs) = self.executions.list_pending_session_inputs_for_recovery() {
                    let mut seen_pairs = std::collections::HashSet::new();
                    for (sid, pid, mid, payload, atts_json) in pending_inputs {
                        if !seen_pairs.insert((sid.clone(), pid.clone())) {
                            continue;
                        }
                        if self.sessions.contains_key(&sid)
                            && self.session_hub(&sid).lock.lock().is_some()
                        {
                            continue;
                        }
                        let Some(meta) = self.session_store.get(&sid).ok().flatten() else {
                            let _ = self.executions.cancel_unconsumed_inputs_for_session(&sid, &pid);
                            continue;
                        };
                        let caller = self.agent_store.resolve_principal(&pid);
                        let access_ok = meta.caller_id.as_deref() == Some(pid.as_str())
                            && self.can_read_session(&caller, &meta)
                            && (meta.department_id.is_none() || WorkspaceResolver(self).check(&meta));
                        let agent_ok = meta.agent_id.as_deref().is_none_or(|aid| {
                            self.agent_store
                                .get(aid)
                                .ok()
                                .flatten()
                                .is_some_and(|a| a.is_visible_to_principal(&caller))
                        });
                        if !access_ok || !agent_ok {
                            let _ = self.executions.cancel_unconsumed_inputs_for_session(&sid, &pid);
                            continue;
                        }
                        let Some(attachments)=serde_json::from_str::<Vec<ea_protocol::AttachmentRef>>(&atts_json).ok()
                            .and_then(|items|crate::attachments::resolve_turn_attachments(&self.data_dir,&sid,&items).ok()) else{
                            self.executions.db.lock().execute(
                                "UPDATE session_inputs SET state='rejected', reason_code='attachment_revalidation_required', updated_at_ms=? WHERE session_id=? AND principal_id=? AND client_message_id=? AND state IN ('received','attached')",
                                rusqlite::params![ea_protocol::now_ms(),sid,pid,mid])?;
                            seen_pairs.remove(&(sid.clone(),pid.clone()));
                            continue;
                        };
                        if let Some(handle) = self.ensure_session_loaded(&sid).await {
                            let resume=self.executions.db.lock().query_row(
                                "SELECT s.run_id,s.checkpoint_revision,i.created_at_ms FROM session_inputs i JOIN task_segments s USING(session_id,run_id)
                                 WHERE i.session_id=? AND i.principal_id=? AND i.client_message_id=? AND i.reason_code='recover_read_only' AND s.phase='returned' ORDER BY s.segment_no DESC LIMIT 1",
                                rusqlite::params![sid,pid,mid],|r|Ok((r.get::<_,String>(0)?,r.get::<_,u64>(1)?,r.get::<_,i64>(2)?)));
                            let resume=match resume{
                                Ok((id,revision,born))=>{
                                    let remaining=(born+3_600_000).saturating_sub(ea_protocol::now_ms());
                                    if remaining<=0 || meta.department_id.is_some() || meta.project_id.is_some() || meta.agent_id.as_ref().is_some_and(|id|self.agent_store.get(id).ok().flatten().is_none_or(|a|a.kind!=ea_protocol::AgentKind::Personal)){
                                        self.executions.db.lock().execute("UPDATE session_inputs SET state='rejected',reason_code='claimed_needs_review' WHERE session_id=? AND principal_id=? AND client_message_id=?",rusqlite::params![sid,pid,mid])?;
                                        continue;
                                    }
                                    Some(ea_llm::Run::recovering(id.parse()?,revision,std::time::Duration::from_millis(remaining as u64)))
                                }
                                Err(rusqlite::Error::QueryReturnedNoRows)=>None,
                                Err(e)=>return Err(e.into()),
                            };
                            let recovery_sub = Submission {
                                id: format!("rec_{}", uuid::Uuid::new_v4().simple()),
                                session_id: sid.clone(),
                                op: Op::UserTurn {
                                    prompt: if payload.prompt.trim().is_empty() {
                                        "Continue processing pending messages.".to_string()
                                    } else {
                                        payload.prompt
                                    },
                                    author: Some(ea_protocol::MessageAuthor::from_principal(&caller)),
                                    mentioned_agent_ids: payload.mentioned_agent_ids,
                                    reply_to_seq: payload.reply_to_seq,
                                    attachments,
                                    client_turn_id: Some(mid),
                                    display_text: payload.display_text,
                                    initiator: payload.initiator,
                                    delivery_mode: None,
                                    in_reply_to_message_id: None,
                                    client_stream_id: None,
                                    client_seq: None,
                                    pending_attachments: Vec::new(),
                                },
                            };
                            let hub = self.session_hub(&sid);
                            let mut guard = hub.lock.lock();
                            let bound_agent = meta
                                .agent_id
                                .as_deref()
                                .and_then(|aid| self.agent_store.get(aid).ok().flatten());
                            if let Some(agent) = bound_agent.as_ref().filter(|a| {
                                a.kind == ea_protocol::AgentKind::TeamBot
                                    && meta.source_repo_cwd.is_none()
                            }) {
                                if let Ok((qid, rid)) = self.team_bot_queues.submit_with_run(
                                    self,
                                    agent,
                                    &handle,
                                    &caller,
                                    recovery_sub,
                                    None,
                                ) {
                                    *guard = Some(crate::continuous_chat::ActiveTurnRegistration {
                                        run_id: Some(rid),
                                        queue_id: Some(qid),
                                        principal_id: pid,
                                        explicit_stopped: false,
                                        legacy_mode: false,
                                    });
                                }
                            } else {
                                let run = resume.unwrap_or_else(||ea_llm::Run::new(ea_llm::Purpose::Main));
                                let rid = run.context.run_id.to_string();
                                if run.enter(|| handle.submit(recovery_sub)).is_ok() {
                                    *guard = Some(crate::continuous_chat::ActiveTurnRegistration {
                                        run_id: Some(rid),
                                        queue_id: None,
                                        principal_id: pid,
                                        explicit_stopped: false,
                                        legacy_mode: false,
                                    });
                                }
                            }
                        }
                    }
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
        let (sid,owner,agent,payload,digest,department,project,inbox)=self.executions.db.lock().query_row(
            "SELECT r.session_id,r.requester_id,r.agent_id,r.payload_json,r.input_digest,r.department_id,r.project_id,d.message_id
             FROM task_runs r JOIN queue_entries q USING(run_id)
             LEFT JOIN bot_deliveries d ON d.run_id=r.run_id AND r.request_key='bc_deliv_'||d.delivery_id
                 AND d.status='processing' AND d.worker_session_id=r.session_id AND d.caller_principal_id=r.requester_id
                 AND d.target_agent_id=r.agent_id AND r.source='delegation'
             WHERE q.queue_id=? AND r.state='queued' AND q.lease_epoch=0 AND (r.source='human' OR d.delivery_id IS NOT NULL)",
            [id],|r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,
            r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,Option<String>>(6)?,r.get::<_,Option<String>>(7)?)))?;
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
            match inbox {
                None=>matches!(&sub.op,Op::UserTurn{attachments,author:Some(_),initiator:None,..} if attachments.is_empty()),
                Some(mid)=>sid.starts_with("bcw_") && matches!(&sub.op,Op::UserTurn{attachments,author:None,initiator:Some(source),in_reply_to_message_id:Some(reply),..}
                    if source=="bot_delegation" && reply==&mid && attachments.is_empty()),
            },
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
