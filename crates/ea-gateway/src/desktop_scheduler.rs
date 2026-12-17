//! No transaction spans a driver call. Timeouts fence the host until cleanup is proven.
use anyhow::{ensure, Result};
use ea_computer::Grant;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use uuid::Uuid;
fn id() -> String {
    Uuid::new_v4().to_string()
}
pub fn enqueue(
    db: &Connection,
    run: &str,
    owner: &str,
    host: &str,
    priority: i64,
    digest: &str,
    now: i64,
) -> Result<String> {
    ensure!(!digest.is_empty() && !owner.is_empty());
    let request = id();
    ensure!(db.execute("INSERT INTO desktop_requests SELECT ?1,r.run_id,q.lease_epoch,?1,r.agent_id,r.requester_id,h.host_id,?2,?3,min(?3+120000,r.deadline,q.lease_until),'queued',NULL,?4,
 (SELECT coalesce(max(server_seq),0) FROM session_inputs WHERE session_id=r.session_id)
 FROM task_runs r JOIN queue_entries q USING(run_id) JOIN desktop_hosts h ON h.host_id=?5 AND h.trust_domain=r.department_id
 WHERE r.run_id=?6 AND r.state='running' AND q.lease_owner=?7 AND q.lease_until>?3 AND r.deadline>?3 AND h.state IN ('ready','busy','reserving','cleaning') AND ?2 BETWEEN 0 AND 2
 AND NOT EXISTS(SELECT 1 FROM unresolved_computer_runs WHERE run_id=?6) AND NOT EXISTS(SELECT 1 FROM desktop_actions WHERE run_id=?6 AND state='reviewed') AND NOT EXISTS(SELECT 1 FROM browser_steps WHERE run_id=?6 AND state='reviewed')",params![request,priority,now,digest,host,run,owner])?==1,"not_eligible");
    Ok(request)
}
pub fn sweep(db: &Connection, now: i64) -> Result<()> {
    db.execute("UPDATE desktop_requests SET state='cancelled' WHERE state IN ('queued','active','reserving','releasing') AND
 (deadline_ms<=?1 OR queued_ms>?1 OR request_id IN (SELECT request_id FROM desktop_leases WHERE expires_ms<=?1 OR started_ms>?1)
 OR NOT EXISTS(SELECT 1 FROM task_runs r JOIN queue_entries q USING(run_id) WHERE r.run_id=desktop_requests.run_id AND r.state='running' AND q.lease_owner IS NOT NULL AND q.lease_epoch=business_epoch AND q.lease_until>?1 AND r.deadline>?1))",[now])?;
    Ok(())
}
pub fn reserve(db: &mut Connection, host: &str, now: i64) -> Result<Option<Grant>> {
    reserve_for(db, host, now, None)
}
/// A per-run waiter can claim only its own turn at the head of the fair queue.
pub fn reserve_for(
    db: &mut Connection,
    host: &str,
    now: i64,
    expected: Option<&str>,
) -> Result<Option<Grant>> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    sweep(&tx, now)?;
    let row=tx.query_row("SELECT epoch+1,bridge_instance,console_generation FROM desktop_hosts WHERE host_id=? AND state='ready' AND last_seen_ms BETWEEN ?-8000 AND ?",params![host,now,now],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?))).optional()?;
    let Some((epoch, instance, generation)) = row else {
        tx.commit()?;
        return Ok(None);
    };
    let class = [0, 1, 0, 2, 0, 1, 0][((epoch - 1) % 7) as usize];
    let next=tx.query_row("SELECT request_id,input_revision,min(deadline_ms,?2+8000),policy_digest FROM desktop_requests d WHERE host_pool=?1 AND state='queued'
 ORDER BY CASE WHEN ?2-queued_ms>=60000 THEN -1 WHEN max(0,priority-(?2-queued_ms)/30000)=?3 THEN 0 ELSE 1 END,
 CASE WHEN ?2-queued_ms>=60000 THEN queued_ms ELSE 0 END,
 (SELECT count(*) FROM desktop_requests p WHERE p.host_pool=?1 AND p.state='completed' AND p.principal_id=d.principal_id AND p.queued_ms>=?2-120000),
 (SELECT count(*) FROM desktop_requests p WHERE p.host_pool=?1 AND p.state='completed' AND p.agent_id=d.agent_id AND p.queued_ms>=?2-120000),queued_ms,d.rowid LIMIT 1",params![host,now,class],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,i64>(2)?,r.get::<_,String>(3)?))).optional()?;
    let Some((request, input, expires, digest)) = next else {
        tx.commit()?;
        return Ok(None);
    };
    if expected.is_some_and(|wanted| wanted != request) {
        tx.commit()?;
        return Ok(None);
    }
    let nonce = id();
    tx.execute(
        "UPDATE desktop_hosts SET epoch=?,state='reserving' WHERE host_id=?",
        params![epoch, host],
    )?;
    tx.execute(
        "UPDATE desktop_requests SET state='reserving' WHERE request_id=?",
        [&request],
    )?;
    tx.execute(
        "INSERT INTO desktop_leases VALUES(?,?,?,?,?,?,?,?,?,'reserving',?)",
        params![host, epoch, request, instance, generation, nonce, input, digest, expires, now],
    )?;
    tx.commit()?;
    Ok(Some(Grant {
        host: host.into(),
        epoch,
        instance,
        generation,
        nonce,
        input,
        request,
        expires,
    }))
}
fn check(db: &Connection, g: &Grant, now: i64) -> Result<String> {
    Ok(db.query_row("SELECT phase FROM desktop_leases l JOIN desktop_hosts h USING(host_id,epoch,bridge_instance,console_generation) JOIN desktop_requests d USING(request_id)
 JOIN task_runs r USING(run_id) JOIN queue_entries q USING(run_id)
 WHERE host_id=?1 AND epoch=?2 AND grant_nonce=?3 AND request_id=?4 AND bridge_instance=?5 AND console_generation=?6 AND l.input_revision=?7 AND d.input_revision=?7 AND d.policy_digest=l.policy_digest AND d.state=phase AND expires_ms=?9 AND expires_ms>?8 AND started_ms<=?8 AND d.deadline_ms>?8 AND r.state='running' AND q.lease_epoch=d.business_epoch AND q.lease_owner IS NOT NULL AND q.lease_until>?8 AND h.state IN ('reserving','busy','cleaning') AND h.last_seen_ms BETWEEN ?8-8000 AND ?8 AND ?9>?8",
 params![g.host,g.epoch,g.nonce,g.request,g.instance,g.generation,g.input,now,g.expires],|r|r.get(0))?)
}
pub fn ack(db: &mut Connection, g: &Grant, now: i64) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match check(&tx, g, now)?.as_str() {
        "active" => return Ok(()),
        "reserving" => (),
        _ => anyhow::bail!("stale"),
    };
    tx.execute(
        "UPDATE desktop_hosts SET state='busy' WHERE host_id=?",
        [&g.host],
    )?;
    tx.execute(
        "UPDATE desktop_leases SET phase='active' WHERE host_id=?",
        [&g.host],
    )?;
    tx.execute(
        "UPDATE desktop_requests SET state='active' WHERE request_id=?",
        [&g.request],
    )?;
    tx.commit()?;
    Ok(())
}
pub fn heartbeat(db: &mut Connection, g: &mut Grant, now: i64) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(check(&tx, g, now)? == "active");
    let until=tx.query_row("UPDATE desktop_leases SET expires_ms=min(started_ms+20000,?+8000,(SELECT deadline_ms FROM desktop_requests WHERE request_id=?)) WHERE host_id=? RETURNING expires_ms",params![now,g.request,g.host],|r|r.get(0))?;
    tx.execute(
        "UPDATE desktop_hosts SET last_seen_ms=? WHERE host_id=?",
        params![now, g.host],
    )?;
    tx.commit()?;
    g.expires = until;
    Ok(())
}
pub fn dispatch(
    db: &mut Connection,
    g: &Grant,
    seq: i64,
    digest: &str,
    policy: &str,
    now: i64,
) -> Result<String> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(check(&tx, g, now)? == "active" && (1..=6).contains(&seq));
    let action = id();
    ensure!(tx.execute("INSERT INTO desktop_actions SELECT ?1,run_id||':'||?2,run_id,request_id,host_id,epoch,?3,?2,l.policy_digest,'dispatching',NULL,?4,NULL
 FROM desktop_leases l JOIN desktop_requests d USING(request_id) WHERE request_id=?5 AND l.policy_digest=?6 AND ?3=1+(SELECT count(*) FROM desktop_actions WHERE request_id=?5)
 AND NOT EXISTS(SELECT 1 FROM desktop_actions WHERE request_id=?5 AND state!='verified')",params![action,digest,seq,now,g.request,policy])?==1);
    tx.commit()?;
    Ok(action)
}
pub fn release(
    db: &mut Connection,
    g: &Grant,
    receipt: Option<(&str, &str)>,
    clean: bool,
    now: i64,
) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(check(&tx, g, now)? == "active");
    if let Some((a, proof)) = receipt {
        ensure!(proof.len() == 64 && proof.bytes().all(|b| b.is_ascii_hexdigit()));
        ensure!(tx.execute("UPDATE desktop_actions SET state='verified',receipt_ref=?,updated_ms=? WHERE action_id=? AND request_id=? AND state='dispatching'",params![proof,now,a,g.request])?==1);
    }
    let uncertain = tx.execute(
        "UPDATE desktop_actions SET state='unknown' WHERE request_id=? AND state='dispatching'",
        [&g.request],
    )? > 0;
    let safe = clean && !uncertain;
    tx.execute(
        "UPDATE desktop_requests SET state=? WHERE request_id=?",
        params![if safe { "completed" } else { "quarantined" }, g.request],
    )?;
    tx.execute(
        "UPDATE desktop_hosts SET state=? WHERE host_id=?",
        params![if safe { "ready" } else { "quarantined" }, g.host],
    )?;
    tx.execute(
        "DELETE FROM desktop_leases WHERE request_id=?",
        [&g.request],
    )?;
    tx.commit()?;
    Ok(())
}

/// Persist each readback before authorizing another action in the same grant.
/// An identical late ACK is informational and does not extend the lease.
pub fn record_receipt(
    db: &mut Connection,
    g: &Grant,
    action: &str,
    proof: &str,
    now: i64,
) -> Result<()> {
    ensure!(proof.len() == 64 && proof.bytes().all(|b| b.is_ascii_hexdigit()));
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let existing=tx.query_row("SELECT state,receipt_ref FROM desktop_actions WHERE action_id=? AND request_id=? AND host_id=? AND epoch=?",
        params![action,g.request,g.host,g.epoch],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?)))?;
    if existing.0 == "verified" {
        ensure!(existing.1.as_deref() == Some(proof), "receipt_conflict");
        return Ok(());
    }
    ensure!(check(&tx, g, now)? == "active" && existing.0 == "dispatching");
    ensure!(tx.execute("UPDATE desktop_actions SET state='verified',receipt_ref=?,updated_ms=? WHERE action_id=? AND state='dispatching'",params![proof,now,action])?==1);
    tx.commit()?;
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub operation: String,
    pub disposition: String,
    pub proof_digest: String,
}

/// A manual record is never an automatic proof of delivery. Keep the original
/// action and effect key forever and leave the run and machine stopped.
pub fn review(
    db: &mut Connection,
    actor: &str,
    action: &str,
    input: &Review,
    now: i64,
) -> Result<()> {
    ensure!(
        !actor.is_empty()
            && (1..=128).contains(&input.operation.len())
            && matches!(input.disposition.as_str(), "observed" | "not_observed")
            && input.proof_digest.len() == 64
            && input.proof_digest.bytes().all(|b| b.is_ascii_hexdigit())
    );
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if let Some(effect) = action.strip_prefix("browser-") {
        ensure!(effect.len() == 64 && effect.bytes().all(|b| b.is_ascii_hexdigit()));
        // Only stopped runs can be reconciled. The effect binds the original run.
        let mut stmt = tx.prepare("SELECT b.run_id,b.state,b.receipt FROM browser_steps b JOIN task_runs t USING(run_id)
            WHERE b.effect=? AND t.state IN ('needs_review','failed','interrupted','budget_exceeded','cancelled')")?;
        let rows = stmt
            .query_map([effect], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        ensure!(rows.len() == 1);
        let (run, state, receipt) = &rows[0];
        let proof = serde_json::json!({"actor":actor,"operation":input.operation,"disposition":input.disposition,"proof_digest":input.proof_digest}).to_string();
        if state == "reviewed" {
            ensure!(receipt.as_deref() == Some(proof.as_str()));
        } else {
            ensure!(tx.execute("UPDATE browser_steps SET state='reviewed',receipt=? WHERE run_id=? AND effect=? AND state IN ('started','unknown') AND receipt IS NULL",params![proof,run,effect])? == 1);
            tx.execute("INSERT INTO desktop_events SELECT ?1,?2,coalesce(max(event_seq),0)+1,?3,'reviewed',?4,'',?5 FROM desktop_events WHERE run_id=?2",params![id(),run,action,input.disposition,now])?;
        }
        tx.commit()?;
        return Ok(());
    }
    let inserted=tx.execute("INSERT OR IGNORE INTO desktop_reviews SELECT action_id,?1,?2,?3,?4,?5 FROM desktop_actions WHERE action_id=?6 AND state='unknown'",
        params![actor,input.operation,input.disposition,input.proof_digest,now,action])?;
    if inserted == 0 {
        ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM desktop_reviews WHERE action_id=? AND actor=? AND operation=? AND disposition=? AND proof_digest=?)",
           params![action,actor,input.operation,input.disposition,input.proof_digest],|r|r.get::<_,bool>(0))?,"review_conflict");
    } else {
        tx.execute(
            "UPDATE desktop_actions SET state='reviewed',updated_ms=? WHERE action_id=?",
            params![now, action],
        )?;
        tx.execute("INSERT INTO desktop_events SELECT ?1,a.run_id,(SELECT coalesce(max(event_seq),0)+1 FROM desktop_events WHERE run_id=a.run_id),a.action_id,'reviewed',?2,'',?3 FROM desktop_actions a WHERE a.action_id=?4",
            params![id(),input.disposition,now,action])?;
    }
    tx.commit()?;
    Ok(())
}

/// Only the authenticated local adapter can supply a new instance after a
/// clean-console attestation. This transition is never exposed as an HTTP command.
pub fn reconnect(
    db: &mut Connection,
    host: &str,
    registration: &str,
    instance: &str,
    generation: i64,
    clean: bool,
    now: i64,
) -> Result<()> {
    ensure!(clean && !instance.is_empty() && !registration.is_empty());
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM desktop_hosts WHERE host_id=?1 AND registration_id=?2
      AND bridge_instance!=?3 AND console_generation<?4 AND state IN ('offline','quarantined','ready')
      AND NOT EXISTS(SELECT 1 FROM desktop_requests WHERE host_pool=?1 AND state IN ('queued','reserving','active','releasing'))
      AND NOT EXISTS(SELECT 1 FROM desktop_actions WHERE host_id=?1 AND state IN ('dispatching','unknown'))
      AND NOT EXISTS(SELECT 1 FROM desktop_commands WHERE subject=?1 AND command IN ('isolate','disable','drain') AND rowid>(SELECT coalesce(max(rowid),0) FROM desktop_commands WHERE subject=?1 AND command='end_maintenance')))",
      params![host,registration,instance,generation],|r|r.get::<_,bool>(0))?);
    tx.execute(
        "DELETE FROM desktop_leases WHERE host_id=? AND phase='revoked'",
        [host],
    )?;
    ensure!(tx.execute("UPDATE desktop_hosts SET state='ready',epoch=epoch+1,revision=revision+1,bridge_instance=?1,console_generation=?2,last_seen_ms=?3 WHERE host_id=?4 AND NOT EXISTS(SELECT 1 FROM desktop_leases WHERE host_id=?4)",params![instance,generation,now,host])?==1);
    tx.commit()?;
    Ok(())
}

/// Registration permits revalidation during the handshake. Input still needs
/// the exact acknowledged lease, epoch and sequence in dispatch().
pub fn registered_host(db: &Connection, host: &str, department: Option<&str>) -> bool {
    db.query_row("SELECT EXISTS(SELECT 1 FROM desktop_hosts h WHERE h.host_id=?1 AND trust_domain=?2 AND state IN ('offline','ready','reserving','busy','cleaning') AND NOT EXISTS(SELECT 1 FROM desktop_commands WHERE subject=h.host_id AND command IN ('disable','isolate','drain') AND rowid>(SELECT coalesce(max(rowid),0) FROM desktop_commands WHERE subject=h.host_id AND command='end_maintenance')))",params![host,department],|r|r.get(0)).unwrap_or(false)
}
