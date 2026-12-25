//! Transport is owned by the inbox. Execution and verification are facts from
//! the durable run, never inferred from a broadcast or from assistant prose.
use crate::GatewayState;
use ea_protocol::{Op, RunEvidence, RunFailure, RunState, Submission, now_ms};
use rusqlite::{OptionalExtension, Transaction, params};

pub(crate) struct InboxAdmission<'a> {
    pub delivery_id: &'a str,
    pub worker_session_id: &'a str,
    pub lease_epoch: i64,
    pub target_agent_id: &'a str,
    pub message_id: &'a str,
}

impl InboxAdmission<'_> {
    pub fn bind(&self, tx: &Transaction<'_>, run: &str, sub: &Submission) -> anyhow::Result<()> {
        anyhow::ensure!(
            matches!(&sub.op,Op::UserTurn{in_reply_to_message_id:Some(id),initiator:Some(src),..}
            if id==self.message_id && src=="bot_delegation"),
            "Invalid inbox input"
        );
        crate::bot_conversations::check_dispatch_tx(tx, self.delivery_id)?;
        let n=tx.execute(
            "UPDATE bot_deliveries AS d SET run_id=?1,updated_at_ms=?2
             WHERE d.delivery_id=?3 AND d.status='processing' AND d.lease_until_ms>?2 AND d.lease_epoch=?4
               AND d.worker_session_id=?5 AND d.target_agent_id=?6 AND d.message_id=?7 AND (d.run_id IS NULL OR d.run_id=?1)
               AND EXISTS (SELECT 1 FROM task_runs r JOIN queue_entries q USING(run_id)
                 JOIN bot_conversations c ON c.conversation_id=d.conversation_id
                 WHERE r.run_id=?1 AND r.request_key='bc_deliv_'||d.delivery_id AND r.source='delegation'
                 AND r.session_id=d.worker_session_id AND r.requester_id=d.caller_principal_id
                 AND r.department_id=c.department_id AND NULLIF(r.project_id,'') IS NULLIF(c.project_id,'')
                 AND r.agent_id=d.target_agent_id AND c.status='open')",
            params![run,now_ms(),self.delivery_id,self.lease_epoch,self.worker_session_id,self.target_agent_id,self.message_id])?;
        anyhow::ensure!(n == 1, "Stale inbox admission");
        Ok(())
    }
}

pub(crate) struct Projection {
    pub state: Option<RunState>,
    pub verification: &'static str,
    pub reason: Option<&'static str>,
    settle: Option<&'static str>,
}

pub(crate) fn project(state: Option<&str>, raw: Option<&str>, bound: bool) -> Projection {
    use RunState::*;
    let state =
        state.and_then(|s| serde_json::from_value(serde_json::Value::String(s.into())).ok());
    let evidence = raw.and_then(|s| serde_json::from_str::<RunEvidence>(s).ok());
    let finished = evidence.as_ref().is_some_and(|e| e.turn_finished);
    let failure = evidence.as_ref().and_then(|e| e.failure);
    let reason = match failure {
        Some(RunFailure::MissingVerification) => Some("missing_verification"),
        Some(RunFailure::ToolError) => Some("tool_error"),
        Some(RunFailure::OutputTruncated) => Some("output_truncated"),
        Some(RunFailure::Interrupted) => Some("interrupted"),
        Some(RunFailure::BudgetExceeded) => Some("budget_exceeded"),
        Some(RunFailure::TurnFailed) => Some("turn_failed"),
        None => None,
    };
    let (verification, settle) = match state {
        Some(
            Accepted | Queued | Running | WaitingInput | WaitingApproval | WaitingChild | Verifying,
        ) => ("pending", None),
        Some(Failed | Cancelled | Interrupted | BudgetExceeded) => (
            "failed",
            Some(if state == Some(Cancelled) {
                "cancelled"
            } else {
                "failed"
            }),
        ),
        Some(Completed)
            if finished
                && evidence.as_ref().is_some_and(|e| {
                    e.verified
                        && !e.truncated
                        && failure.is_none()
                        && !e.tools.is_empty()
                        && e.tools.iter().all(|t| !t.reported_error)
                        && e.verification
                            .as_ref()
                            .is_some_and(|r| r.passed && r.independent_evidence)
                }) =>
        {
            ("passed", Some("completed"))
        }
        Some(Completed | NeedsReview | PartiallyCompleted | RecoveryRequired) => (
            if raw.is_some() && evidence.is_none() {
                "unknown"
            } else {
                "needs_review"
            },
            Some(if finished {
                "completed"
            } else {
                "needs_human_review"
            }),
        ),
        None if bound => ("unknown", Some("needs_human_review")),
        None => ("pending", None),
    };
    Projection {
        state,
        verification,
        reason,
        settle,
    }
}

pub(crate) fn retryable(
    status: &str,
    attempts: i64,
    max: i64,
    bound: bool,
    reason: Option<&str>,
) -> bool {
    !bound
        && attempts < max
        && (matches!(status, "failed" | "dead_letter") && reason == Some("transport_failed")
            || status == "needs_human_review" && reason == Some("target_bot_archived"))
}

// A legacy source key alone cannot establish a link. Recompute the original
// input digest and verify the durable message, worker and authorization scope.
fn restore_binding(tx: &Transaction<'_>, id: &str) -> anyhow::Result<()> {
    let mut stmt=tx.prepare(
        "SELECT r.run_id,r.input_digest,r.payload_json,d.worker_session_id,d.message_id,m.body,
           (r.session_id=d.worker_session_id AND r.requester_id=d.caller_principal_id
            AND r.department_id=c.department_id AND r.agent_id=d.target_agent_id
            AND NULLIF(r.project_id,'') IS NULLIF(c.project_id,'') AND q.queue_id IS NOT NULL)
         FROM bot_deliveries d JOIN bot_conversations c USING(conversation_id)
         JOIN bot_messages m ON m.message_id=d.message_id AND m.conversation_id=c.conversation_id
         JOIN task_runs r ON r.source='delegation' AND r.request_key='bc_deliv_'||d.delivery_id
         LEFT JOIN queue_entries q ON q.run_id=r.run_id WHERE d.delivery_id=? AND d.run_id IS NULL LIMIT 2")?;
    let mut rows = stmt.query([id])?;
    let Some(row) = rows.next()? else {
        return Ok(());
    };
    let run: String = row.get(0)?;
    let digest: String = row.get(1)?;
    let payload: String = row.get(2)?;
    let sid: Option<String> = row.get(3)?;
    let message: String = row.get(4)?;
    let body: String = row.get(5)?;
    let valid=row.get::<_,Option<bool>>(6)?==Some(true) && rows.next()?.is_none() &&
        serde_json::from_str::<Submission>(&payload).is_ok_and(|sub|{
            sid.as_ref()==Some(&sub.session_id)
            && serde_json::to_vec(&sub.op).is_ok_and(|v|blake3::hash(&v).to_hex().as_str()==digest)
            && matches!(&sub.op,Op::UserTurn{in_reply_to_message_id:Some(mid),client_turn_id:Some(key),initiator:Some(source),prompt,..}
                if mid==&message && key==&format!("bc_deliv_{id}") && source=="bot_delegation" && prompt.contains(&format!("\nMessage:\n{body}")))
        });
    if valid {
        tx.execute("UPDATE bot_deliveries SET run_id=?,status=CASE WHEN status='completed' THEN status ELSE 'processing' END WHERE delivery_id=? AND run_id IS NULL",params![run,id])?;
    } else {
        tx.execute("UPDATE bot_deliveries SET status='needs_human_review',last_error='binding_conflict',lease_until_ms=NULL WHERE delivery_id=? AND run_id IS NULL",[id])?;
    }
    Ok(())
}

pub(crate) fn reconcile_delivery(
    tx: &Transaction<'_>,
    id: &str,
    expected_epoch: Option<i64>,
) -> anyhow::Result<bool> {
    restore_binding(tx, id)?;
    let row=tx.query_row(
        "SELECT d.run_id,d.lease_epoch,r.revision,r.state,r.result_json
         FROM bot_deliveries d JOIN bot_conversations c USING(conversation_id)
         LEFT JOIN task_runs r ON r.run_id=d.run_id AND r.request_key='bc_deliv_'||d.delivery_id
          AND r.source='delegation' AND r.requester_id=d.caller_principal_id AND r.session_id=d.worker_session_id
          AND r.agent_id=d.target_agent_id AND r.department_id=c.department_id AND NULLIF(r.project_id,'') IS NULLIF(c.project_id,'')
         WHERE d.delivery_id=? AND d.status='processing' AND d.run_id IS NOT NULL",[id],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<i64>>(2)?,r.get::<_,Option<String>>(3)?,r.get::<_,Option<String>>(4)?))).optional()?;
    let Some((run, epoch, revision, state, raw)) = row else {
        return Ok(true);
    };
    if expected_epoch.is_some_and(|e| e != epoch) {
        return Ok(true);
    }
    let projection = project(state.as_deref(), raw.as_deref(), true);
    let Some(status) = projection.settle else {
        return Ok(false);
    };
    let reason = if revision.is_none() {
        Some("binding_conflict")
    } else {
        projection.reason
    };
    tx.execute(
        "UPDATE bot_deliveries SET status=?1,last_error=?2,lease_until_ms=NULL,updated_at_ms=?3
        WHERE delivery_id=?4 AND run_id=?5 AND lease_epoch=?6 AND status='processing'
        AND (?7 IS NULL OR ?7=(SELECT revision FROM task_runs WHERE run_id=?5))",
        params![status, reason, now_ms(), id, run, epoch, revision],
    )?;
    Ok(true)
}

/// Reconcile before any timeout cleanup. Filter live runs in SQL so a page of
/// waiting approvals cannot starve later terminal results.
pub(crate) fn reconcile_pending(state: &GatewayState) -> anyhow::Result<()> {
    let mut conn = state.departments.database();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let ids=tx.prepare("SELECT d.delivery_id,d.target_agent_id FROM bot_deliveries d
        LEFT JOIN task_runs r ON r.run_id=d.run_id
        WHERE (d.run_id IS NOT NULL AND d.status='processing' AND (r.state IS NULL OR
            r.state NOT IN ('accepted','queued','running','waiting_approval','waiting_input','waiting_child','verifying')))
        OR (d.run_id IS NULL AND d.last_error IS NOT 'binding_conflict'
            AND EXISTS(SELECT 1 FROM task_runs t WHERE t.source='delegation' AND t.request_key='bc_deliv_'||d.delivery_id))
        ORDER BY d.updated_at_ms,d.delivery_id LIMIT 64")?
        .query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, _) in &ids {
        reconcile_delivery(&tx, id, None)?;
    }
    tx.commit()?;
    drop(conn);
    for (_, agent) in ids {
        state.notify_agent_state_changed(&agent, &["bot_conversations"]);
    }
    Ok(())
}

pub(crate) fn observe(state: &GatewayState, id: &str, epoch: i64) -> anyhow::Result<bool> {
    let mut conn = state.departments.database();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let done = reconcile_delivery(&tx, id, Some(epoch))?;
    tx.commit()?;
    Ok(done)
}
