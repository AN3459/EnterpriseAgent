use super::*;

fn event(
    tx: &Connection,
    b: &CollabBinding,
    parent: &str,
    metric: &str,
    key: &str,
    revision: i64,
) -> Result<()> {
    tx.execute("INSERT INTO collab_budget_events(root_id,metric,event_key,parent_id,work_id,delta,policy_revision,recorded_at_ms)
        VALUES(?,?,?,?,?,1,?,?)",params![b.root,metric,key,parent,b.work,revision,now_ms()])?;
    Ok(())
}

pub(super) fn admit_child(
    tx: &Transaction<'_>,
    parent: &CollabBinding,
    key: &str,
    input: &str,
    candidates: &[&str],
    jobs: (&str, &str),
    limits: &Limits,
    branch: bool,
) -> Result<CollabBinding> {
    admit_child_inner(
        tx, parent, key, input, candidates, jobs, limits, branch, false,
    )
}

pub(super) fn admit_child_inner(
    tx: &Transaction<'_>,
    parent: &CollabBinding,
    key: &str,
    input: &str,
    candidates: &[&str],
    jobs: (&str, &str),
    limits: &Limits,
    branch: bool,
    mixed: bool,
) -> Result<CollabBinding> {
    let mut policy = refresh(tx, &parent.root)?;
    let (dept,actor):(String,String)=tx.query_row("SELECT department_id,requester_id FROM collab_roots WHERE root_id=? AND state='active' AND revision=? AND deadline_ms>?",
        params![parent.root,parent.revision,now_ms()],|r|Ok((r.get(0)?,r.get(1)?)))?;
    policy.tighten(tx, &dept, jobs.0, jobs.1, actor.starts_with("service:"))?;
    policy.active = policy.active.min(limits.active);
    let turns: i64 = tx.query_row(
        "SELECT count(*) FROM collab_budget_events WHERE root_id=? AND metric='turn'",
        [&parent.root],
        |r| r.get(0),
    )?;
    // The two trusted, detached verification jobs share one inference slot.
    // The scheduler still limits model requests, and the configured fanout still applies.
    let capacity = if mixed {
        policy.active.max(2)
    } else {
        policy.active
    };
    if policy.enabled {
        ensure!(turns < policy.turns, "collab_turn_limit");
        if branch {
            let depth:i64=tx.query_row("WITH RECURSIVE path(id,depth) AS (VALUES(?,1)
                UNION ALL SELECT w.parent_id,depth+1 FROM path JOIN collab_work_items w ON w.work_id=path.id WHERE w.parent_id IS NOT NULL)
                SELECT max(depth) FROM path",[&parent.work],|r|r.get(0))?;
            ensure!(depth <= policy.depth, "collab_depth_limit");
            let (all, children): (i64, i64) = tx.query_row(
                "SELECT COALESCE(sum(delta),0),COALESCE(sum(delta) FILTER (WHERE parent_id=?),0)
                FROM collab_budget_events WHERE root_id=? AND metric IN ('branch','release')",
                params![parent.work, parent.root],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            ensure!(
                children < policy.fanout && all < i64::from(capacity),
                "collab_fanout_limit"
            );
        }
    }
    let mut b = parent.clone();
    if branch {
        ensure!(!candidates.is_empty(), "no_eligible_candidate");
        b.work = format!("work_{}", Uuid::new_v4().simple());
        tx.execute("INSERT INTO collab_work_items(work_id,root_id,parent_id,intent_key,input_digest,acceptance_json,eligibility_json,root_revision,state)
            VALUES(?,?,?,?,?,?,?,?, 'ready')",params![b.work,b.root,parent.work,key,input,json!({"input_digest":input,"verification":"independent"}).to_string(),
            json!(candidates).to_string(),b.revision])?;
        event(tx, &b, &parent.work, "branch", &b.work, policy.revision)?;
    }
    event(tx, &b, &parent.work, "turn", key, policy.revision)?;
    tx.execute(
        "UPDATE collab_roots SET policy_json=? WHERE root_id=?",
        params![serde_json::to_string(&policy)?, b.root],
    )?;
    Ok(b)
}

pub(super) fn reopen(
    tx: &Transaction<'_>,
    parent: &CollabBinding,
    work: &str,
    input: &str,
    agent: &str,
    mixed: bool,
) -> Result<CollabBinding> {
    let mut limits = refresh(tx, &parent.root)?;
    if mixed {
        limits.active = limits.active.max(2);
    }
    let (all, children): (i64, i64) = tx.query_row(
        "SELECT COALESCE(sum(delta),0),COALESCE(sum(delta) FILTER (WHERE parent_id=?),0)
        FROM collab_budget_events WHERE root_id=? AND metric IN ('branch','release')",
        params![parent.work, parent.root],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        !limits.enabled || (children < limits.fanout && all < i64::from(limits.active)),
        "collab_fanout_limit"
    );
    let version:i64=tx.query_row("UPDATE collab_work_items SET state='ready',version=version+1 WHERE work_id=? AND root_revision=?
        AND parent_id=? AND input_digest=? AND eligibility_json=? AND state IN ('review','cancelled') RETURNING version",
        params![work,parent.revision,parent.work,input,json!([agent]).to_string()],|r|r.get(0))?;
    let mut b = parent.clone();
    b.work = work.to_string();
    event(
        tx,
        &b,
        &parent.work,
        "branch",
        &format!("{work}:{version}"),
        limits.revision,
    )?;
    Ok(b)
}

/// Return one eligible candidate in the original, authenticated order.
fn candidate(tx: &Connection, b: &CollabBinding) -> Result<Option<String>> {
    let (dept,actor,project,eligible):(String,String,Option<String>,String)=tx.query_row(
        "SELECT department_id,requester_id,project_id,eligibility_json FROM collab_roots JOIN collab_work_items w USING(root_id)
         WHERE work_id=? AND w.root_revision=revision AND collab_roots.state='active' AND deadline_ms>?
         AND NOT EXISTS(SELECT 1 FROM collab_dependencies d JOIN collab_work_items p ON p.work_id=d.requires_id
            WHERE d.work_id=w.work_id AND (p.state<>'satisfied' OR p.root_revision<>w.root_revision))",
        params![b.work,now_ms()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
    for agent in serde_json::from_str::<Vec<String>>(&eligible)? {
        if crate::bot_conversations::authorize_bot_tx(
            tx,
            &dept,
            project.as_deref(),
            &agent,
            &actor,
            false,
        )
        .unwrap_or(false)
        {
            return Ok(Some(agent));
        }
    }
    Ok(None)
}

pub(super) fn try_assign_tx(
    tx: &Transaction<'_>,
    b: &CollabBinding,
    run: &str,
    agent: &str,
    role: &str,
) -> Result<()> {
    let mut epoch = 0;
    if role == "executor" {
        let version=tx.query_row("SELECT version FROM collab_work_items WHERE work_id=? AND root_id=? AND root_revision=? AND state='ready'",
            params![b.work,b.root,b.revision],|r|r.get::<_,i64>(0))?;
        ensure!(
            candidate(tx, b)?.as_deref() == Some(agent),
            "not_selected_executor"
        );
        ensure!(!effects::unresolved(tx, &b.work)?, "needs_human_review");
        epoch=tx.query_row("UPDATE collab_work_items SET state='assigned',active_run_id=?1,owner_agent_id=?2,
            owner_epoch=owner_epoch+1,version=version+1 WHERE work_id=?3 AND version=?4 AND state='ready' AND root_revision=?5
            AND EXISTS(SELECT 1 FROM task_runs t JOIN collab_roots r ON r.root_id=?6
            WHERE t.run_id=?1 AND t.agent_id=?2 AND t.department_id=r.department_id AND t.requester_id=r.requester_id
            AND t.project_id IS r.project_id AND r.revision=?5 AND r.state='active' AND r.deadline_ms>?7)
            RETURNING owner_epoch",params![run,agent,b.work,version,b.revision,b.root,now_ms()],|r|r.get::<_,i64>(0))?;
    }
    tx.execute(
        "INSERT INTO collab_work_runs VALUES(?,?,?,?,?,?)",
        params![run, b.work, b.revision, epoch, role, now_ms()],
    )?;
    Ok(())
}

pub(crate) fn check_claim(tx: &Transaction<'_>, queue: &str) -> Result<()> {
    let row=tx.query_row("SELECT w.root_id,w.work_id,c.root_revision,c.role,t.agent_id,
            (r.revision=c.root_revision AND r.state='active' AND r.deadline_ms>?2 AND
            (c.role<>'executor' OR (w.state='assigned' AND w.active_run_id=t.run_id AND c.owner_epoch=w.owner_epoch AND w.owner_agent_id=t.agent_id)))
        FROM queue_entries q JOIN task_runs t USING(run_id) JOIN collab_work_runs c USING(run_id)
        JOIN collab_work_items w USING(work_id) JOIN collab_roots r USING(root_id) WHERE q.queue_id=?1",
        params![queue,now_ms()],|r|Ok((CollabBinding{root:r.get(0)?,work:r.get(1)?,revision:r.get(2)?},r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,bool>(5)?))).optional()?;
    if let Some((binding, role, agent, current)) = row {
        let limits = refresh(tx, &binding.root)?;
        ensure!(
            !tx.prepare("SELECT 1 FROM collab_escalations WHERE root_id=?")?
                .exists([&binding.root])?,
            "needs_human_review"
        );
        if limits.enabled || limits.mode == BudgetMode::Enforce {
            ensure!(current, "stale_collaboration");
            if role == "executor" {
                ensure!(
                    candidate(tx, &binding)?.as_deref() == Some(&agent)
                        && !effects::unresolved(tx, &binding.work)?,
                    "needs_human_review"
                );
            }
        }
    }
    Ok(())
}

pub(crate) fn hold_input(
    tx: &Transaction<'_>,
    principal: &str,
    sid: &str,
    run: Option<&str>,
    message: &str,
) -> Result<()> {
    let roots=tx.prepare("SELECT DISTINCT w.root_id FROM task_runs t JOIN collab_work_runs c USING(run_id)
        JOIN collab_work_items w USING(work_id) JOIN collab_roots r USING(root_id)
        WHERE t.session_id=?1 AND t.requester_id=?2 AND t.source='human' AND t.request_key<>?3
        AND (?4 IS NULL OR t.run_id=?4) AND r.state='active' AND json_extract(r.policy_json,'$.enabled')
        AND (t.state IN ('running','waiting_child','waiting_input','waiting_approval','verifying') OR EXISTS(
            SELECT 1 FROM collab_work_items child WHERE child.root_id=r.root_id AND child.parent_id IS NOT NULL AND child.state IN ('ready','blocked','assigned')))")?
        .query_map(params![sid,principal,message,run],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for root in roots {
        hold_root_tx(tx, &root)?;
    }
    Ok(())
}

pub(super) fn hold_root_tx(tx: &Connection, root: &str) -> Result<()> {
    tx.execute("UPDATE collab_roots SET revision=revision+1,state='held' WHERE root_id=? AND state='active'",[root])?;
    tx.execute("UPDATE collab_operations SET state=CASE state WHEN 'reserved' THEN 'no_effect' ELSE 'unknown' END,updated_at_ms=?
        WHERE work_id IN (SELECT work_id FROM collab_work_items WHERE root_id=?) AND state IN ('reserved','in_flight')",params![now_ms(),root])?;
    tx.execute("UPDATE approval_requests SET status='invalidated' WHERE status='pending' AND run_id IN
        (SELECT run_id FROM collab_work_runs JOIN collab_work_items USING(work_id) WHERE root_id=?)",[root])?;
    tx.execute("UPDATE collab_work_items SET state='review',version=version+1,owner_agent_id=NULL,active_run_id=NULL
        WHERE root_id=? AND state IN ('ready','blocked','assigned')",[root])?;
    Ok(())
}
