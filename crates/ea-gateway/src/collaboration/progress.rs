//! Progress is derived from durable host receipts. Message text cannot reset a sequence.
use super::*;
use ea_protocol::{
    DisputeKind, EventMsg, NotificationPriority, UserQuestionItem, UserQuestionOption,
};

fn fingerprint(tx: &Connection, root: &str) -> Result<String> {
    let (head,spec,seq):(Option<String>,Option<String>,i64)=tx.query_row(
        "WITH runs AS (SELECT t.* FROM task_runs t JOIN collab_work_runs c USING(run_id)
             JOIN collab_work_items w USING(work_id) WHERE w.root_id=?1)
        SELECT (SELECT json_extract(result_json,'$.verification.engineering.head_commit') FROM runs
            WHERE json_valid(result_json) AND json_extract(result_json,'$.verification.engineering.head_commit') IS NOT NULL
            ORDER BY updated_at_ms DESC,run_id DESC LIMIT 1),
            (SELECT v.digest FROM message_artifacts a JOIN bot_messages m USING(message_id)
             JOIN shared_versions v ON v.entry_id=a.entry_id AND v.version=a.version AND v.digest=a.digest
             WHERE m.collab_root_id=?1 AND v.revoked=0 ORDER BY v.created_at_ms DESC,v.rowid DESC LIMIT 1),
            coalesce((SELECT max(i.server_seq) FROM runs r JOIN session_inputs i ON i.session_id=r.session_id
                AND i.principal_id=r.requester_id WHERE r.source='human' AND i.state NOT IN ('cancelled','rejected')),0)",
        [root],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    Ok(digest(&json!([head, spec, seq])))
}

fn hold(
    tx: &Connection,
    root: &str,
    work: &str,
    reason: &str,
    question: &str,
    origin: &str,
) -> Result<()> {
    let (actor,admin):(String,String)=tx.query_row("SELECT requester_id,owner_principal_id FROM collab_roots r JOIN departments d ON d.id=r.department_id WHERE root_id=?",[root],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let sid:Option<String>=tx.query_row("SELECT session_id FROM task_runs t JOIN collab_work_runs c USING(run_id) JOIN collab_work_items w USING(work_id)
        WHERE w.root_id=? AND t.requester_id=? AND t.source='human' ORDER BY t.created_at_ms,t.run_id LIMIT 1",params![root,actor],|r|r.get(0)).optional()?
        .or(tx.query_row("SELECT session_id FROM collab_employee_sessions WHERE root_id=? AND principal_id=?",params![root,actor],|r|r.get(0)).optional()?)
        .or_else(||(!origin.is_empty() && !origin.starts_with("gw_") && !origin.starts_with("wfs_")).then(||origin.to_owned()));
    work::hold_root_tx(tx, root)?;
    tx.execute(
        "UPDATE collab_roots SET reason_code=? WHERE root_id=?",
        params![reason, root],
    )?;
    tx.execute("UPDATE collab_work_items SET state='review',version=version+1 WHERE work_id=? AND state='satisfied'",[work])?;
    tx.execute("UPDATE bot_deliveries SET status='needs_human_review',lease_until_ms=NULL,lease_epoch=lease_epoch+1,last_error=?,updated_at_ms=?
        WHERE message_id IN (SELECT message_id FROM bot_messages WHERE collab_root_id=?) AND run_id IS NULL AND status IN ('queued','processing')",
        params![reason,now_ms(),root])?;
    tx.execute(
        "INSERT OR IGNORE INTO collab_escalations VALUES(?,?,?,?,?,?,?)",
        params![
            root,
            work,
            reason,
            sid,
            if reason == "spec_ambiguity" && sid.is_some() {
                actor
            } else {
                admin
            },
            crate::evidence::capped(question, 1024),
            now_ms()
        ],
    )?;
    Ok(())
}

pub(crate) fn handoff(tx: &Connection, root: &str, work: &str) -> Result<bool> {
    let fp = fingerprint(tx, root)?;
    let n:i64=tx.query_row("UPDATE collab_roots SET handoff_hops_since_progress=CASE WHEN last_progress_fingerprint=?1
        THEN handoff_hops_since_progress+1 ELSE 0 END,last_progress_fingerprint=?1 WHERE root_id=?2 AND state='active'
        RETURNING handoff_hops_since_progress",params![fp,root],|r|r.get(0))?;
    if n < 3 {
        return Ok(false);
    }
    hold(tx, root, work, "no_progress_ceremony_loop", "", "")?;
    Ok(true)
}

pub(crate) fn message(
    tx: &Connection,
    root: &str,
    work: &str,
    req: &ea_core::bot_router::BotMessageSendRequest,
    mid: &str,
    target: &str,
    active: bool,
) -> Result<bool> {
    if let Some(kind) = req.dispute_kind {
        let v = json!(kind);
        let reason = v.as_str().unwrap();
        tx.execute(
            "UPDATE bot_messages SET dispute_kind=? WHERE message_id=?",
            params![reason, mid],
        )?;
        match kind {
            DisputeKind::EvidenceMismatch => {
                ensure!(req.reply_to_message_id.is_some() && active && tx.prepare("SELECT 1 FROM collab_work_runs c JOIN task_runs t USING(run_id)
                  JOIN collab_work_items w USING(work_id) WHERE w.root_id=? AND t.agent_id=? AND c.role IN ('origin','executor')")?
                  .exists(params![root,target])?,"evidence_mismatch_requires_executor");
            }
            _ => {
                hold(tx, root, work, reason, &req.body, &req.sender_session_id)?;
                return Ok(true);
            }
        }
    }
    if active
        && (req.kind.triggers_turn() || req.action_required == Some(true))
        && ea_llm::Run::current().is_some()
    {
        return handoff(tx, root, work);
    }
    Ok(false)
}

pub(crate) fn approval(tx: &Connection, id: &str, now: i64) -> Result<bool> {
    let Some((root,work))=tx.query_row("SELECT root_id,c.work_id FROM approval_requests a JOIN collab_work_runs c USING(run_id)
        JOIN collab_work_items w USING(work_id) WHERE a.approval_id=?",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()? else{return Ok(false)};
    tx.execute(
        "INSERT INTO collab_approval_events VALUES(?,?,?)",
        params![id, work, now],
    )?;
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM collab_approval_events WHERE work_id=? AND created_at_ms>?",
        params![work, now - 600000],
        |r| r.get(0),
    )?;
    if count <= 5 {
        return Ok(false);
    }
    hold(tx, &root, &work, "approval_storm_throttled", "", "")?;
    tx.execute("UPDATE task_runs SET state='needs_review',updated_at_ms=?,revision=revision+1 WHERE run_id=(SELECT run_id FROM approval_requests WHERE approval_id=?)",params![now,id])?;
    Ok(true)
}

pub(crate) async fn notify(state: &Arc<GatewayState>, root: &str) {
    let Ok((reason,sid,actor,text))=state.executions.db.lock().query_row(
        "SELECT reason_code,session_id,principal_id,question FROM collab_escalations WHERE root_id=?",[root],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))) else{return};
    if reason == "spec_ambiguity"
        && let Some(sid) = &sid
        && let Some(handle) = state.ensure_session_loaded(sid).await
        && handle.meta.lock().caller_id.as_deref() == Some(&actor)
    {
        handle.emit_event_msg(EventMsg::UserQuestionRequired{
            request_id:format!("spec_{root}"),call_id:"ask_user_question".into(),requested_by:Some(actor.clone()),speaker:None,
            questions:vec![UserQuestionItem{id:"spec_ambiguity".into(),header:"Specification decision".into(),
                question:format!("Clarify the requirement and pin a new shared/specs version before resuming.\n{text}"),multi_select:false,options:["Clarify and revise","Keep paused"].into_iter().map(|label|UserQuestionOption{label:label.into(),description:String::new()}).collect()}]
        });
    }
    let _ = state.notifications.insert(
        &actor,
        "bot_collab_needs_review",
        NotificationPriority::Warning,
        "Collaboration paused for review",
        &format!("{root}: {reason}"),
        None,
        None,
        sid.as_deref().filter(|_| reason == "spec_ambiguity"),
        None,
        None,
    );
}
