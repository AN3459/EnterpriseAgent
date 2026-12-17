//! A single bounded segment per model call. No foreground lease spans a
//! confirmation, model request, artifact publication or another bot's work.
use crate::{
    desktop_policy, desktop_scheduler as queue,
    desktop_tools::{event, live},
    GatewayState,
};
use anyhow::{ensure, Result};
use ea_computer::{pilot::Request, Intent};
use ea_core::tools::ApprovalWaiterFn;
use ea_policy::computer::Verdict;
use ea_protocol::{now_ms, ApprovalCategory, DecisionKind};
use rusqlite::params;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use uuid::Uuid;

struct Pending<'a>(&'a GatewayState, String);
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        let _=self.0.executions.db.lock().execute(
          "UPDATE desktop_requests SET state='cancelled' WHERE request_id=? AND state IN ('queued','reserving','active','releasing')",[&self.1]);
    }
}
async fn probe(s: &GatewayState, host: &str, department: &str) -> Result<()> {
    let response = Request {
        kind: "probe",
        host,
        department,
        grant: None,
        run: None,
        operation: None,
        effect: None,
    }
    .send()
    .await?;
    let mut db = s.executions.db.lock();
    let (state, registration): (String, String) = db.query_row(
        "SELECT state,registration_id FROM desktop_hosts WHERE host_id=? AND trust_domain=?",
        params![host, department],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if state == "ready" && db.execute("UPDATE desktop_hosts SET last_seen_ms=? WHERE host_id=? AND bridge_instance=? AND console_generation=? AND state='ready'",
            params![now_ms(),host,response.instance,response.generation])?==1 {
        return Ok(());
    }
    if matches!(state.as_str(), "offline" | "ready" | "quarantined") {
        queue::reconnect(
            &mut db,
            host,
            &registration,
            &response.instance,
            response.generation,
            true,
            now_ms(),
        )?;
    } else {
        anyhow::bail!("host_not_ready");
    }
    Ok(())
}

pub(super) async fn execute(
    s: &Arc<GatewayState>,
    sid: &str,
    run: &str,
    i: &Intent,
    apr: ApprovalWaiterFn,
    rev: i64,
) -> Result<Value> {
    let tool = if i.op == "inspect" {
        "computer_observe"
    } else {
        "computer_act"
    };
    i.validate(tool)?;
    let m = s
        .session_store
        .get(sid)?
        .ok_or_else(|| anyhow::anyhow!("session"))?;
    let department = m
        .department_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("department"))?;
    let lease = live(s, &m, run, rev)?;
    let host = s.config.read().desktop.host_pool.clone();
    let steps:u32=s.executions.db.lock().query_row("SELECT (SELECT count(*) FROM desktop_actions WHERE run_id=?1)+(SELECT count(*) FROM browser_steps WHERE run_id=?1)",[run],|r|r.get(0))?;
    let decide = || {
        ensure!(live(s, &m, run, rev)? == lease);
        let d = desktop_policy::decide(s, &m, &host, &i.target, &i.op, run, steps, true)?;
        ensure!(matches!(d.verdict, Verdict::Allow | Verdict::Ask));
        Ok::<_, anyhow::Error>(d)
    };
    let initial = decide()?;
    let policy = &initial.effective_revision;
    let validate = || -> Result<()> {
        let next = decide()?;
        ensure!(next.effective_revision == *policy && next.verdict == initial.verdict);
        Ok(())
    };
    let hash = blake3::hash(&serde_json::to_vec(&(run, i, policy, lease.1))?);
    let effect = Uuid::from_slice(&hash.as_bytes()[..16])?.to_string();
    if initial.verdict == Verdict::Ask {
        event(s, run, "approval_required", &i.op)?;
        let decision = apr(
            format!("apr_{}", Uuid::new_v4()),
            ApprovalCategory::ComputerAction,
            format!("{tool} / {} / {}", i.op, i.target),
            hash.to_hex().to_string(),
            policy.clone(),
        );
        ensure!(matches!(
            tokio::time::timeout(Duration::from_secs(120), decision).await,
            Ok(Ok(DecisionKind::ApproveOnce))
        ));
    }
    validate()?;
    let busy: bool = s.executions.db.lock().query_row(
        "SELECT state IN ('busy','reserving','cleaning') FROM desktop_hosts WHERE host_id=?",
        [&host],
        |r| r.get(0),
    )?;
    if !busy && probe(s, &host, department).await.is_err() {
        return Ok(json!({"status":"handoff_required"}));
    }
    validate()?;
    let request = queue::enqueue(
        &s.executions.db.lock(),
        run,
        &s.executions.owner,
        &host,
        0,
        policy,
        now_ms(),
    )?;
    let pending = Pending(s, request);
    s.executions.db.lock().execute(
        "INSERT INTO desktop_operation_metrics(request_id,operation) VALUES(?,?)",
        params![pending.1, i.op],
    )?;
    event(s, run, "queued", &i.op)?;
    let grant = tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            ensure!(live(s, &m, run, rev)? == lease);
            {
                let mut db = s.executions.db.lock();
                if let Some(g) = queue::reserve_for(&mut db, &host, now_ms(), Some(&pending.1))? {
                    return Ok::<_, anyhow::Error>(g);
                }
                ensure!(db.query_row(
                    "SELECT state='queued' FROM desktop_requests WHERE request_id=?",
                    [&pending.1],
                    |r| r.get::<_, bool>(0)
                )?);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await??;
    let command = |kind| Request {
        kind,
        host: &host,
        department,
        grant: Some(&grant),
        run: Some(run),
        operation: Some(&i.op),
        effect: Some(&effect),
    };
    validate()?;
    command("reserve").send().await?;
    validate()?;
    queue::ack(&mut s.executions.db.lock(), &grant, now_ms())?;
    let action = queue::dispatch(
        &mut s.executions.db.lock(),
        &grant,
        1,
        &effect,
        policy,
        now_ms(),
    )?;
    let request = command("execute");
    let exchange = request.send();
    tokio::pin!(exchange);
    let result = loop {
        tokio::select! {
            biased;
            response=&mut exchange =>break response,
            _=tokio::time::sleep(Duration::from_millis(100))=>{
                if validate().is_err(){return Ok(json!({"status":"unknown_effect"}))}
            }
        }
    };
    let Ok(response) = result else {
        return Ok(json!({"status":"unknown_effect"}));
    };
    let digest = response
        .digest
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("receipt"))?;
    if queue::release(
        &mut s.executions.db.lock(),
        &grant,
        Some((&action, digest)),
        true,
        now_ms(),
    )
    .is_err()
    {
        return Ok(json!({"status":"unknown_effect"}));
    }
    drop(pending);
    validate()?;
    let mut output = json!({"status":"verified","action_id":action,"digest":digest});
    if let Some(bytes) = response.artifact()? {
        let reference = crate::bot_conversations::publish_shared_artifact(
            s,
            ea_core::bot_router::SharedPublishRequest {
                session_id: sid.into(),
                agent_id: m.agent_id.clone(),
                caller_principal_id: m.caller_id.clone().unwrap_or_default(),
                root_run_id: Some(run.into()),
                logical_path: format!("shared/fixture/{digest}.pdf"),
                content: bytes,
                expected_version: Some(0),
                conversation_id: None,
                task_id: m.task_id.clone(),
                recipient_agent_ids: vec![],
                commit_sha: None,
            },
        )
        .await
        .map_err(|_| anyhow::anyhow!("publish"))?;
        output["artifact"] = json!(reference);
    }
    Ok(output)
}

/// Keep a separate timer so slow diagnostics never delay sweeping or message delivery.
/// Only a signed probe can attest a fresh console. An administrative isolation
/// or an unreviewed action cannot be cleared by this loop.
pub(super) fn start_health_loop(state: &Arc<GatewayState>) {
    if !ea_computer::pilot::compiled() {
        return;
    }
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(4));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            let Some(s) = weak.upgrade() else { break };
            let desktop = s.config.read().desktop.clone();
            if !desktop.enabled || s.is_draining() {
                continue;
            }
            let host = desktop.host_pool;
            let department = s.executions.db.lock().query_row(
                "SELECT trust_domain FROM desktop_hosts WHERE host_id=?1 AND state IN ('offline','ready','quarantined')
                 AND NOT EXISTS(SELECT 1 FROM desktop_commands WHERE subject=?1 AND command IN ('disable','drain','isolate')
                 AND rowid>(SELECT coalesce(max(rowid),0) FROM desktop_commands WHERE subject=?1 AND command='end_maintenance'))",
                [&host],|r| r.get::<_,String>(0));
            if let Ok(dept) = department {
                let _ = tokio::time::timeout(Duration::from_secs(3), probe(&s, &host, &dept)).await;
            }
        }
    });
}
