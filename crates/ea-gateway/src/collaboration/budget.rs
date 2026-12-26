use super::*;
use ea_llm::{
    LlmError,
    accounting::{CollabMeter, MeterUsage, ModelAttempt},
};

fn spent(tx: &Connection, root: &str) -> Result<(i64, bool)> {
    Ok(tx.query_row("SELECT COALESCE(sum(CASE state WHEN 'settled' THEN completion_tokens WHEN 'released' THEN 0 ELSE reserved_limit END),0),
        coalesce(max(completion_tokens>reserved_limit),0) FROM collab_model_attempts WHERE root_id=?",[root],|r|Ok((r.get(0)?,r.get(1)?)))?)
}

pub(super) fn reserve_tx(
    tx: &Connection,
    run: &str,
    owner: &str,
    attempt: ModelAttempt,
    mode: BudgetMode,
) -> Result<()> {
    let (b, _, limits) = current(tx, run, owner, false)?;
    let (used, exceeded) = spent(tx, &b.root)?;
    let limit = i64::try_from(attempt.limit)?;
    let reject = exceeded || used.checked_add(limit).is_none_or(|n| n > limits.tokens);
    ensure!(
        !reject || mode == BudgetMode::Observe,
        "collaboration_token_limit"
    );
    tx.execute("INSERT INTO collab_model_attempts(call_id,attempt_no,root_id,run_id,purpose,reserved_limit,pool_wait_ms,state,would_reject,updated_at_ms)
        VALUES(?,?,?,?,?,?,?,'reserved',?,?)",params![attempt.call_id.to_string(),attempt.attempt_no,b.root,run,format!("{:?}",attempt.purpose),
        limit,attempt.pool_wait_ms,reject,now_ms()])?;
    Ok(())
}

pub(super) fn send_tx(
    tx: &Connection,
    run: &str,
    owner: &str,
    a: ModelAttempt,
    mode: BudgetMode,
) -> Result<()> {
    let (b, _, limits) = current(tx, run, owner, false)?;
    let (used, exceeded) = spent(tx, &b.root)?;
    ensure!(
        mode == BudgetMode::Observe || (!exceeded && used <= limits.tokens),
        "collaboration_token_limit"
    );
    ensure!(tx.execute("UPDATE collab_model_attempts SET state='sent',sent_at_ms=?1,updated_at_ms=?1
        WHERE call_id=?2 AND attempt_no=?3 AND root_id=?4 AND run_id=?5 AND state='reserved' AND reserved_limit=?6",
        params![now_ms(),a.call_id.to_string(),a.attempt_no,b.root,run,a.limit])?==1,"invalid_attempt");
    Ok(())
}

pub(super) fn finish_tx(
    tx: &Connection,
    run: &str,
    a: ModelAttempt,
    usage: Option<MeterUsage>,
) -> Result<()> {
    let call = a.call_id.to_string();
    if let Some(u) = usage {
        let receipt = digest(&json!([
            call,
            a.attempt_no,
            u.prompt,
            u.generated,
            u.cached,
            u.reasoning
        ]));
        let n=tx.execute("UPDATE collab_model_attempts SET state='settled',completion_tokens=?,reasoning_tokens=?,prompt_tokens=?,
            cached_tokens=?,receipt_digest=?,updated_at_ms=? WHERE call_id=? AND attempt_no=? AND run_id=? AND state IN ('sent','unknown')",
            params![u.generated,u.reasoning,u.prompt,u.cached,receipt,now_ms(),call,a.attempt_no,run])?;
        ensure!(n==1 || tx.prepare("SELECT 1 FROM collab_model_attempts WHERE call_id=? AND attempt_no=? AND run_id=? AND state='settled'
            AND receipt_digest=?")?.exists(params![call,a.attempt_no,run,receipt])?,"conflicting_usage");
        if u.generated > a.limit {
            tracing::error!(%call,"Provider exceeded the reserved output limit");
        }
    } else {
        tx.execute("UPDATE collab_model_attempts SET state=CASE state WHEN 'reserved' THEN 'released' ELSE 'unknown' END,
            updated_at_ms=? WHERE call_id=? AND attempt_no=? AND run_id=? AND state IN ('reserved','sent')",
            params![now_ms(),call,a.attempt_no,run])?;
    }
    Ok(())
}

impl HostGuard {
    fn check(&self, r: Result<()>) -> Result<(), LlmError> {
        if let Err(error) = r {
            tracing::warn!(%error,run=%self.run,"Root metering unavailable or exhausted");
            if self.mode == BudgetMode::Enforce {
                return Err(LlmError::Budget("collaboration"));
            }
        }
        Ok(())
    }
}
impl CollabMeter for HostGuard {
    fn reserve(&self, a: ModelAttempt) -> Result<(), LlmError> {
        self.check(self.write(|tx, owner| reserve_tx(tx, &self.run, owner, a, self.mode)))
    }
    fn send(&self, a: ModelAttempt) -> Result<(), LlmError> {
        self.check(self.write(|tx, owner| send_tx(tx, &self.run, owner, a, self.mode)))
    }
    fn finish(&self, a: ModelAttempt, usage: Option<MeterUsage>) {
        if let Err(error) = self.write(|tx, _| finish_tx(tx, &self.run, a, usage)) {
            tracing::error!(%error,call=%a.call_id,"Meter settlement deferred to reconciliation");
        }
    }
}
