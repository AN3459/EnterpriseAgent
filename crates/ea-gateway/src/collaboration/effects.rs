use super::*;

pub(super) fn unresolved(tx: &Connection, work: &str) -> Result<bool> {
    Ok(tx.prepare("SELECT 1 FROM collab_operations WHERE work_id=? AND state IN ('reserved','in_flight','unknown')")?.exists([work])?)
}

use ea_llm::accounting::{EffectGuard, EffectPermit};

#[derive(Clone)]
pub(super) struct Permit {
    guard: HostGuard,
    key: String,
    epoch: i64,
    revision: i64,
}

pub(super) fn prepare_tx(
    tx: &Connection,
    run: &str,
    owner: &str,
    tool: &str,
    args: &Value,
) -> Result<(String, i64, i64)> {
    let (b, epoch, policy) = current(tx, run, owner, true)?;
    ensure!(policy.enabled, "work_not_enabled");
    let (dept,project,intent,input):(String,Option<String>,String,String)=tx.query_row(
        "SELECT department_id,project_id,intent_key,input_digest FROM collab_work_items JOIN collab_roots USING(root_id) WHERE work_id=?",
        [&b.work],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    // Opaque shell commands and multi-file patches share a conservative workspace lock.
    let resource = if tool == "shared_publish" {
        digest(&json!([dept, project, "shared", args["logical_path"]]))
    } else if tool == "run_shell"
        && let Some(sid) = tx
            .query_row(
                "SELECT s.session_id FROM rd_gate_sessions s JOIN task_runs t USING(session_id)
         WHERE t.run_id=? AND s.job_code IN ('qa','secops')",
                [run],
                |r| r.get::<_, String>(0),
            )
            .optional()?
    {
        // Detached worktrees do not share files. The host shell semaphore still applies.
        digest(&json!(["detached", dept, project, sid]))
    } else {
        digest(&json!(["workspace", dept, project]))
    };
    let scope = digest(&json!([tool, args, resource]));
    let key = digest(&json!([1, b.root, intent, b.revision, input, scope]));
    ensure!(!unresolved(tx, &b.work)?, "needs_human_review");
    let n=tx.execute("INSERT INTO collab_operations(operation_key,work_id,root_revision,owner_epoch,input_digest,scope_digest,
        resource_key,external_key,run_id,state,updated_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?1,?8,'reserved',?9)
        ON CONFLICT(operation_key) DO UPDATE SET owner_epoch=excluded.owner_epoch,run_id=excluded.run_id,
            approval_id=NULL,state='reserved',updated_at_ms=excluded.updated_at_ms
        WHERE collab_operations.state='no_effect' AND collab_operations.work_id=excluded.work_id",
        params![key,b.work,b.revision,epoch,input,scope,resource,run,now_ms()])?;
    ensure!(n == 1, "effect_already_recorded");
    Ok((key, epoch, b.revision))
}

pub(super) fn begin_tx(
    tx: &Connection,
    run: &str,
    owner: &str,
    key: &str,
    epoch: i64,
    revision: i64,
    approval: Option<&str>,
) -> Result<()> {
    let (b, e, _) = current(tx, run, owner, true)?;
    ensure!(e == epoch && b.revision == revision, "stale_permit");
    let n=tx.execute("UPDATE collab_operations SET state='in_flight',updated_at_ms=?1,approval_id=?2
        WHERE operation_key=?3 AND run_id=?4 AND root_revision=?5 AND owner_epoch=?6 AND state='reserved' AND work_id=?7
        AND (?2 IS NULL OR EXISTS(SELECT 1 FROM approval_requests a JOIN queue_entries q USING(run_id)
          WHERE a.run_id=?4 AND a.approval_id=?2 AND a.lease_epoch=q.lease_epoch AND a.status='approved'
          AND a.consumed_at_ms IS NOT NULL AND a.deadline>?1))",
        params![now_ms(),approval,key,run,revision,epoch,b.work])?;
    ensure!(n == 1, "invalid_effect_permit");
    Ok(())
}

pub(super) fn receipt_tx(
    tx: &Connection,
    run: &str,
    key: &str,
    epoch: i64,
    confirmed: bool,
    receipt: &str,
) -> Result<()> {
    let hash = digest(&json!([confirmed, receipt]));
    let event = digest(&json!([epoch, run, hash]));
    let n=tx.execute("INSERT OR IGNORE INTO collab_operation_events SELECT operation_key,?,?,run_id,owner_epoch,?
        FROM collab_operations WHERE operation_key=? AND run_id=? AND owner_epoch=?",
        params![event,hash,now_ms(),key,run,epoch])?;
    if n == 0 {
        return Ok(());
    }
    tx.execute(
        "UPDATE collab_operations SET state=CASE
        WHEN state='reserved' THEN 'no_effect'
        WHEN state='confirmed' AND receipt<>?1 THEN 'unknown'
        WHEN state='in_flight' AND ?2 THEN 'confirmed'
        ELSE 'unknown' END,receipt=?1,updated_at_ms=?3
        WHERE operation_key=?4 AND run_id=?5 AND owner_epoch=?6 AND state<>'no_effect'",
        params![hash, confirmed, now_ms(), key, run, epoch],
    )?;
    Ok(())
}

impl EffectGuard for HostGuard {
    fn prepare(
        &self,
        tool: &str,
        args: &Value,
        _call: &str,
    ) -> Result<Option<Arc<dyn EffectPermit>>, String> {
        match tool {
            "read_file"
            | "list_dir"
            | "search_files"
            | "list_files"
            | "task_state"
            | "ask_user_question"
            | "office_inspect"
            | "office_render_preview"
            | "code_graph_search"
            | "memory_search"
            | "web_fetch"
            | "activate_skill"
            | "search_tool"
            | "list_routines"
            | "scan_oss_vulnerabilities"
            | "bot_list_agents"
            | "bot_search_agents"
            | "bot_get_agent_transcript_tail" => return Ok(None),
            "bot_message_send"
                if args["kind"]
                    .as_str()
                    .and_then(ea_protocol::BotMessageKind::from_wire)
                    .unwrap_or(ea_protocol::BotMessageKind::Delegation)
                    == ea_protocol::BotMessageKind::Delegation =>
            {
                self.write(|tx, owner| current(tx, &self.run, owner, true))
                    .map_err(|e| e.to_string())?;
                return Ok(None);
            }
            "bot_await_turn" | "bot_thread_read" | "shared_list" | "shared_read"
            | "bot_message_send" | "bot_message_reply" | "spawn_subagent" => return Ok(None),
            "bot_send_prompt" => {
                self.write(|tx, owner| current(tx, &self.run, owner, true))
                    .map_err(|e| e.to_string())?;
                return Ok(None);
            }
            "edit_file" | "apply_patch" | "office_edit" | "run_shell" | "shared_publish" => {}
            _ => return Err("needs_human_review: unregistered write adapter".into()),
        }
        let (key, epoch, revision) = self
            .write(|tx, owner| prepare_tx(tx, &self.run, owner, tool, args))
            .map_err(|e| e.to_string())?;
        Ok(Some(Arc::new(Permit {
            guard: self.clone(),
            key,
            epoch,
            revision,
        })))
    }
}

impl EffectPermit for Permit {
    fn begin(&self, approval: Option<&str>) -> Result<(), String> {
        self.guard
            .write(|tx, owner| {
                begin_tx(
                    tx,
                    &self.guard.run,
                    owner,
                    &self.key,
                    self.epoch,
                    self.revision,
                    approval,
                )
            })
            .map_err(|e| e.to_string())
    }

    fn finish(&self, confirmed: bool, receipt: &str) {
        if let Err(error) = self.guard.write(|tx, _| {
            receipt_tx(
                tx,
                &self.guard.run,
                &self.key,
                self.epoch,
                confirmed,
                receipt,
            )
        }) {
            tracing::error!(%error,key=%self.key,"Effect receipt requires reconciliation");
        }
    }
}
