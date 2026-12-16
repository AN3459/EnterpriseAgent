use crate::{GatewayState, desktop_policy, tool_profiles::ResolvedSessionTools};
use anyhow::{Result, ensure};
use ea_computer::Intent;
use ea_core::tools::{ApprovalWaiterFn, computer::ComputerFn};
use ea_policy::computer::{Rule, Verdict};
use ea_protocol::{ApprovalCategory, DecisionKind, SessionMeta, now_ms};
use rusqlite::params;
use serde_json::{Value, json};
use std::{process::Stdio, sync::Arc, time::Duration};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

// Registration is independent from GUI availability. A drained, isolated or disabled
// machine cannot start browser work either. Offline here means no signed GUI heartbeat.
pub(crate) fn registered(s: &GatewayState, m: &SessionMeta, host: &str) -> bool {
    s.executions.db.lock().query_row("SELECT EXISTS(SELECT 1 FROM desktop_hosts h WHERE h.host_id=?1 AND trust_domain=?2 AND state IN ('offline','ready','busy') AND NOT EXISTS(SELECT 1 FROM desktop_commands WHERE subject=h.host_id AND command IN ('disable','isolate','drain')))",params![host,m.department_id],|r|r.get(0)).unwrap_or(false)
}

fn eligible(s: &GatewayState, m: &SessionMeta, host: &str, rev: i64, require_pin: bool) -> bool {
    let aliases = (|| -> rusqlite::Result<Vec<String>> {
        let db=s.executions.db.lock();
        if require_pin && !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM desktop_pins WHERE session_id=? AND revision=? AND tools='browser_task')",
            params![m.session_id,rev],|r|r.get::<_,bool>(0),
        )? {return Ok(vec![])}
        let mut stmt=db.prepare("SELECT target FROM computer_policy_bindings WHERE scope='enterprise' ORDER BY target LIMIT 128")?;
        stmt.query_map([],|r|r.get(0))?.collect()
    })().unwrap_or_default();
    aliases.iter().any(|alias| {
        ["read", "download"].iter().any(|op| {
            desktop_policy::decide(s, m, host, alias, op, "", 0, require_pin)
                .is_ok_and(|d| matches!(d.verdict, Verdict::Allow | Verdict::Ask))
        })
    })
}

pub(crate) fn pinned_browser_live(s: &GatewayState, m: &SessionMeta) -> bool {
    let cfg = s.config.read().clone();
    if !cfg.browser.enabled || !registered(s, m, &cfg.desktop.host_pool) {
        return false;
    }
    let rev = desktop_policy::revision(&s.executions.db.lock());
    rev.is_ok_and(|r| eligible(s, m, &cfg.desktop.host_pool, r, true))
}

pub fn bind(
    s: &GatewayState,
    m: &SessionMeta,
    tools: &mut ResolvedSessionTools,
    new: bool,
) -> Option<ComputerFn> {
    let cfg = s.config.read().clone();
    if !cfg.browser.enabled
        || cfg.desktop.host_pool.is_empty()
        || m.mode != ea_protocol::AgentMode::Execute
        || m.project_id.is_none()
        || !registered(s, m, &cfg.desktop.host_pool)
    {
        return None;
    }
    let mut ids = tools.pinned_tool_ids.clone()?;
    if !ids.iter().any(|id| id == "web_fetch") {
        return None;
    }
    let sid = m.session_id.clone();
    let rev = desktop_policy::revision(&s.executions.db.lock()).ok()?;
    if !eligible(s, m, &cfg.desktop.host_pool, rev, !new) {
        return None;
    }
    if new {
        s.executions
            .db
            .lock()
            .execute(
                "INSERT INTO desktop_pins VALUES(?,?,?)",
                params![sid, rev, "browser_task"],
            )
            .ok()?;
    }
    if !ids.iter().any(|i| i == "browser_task") {
        ids.push("browser_task".into())
    }
    tools.pinned_tool_ids = Some(ids);
    let weak = s.self_weak.clone();
    Some(Arc::new(move |run, intent, apr| {
        let state = weak.upgrade();
        let sid = sid.clone();
        Box::pin(async move {
            let Some(state) = state else {
                return json!({"status":"unavailable"});
            };
            let result = execute(&state, &sid, &run, &intent, apr, rev)
                .await
                .unwrap_or_else(|_| json!({"status":"denied"}));
            let _ = event(&state, &run, result["status"].as_str().unwrap_or("failed"));
            result
        })
    }))
}
fn event(s: &GatewayState, run: &str, status: &str) -> Result<()> {
    s.executions.db.lock().execute("INSERT INTO desktop_events SELECT ?1,?2,coalesce(max(event_seq),0)+1,NULL,?3,'','browser_task',?4 FROM desktop_events WHERE run_id=?2",params![Uuid::new_v4().to_string(),run,status,now_ms()])?;
    Ok(())
}
fn live(s: &GatewayState, m: &SessionMeta, run: &str, rev: i64) -> Result<(i64, i64)> {
    let db = s.executions.db.lock();
    ensure!(desktop_policy::revision(&db)? == rev && !s.is_draining());
    Ok(db.query_row("SELECT lease_epoch,(SELECT coalesce(max(server_seq),0) FROM session_inputs WHERE session_id=r.session_id) FROM task_runs r JOIN queue_entries q USING(run_id) WHERE r.run_id=?1 AND r.session_id=?2 AND r.agent_id=?3 AND r.requester_id=?4 AND r.department_id=?5 AND r.project_id=?6 AND NOT EXISTS(SELECT 1 FROM desktop_commands WHERE subject=r.run_id AND command IN ('stop','handoff')) AND r.source='human' AND r.state='running' AND q.lease_owner=?7 AND q.lease_until>?8 AND r.deadline>?8",params![run,m.session_id,m.agent_id,m.caller_id,m.department_id,m.project_id,s.executions.owner,now_ms()],|r|Ok((r.get(0)?,r.get(1)?)))?)
}
async fn execute(
    s: &Arc<GatewayState>,
    sid: &str,
    run: &str,
    i: &Intent,
    apr: ApprovalWaiterFn,
    rev: i64,
) -> Result<Value> {
    i.validate("browser_task")?;
    let m = s
        .session_store
        .get(sid)?
        .ok_or_else(|| anyhow::anyhow!("session"))?;
    let lease = live(s, &m, run, rev)?;
    let cfg = s.config.read().clone();
    ensure!(cfg.browser.enabled && cfg.browser.slots > 0);
    let (rule, steps) = {
        let db = s.executions.db.lock();
        let raw: String = db.query_row(
            "SELECT rule FROM computer_policy_bindings WHERE scope='enterprise' AND target=?",
            [&i.target],
            |r| r.get(0),
        )?;
        let count = db.query_row(
            "SELECT count(*) FROM browser_steps WHERE run_id=?",
            [run],
            |r| r.get::<_, u32>(0),
        )?;
        (serde_json::from_str::<Rule>(&raw)?, count)
    };
    ensure!(
        rule.identity == "anonymous"
            && cfg
                .allowed_egress_hosts
                .iter()
                .any(|h| rule.resource == format!("https://{h}"))
    );
    let check = || -> Result<Verdict> {
        ensure!(registered(s, &m, &cfg.desktop.host_pool));
        let (live_ids, _, _) = crate::tool_profiles::resolve_live_allowed_tools(
            s,
            m.agent_id.as_deref(),
            m.department_id.as_deref(),
            None,
        );
        ensure!(live_ids.is_some_and(|ids| ids.iter().any(|id| id == "web_fetch")));
        let current = s.config.read().clone();
        ensure!(
            current.browser == cfg.browser
                && current.desktop == cfg.desktop
                && current.allowed_egress_hosts == cfg.allowed_egress_hosts
        );
        let d = desktop_policy::decide(
            s,
            &m,
            &cfg.desktop.host_pool,
            &i.target,
            &i.op,
            run,
            steps,
            true,
        )?;
        ensure!(
            matches!(d.verdict, Verdict::Allow | Verdict::Ask) && lease == live(s, &m, run, rev)?
        );
        Ok(d.verdict)
    };
    let effect = blake3::hash(&serde_json::to_vec(&(run, i, &rule, lease, rev))?)
        .to_hex()
        .to_string();
    if check()? == Verdict::Ask {
        event(s, run, "approval_required")?;
        let decision = apr(
            format!("apr_{}", Uuid::new_v4()),
            ApprovalCategory::ComputerAction,
            format!("browser_task / {} / {}", i.op, i.target),
            effect.clone(),
            rule.resource.clone(),
        );
        ensure!(matches!(
            tokio::time::timeout(Duration::from_secs(120), decision).await,
            Ok(Ok(DecisionKind::ApproveOnce))
        ));
    }
    static SLOTS: std::sync::LazyLock<tokio::sync::Semaphore> =
        std::sync::LazyLock::new(|| tokio::sync::Semaphore::new(2));
    let _slot = tokio::time::timeout(
        Duration::from_secs(120),
        SLOTS.acquire_many(if cfg.browser.slots == 1 { 2 } else { 1 }),
    )
    .await??;
    check()?;
    let path = std::env::current_exe()?
        .parent()
        .unwrap()
        .join("browser/worker.mjs");
    ensure!(path.is_file() && !path.is_symlink());
    // Reject a stale worker after a partial upgrade. Dependencies are staged from the locked manifest.
    ensure!(std::fs::read(&path)? == include_bytes!("../../../workers/browser/worker.mjs"));
    let private = tempfile::Builder::new().prefix("ea-report-").tempdir()?;
    s.executions.db.lock().execute(
        "INSERT INTO browser_steps VALUES(?,?,'started',NULL)",
        params![run, effect],
    )?;
    event(s, run, "active")?;
    let mut child = tokio::process::Command::new("node")
        .arg(path)
        .env_clear()
        .env("TMPDIR", private.path())
        .env("HOME", private.path())
        .current_dir(private.path())
        .env("PATH", "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin")
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(
            &json!({"origin":rule.resource,"op":i.op}),
        )?)
        .await?;
    let out = tokio::time::timeout(Duration::from_secs(24), async {
        let result = child.wait_with_output();
        tokio::pin!(result);
        loop {
            tokio::select! {
                res=&mut result=>return Ok::<_,anyhow::Error>(res?),
                _=tokio::time::sleep(Duration::from_millis(250))=>{check()?;}
            }
        }
    })
    .await??;
    ensure!(out.status.success() && out.stdout.len() < 2200000);
    let result: Value = serde_json::from_slice(&out.stdout)?;
    ensure!(result["status"] == "verified");
    let digest = result["digest"]
        .as_str()
        .filter(|x| x.len() == 64 && x.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| anyhow::anyhow!("digest"))?;
    check()?;
    let mut proof = json!({"status":"verified","digest":digest});
    if i.op == "download" {
        let bytes = result["csv"].as_str().unwrap_or("").as_bytes();
        use sha2::Digest;
        ensure!(format!("{:x}", sha2::Sha256::digest(bytes)) == digest);
        let key = crate::desktop_artifacts::report(bytes)?;
        let (allowed, _, _) = crate::tool_profiles::resolve_live_allowed_tools(
            s,
            m.agent_id.as_deref(),
            m.department_id.as_deref(),
            None,
        );
        ensure!(
            allowed.is_some_and(|a| a.iter().any(|t| t == "shared_publish"))
                && m.pinned_tool_ids
                    .as_ref()
                    .is_some_and(|a| a.iter().any(|t| t == "shared_publish"))
        );
        let artifact = crate::bot_conversations::publish_shared_artifact(
            s,
            ea_core::bot_router::SharedPublishRequest {
                session_id: sid.into(),
                agent_id: m.agent_id.clone(),
                caller_principal_id: m.caller_id.clone().unwrap_or_default(),
                root_run_id: Some(run.into()),
                logical_path: format!("shared/reports/{key}.csv"),
                content: bytes.to_vec(),
                expected_version: Some(0),
                conversation_id: None,
                task_id: m.task_id.clone(),
                recipient_agent_ids: vec![],
                commit_sha: None,
            },
        )
        .await
        .map_err(|_| anyhow::anyhow!("publish"))?;
        proof["artifact"] = json!(artifact);
    }
    s.executions.db.lock().execute(
        "UPDATE browser_steps SET state='verified',receipt=? WHERE run_id=? AND effect=?",
        params![proof.to_string(), run, effect],
    )?;
    Ok(proof)
}
