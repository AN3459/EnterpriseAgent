use super::*;
use ea_core::bot_router::BotMessageSendRequest;

impl Admission<'_> {
    fn bind(
        &self,
        tx: &Transaction<'_>,
        origin: TrustedOrigin<'_>,
        input: &str,
    ) -> Result<CollabBinding> {
        let (kind, key) = match origin {
            TrustedOrigin::LiveRun(id) => return self.lookup(tx, "run", id),
            TrustedOrigin::Employee(id) => ("employee", id),
            TrustedOrigin::Message(id) => ("message", id),
            TrustedOrigin::Workflow(id) => ("workflow", id),
            TrustedOrigin::Routine(id) => ("routine", id),
        };
        let origin_key = json!([1, self.actor, self.dept, self.project, kind, key]).to_string();
        let mut policy = self.limits.clone();
        policy.tighten(tx, self.dept, "*", "*", false)?;
        let b = CollabBinding {
            root: format!("cr_{}", Uuid::new_v4().simple()),
            work: format!("work_{}", Uuid::new_v4().simple()),
            revision: 1,
        };
        tx.execute("INSERT INTO collab_roots(root_id,origin_key,requester_id,department_id,project_id,deadline_ms,state,policy_json)
            VALUES(?,?,?,?,?,?,'active',?)",params![b.root,origin_key,self.actor,self.dept,self.project,now_ms()+86_400_000,serde_json::to_string(&policy)?])?;
        tx.execute("INSERT INTO collab_work_items(work_id,root_id,intent_key,input_digest,acceptance_json,eligibility_json,root_revision,state)
            VALUES(?,?,'origin',?,'{}','[]',1,'ready')",params![b.work,b.root,input])?;
        source(tx, "origin", &b.root, &b, input, Some(key), None)?;
        if kind == "routine" {
            source(tx, kind, key, &b, input, None, None)?;
        }
        Ok(b)
    }

    fn lookup(&self, tx: &Transaction<'_>, kind: &str, key: &str) -> Result<CollabBinding> {
        tx.query_row("SELECT r.root_id,w.work_id,r.revision FROM collab_work_sources s JOIN collab_work_items w USING(work_id)
            JOIN collab_roots r USING(root_id) WHERE s.source_kind=? AND s.source_key=? AND s.root_revision=r.revision
            AND w.root_revision=r.revision AND r.requester_id=? AND r.department_id=? AND r.project_id IS ?
            AND r.deadline_ms>? AND r.state='active'",params![kind,key,self.actor,self.dept,self.project,now_ms()],
            |r|Ok(CollabBinding{root:r.get(0)?,work:r.get(1)?,revision:r.get(2)?})).optional()?
            .ok_or_else(||anyhow::anyhow!("untrusted_collab_origin"))
    }
}

fn job(tx: &Connection, id: &str) -> Result<String> {
    Ok(tx.query_row(
        "SELECT job_code FROM department_bots WHERE agent_id=? AND status='active'",
        [id],
        |r| r.get(0),
    )?)
}

fn live_parent(
    tx: &Transaction<'_>,
    ctx: &Admission<'_>,
    sender: &str,
    sid: &str,
    id: &str,
    root: &str,
) -> Result<CollabBinding> {
    ensure!(tx.prepare("SELECT 1 FROM task_runs t JOIN queue_entries q USING(run_id)
        WHERE t.run_id=? AND t.root_run_id=? AND t.session_id=? AND t.agent_id=? AND t.state='running'
        AND q.lease_owner IS NOT NULL AND q.lease_until>? AND t.deadline>?")?
        .exists(params![id,root,sid,sender,now_ms(),now_ms()])?,"untrusted_collab_origin");
    ctx.bind(tx, TrustedOrigin::LiveRun(id), "")
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn admit_message(
    tx: &Transaction<'_>,
    config: &DaemonConfig,
    req: &BotMessageSendRequest,
    dept: &str,
    project: Option<&str>,
    sender: &str,
    src: &str,
    target: &str,
    dst: &str,
    mid: &str,
    dispatchable: bool,
) -> Result<(String, String)> {
    let ctx = Admission {
        actor: &req.caller_principal_id,
        dept,
        project,
        limits: Limits::deployment(config, dept),
    };
    let artifacts: String = tx.query_row(
        "SELECT json_group_array(json_array(entry_id,version,digest)) FROM
        (SELECT * FROM message_artifacts WHERE message_id=? ORDER BY entry_id,version)",
        [mid],
        |r| r.get(0),
    )?;
    let input = digest(&json!([
        req.kind,
        req.body,
        artifacts,
        req.reply_to_message_id
    ]));
    let current = ea_llm::Run::current();
    let parent_id = current.as_ref().map(|r| r.context.run_id.to_string());
    let parent = if let Some(run) = current {
        let root = run.context.root_run_id.to_string();
        ensure!(
            req.root_run_id.as_ref().is_none_or(|s| s == &root),
            "untrusted_collab_origin"
        );
        live_parent(
            tx,
            &ctx,
            sender,
            &req.sender_session_id,
            &run.context.run_id.to_string(),
            &root,
        )?
    } else {
        ensure!(req.root_run_id.is_none(), "untrusted_collab_origin");
        // An employee entering an existing thread does not inherit another employee's authority.
        ctx.bind(tx, TrustedOrigin::Message(mid), &input)?
    };
    if parent_id.is_none()
        && req.sender_agent_id.is_none()
        && !req.sender_session_id.is_empty()
        && !ctx.actor.starts_with("service:")
    {
        tx.execute(
            "INSERT OR IGNORE INTO collab_employee_sessions VALUES(?,?,?)",
            params![parent.root, req.sender_session_id, ctx.actor],
        )?;
    }
    let branch = dispatchable
        && req.kind == ea_protocol::BotMessageKind::Delegation
        && req.reply_to_message_id.is_none();
    if branch
        && ctx.limits.enabled
        && let Some(id) = &parent_id
    {
        ensure!(
            tx.prepare(
                "SELECT 1 FROM collab_work_runs WHERE run_id=? AND role IN ('origin','executor')"
            )?
            .exists([id])?,
            "read_only_discussion"
        );
    }
    let b = work::admit_child(
        tx,
        &parent,
        &format!("message:{mid}"),
        &input,
        &[target],
        (src, dst),
        &ctx.limits,
        branch,
    )?;
    source(
        tx,
        "message",
        mid,
        &b,
        &input,
        parent_id.as_deref(),
        Some((src, dst)),
    )?;
    tx.execute(
        "UPDATE bot_messages SET collab_root_id=?,work_id=?,root_revision=? WHERE message_id=?",
        params![b.root, b.work, b.revision, mid],
    )?;
    Ok((b.root, b.work))
}

pub(crate) fn admit_workflow(
    tx: &Transaction<'_>,
    limits: Limits,
    wf: &str,
    parent: Option<&str>,
) -> Result<()> {
    let (actor,dept,def,version,args,existing):(String,String,String,i64,String,Option<String>)=tx.query_row(
        "SELECT requester_id,department_id,definition_id,definition_version,args_json,collab_root_id FROM workflow_runs WHERE workflow_run_id=?",
        [wf],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
    ensure!(tx.prepare("SELECT 1 FROM workflow_definitions d JOIN department_members m USING(department_id)
        WHERE d.definition_id=? AND d.version=? AND d.department_id=? AND d.status='published' AND m.principal_id=? AND m.status='active'")?
        .exists(params![def,version,dept,actor])?,"workflow_authorization_expired");
    let ctx = Admission {
        actor: &actor,
        dept: &dept,
        project: None,
        limits,
    };
    let input = digest(&json!([def, version, args]));
    let routine:Option<String>=tx.query_row("SELECT json_array(t.routine_id,t.schedule_key) FROM routine_trigger_dedup t
        JOIN routine_bindings b USING(routine_id) WHERE t.workflow_run_id=? AND b.department_id=? AND b.definition_id=? AND b.definition_version=?",
        params![wf,dept,def,version],|r|r.get(0)).optional()?;
    let b = if let Some(old) = parent.or(existing.as_ref().map(|_| wf)) {
        let prev = ctx.lookup(tx, "workflow", old)?;
        ensure!(tx.prepare("SELECT 1 FROM collab_work_sources WHERE source_kind='workflow' AND source_key=? AND input_digest=?")?
            .exists(params![old,input])?,"workflow_input_changed");
        prev
    } else if let Some(ref key) = routine {
        ctx.bind(tx, TrustedOrigin::Routine(key), &input)?
    } else if let Some(run) = ea_llm::Run::current() {
        live_parent(
            tx,
            &ctx,
            run.context.agent_id.as_deref().unwrap_or_default(),
            run.context.session_id.as_deref().unwrap_or_default(),
            &run.context.run_id.to_string(),
            &run.context.root_run_id.to_string(),
        )?
    } else {
        ctx.bind(tx, TrustedOrigin::Workflow(wf), &input)?
    };
    source(
        tx,
        "workflow",
        wf,
        &b,
        &input,
        parent.or(routine.as_deref()),
        None,
    )?;
    tx.execute("UPDATE workflow_runs SET collab_root_id=?,work_id=?,root_revision=? WHERE workflow_run_id=?",params![b.root,b.work,b.revision,wf])?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn admit_run(
    tx: &Transaction<'_>,
    limits: Limits,
    run: &ea_llm::Run,
    sender: &str,
    meta: &ea_protocol::SessionMeta,
    kind: &str,
    key: &str,
    input: &str,
    link: Option<&crate::run_deliveries::Delegation<'_>>,
    message: Option<&str>,
) -> Result<()> {
    let id = run.context.run_id.to_string();
    let dept = meta
        .department_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("missing department"))?;
    let agent = meta
        .agent_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("missing agent"))?;
    let ctx = Admission {
        actor: sender,
        dept,
        project: meta.project_id.as_deref(),
        limits,
    };
    let (b, role) = if let Some(mid) = message {
        let b = ctx.lookup(tx, "message", mid)?;
        let (branch,parent):(bool,Option<String>)=tx.query_row(
            "SELECT m.kind='delegation' AND m.reply_to_message_id IS NULL,s.authority_ref FROM bot_messages m
            JOIN collab_work_sources s ON s.source_kind='message' AND s.source_key=m.message_id
            WHERE m.message_id=? AND m.work_id=? AND m.collab_root_id=?",params![mid,b.work,b.root],|r|Ok((r.get(0)?,r.get(1)?)))?;
        if let Some(pid) = parent {
            ensure!(tx.prepare("SELECT 1 FROM task_runs WHERE run_id=? AND state NOT IN ('cancelled','failed','interrupted','budget_exceeded','recovery_required')")?
                .exists([pid])?,"invalid_message_parent");
        }
        (b, if branch { "executor" } else { "discussion" })
    } else if let Some(link) = link {
        let parent = ctx.lookup(tx, "run", &link.parent)?;
        if ctx.limits.enabled {
            ensure!(tx.prepare("SELECT 1 FROM collab_work_runs WHERE run_id=? AND role IN ('origin','executor')")?.exists([&link.parent])?,"read_only_discussion");
        }
        let jobs = (job(tx, link.sender)?, job(tx, agent)?);
        let b = work::admit_child(
            tx,
            &parent,
            &format!("direct:{}", link.delivery),
            input,
            &[agent],
            (&jobs.0, &jobs.1),
            &ctx.limits,
            true,
        )?;
        source(
            tx,
            "direct",
            link.delivery,
            &b,
            input,
            Some(&link.parent),
            Some((&jobs.0, &jobs.1)),
        )?;
        (b, "executor")
    } else if kind == "callback" {
        let parent: String = tx.query_row(
            "SELECT parent_run_id FROM run_deliveries WHERE callback_run_id=?",
            [&id],
            |r| r.get(0),
        )?;
        (ctx.lookup(tx, "run", &parent)?, "callback")
    } else if let Some((wf, step, step_digest)) = &run.workflow_step {
        let parent = ctx.lookup(tx, "workflow", wf)?;
        ensure!(meta.session_id.starts_with("wfs_") && tx.prepare("SELECT 1 FROM workflow_runs WHERE workflow_run_id=? AND state='running' AND root_run_id=?")?
            .exists(params![wf,run.context.root_run_id.to_string()])?,"stale_workflow");
        let jobs = job(tx, agent)?;
        let mixed=tx.prepare("SELECT 1 FROM rd_gate_sessions s JOIN workflow_runs w USING(workflow_run_id)
            JOIN workflow_definitions d ON d.definition_id=w.definition_id AND d.version=w.definition_version AND d.department_id=w.department_id
            WHERE s.session_id=? AND s.workflow_run_id=? AND s.job_code IN ('qa','secops') AND w.definition_version=2 AND d.script_body=?")?
            .exists(params![meta.session_id,wf,crate::rd_pipeline::standard_rd_gate_script()])?;
        let stable=tx.query_row("SELECT source_key FROM collab_work_sources WHERE source_kind='workflow' AND work_id=? ORDER BY rowid LIMIT 1",[&parent.work],|r|r.get::<_,String>(0))?;
        let intent = digest(&json!(["step", stable, step, step_digest]));
        let previous: Option<(String, String)> = tx
            .query_row(
                "SELECT work_id,state FROM collab_work_items WHERE root_id=? AND intent_key=?",
                params![parent.root, intent],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let b = if let Some((work, status)) = previous {
            ensure!(
                matches!(status.as_str(), "review" | "cancelled")
                    && !effects::unresolved(tx, &work)?,
                "workflow_step_already_claimed"
            );
            work::reopen(tx, &parent, &work, step_digest, agent, mixed)?
        } else {
            work::admit_child_inner(
                tx,
                &parent,
                &intent,
                step_digest,
                &[agent],
                ("workflow", &jobs),
                &ctx.limits,
                true,
                mixed,
            )?
        };
        source(
            tx,
            "step",
            &json!([wf, step]).to_string(),
            &b,
            step_digest,
            Some(wf),
            Some(("workflow", &jobs)),
        )?;
        (b, "executor")
    } else {
        let routine: Option<String> = if kind == "routine" {
            tx.query_row("SELECT json_array(routine_id,schedule_key) FROM routine_trigger_dedup WHERE session_id=?",[&meta.session_id],|r|r.get(0)).optional()?
        } else {
            None
        };
        let event = json!([kind, meta.session_id, key]).to_string();
        let origin = routine
            .as_deref()
            .map(TrustedOrigin::Routine)
            .unwrap_or(TrustedOrigin::Employee(&event));
        (ctx.bind(tx, origin, input)?, "origin")
    };
    source(tx, "run", &id, &b, input, Some(&meta.session_id), None)?;
    work::try_assign_tx(tx, &b, &id, agent, role)?;
    if link.is_some() {
        progress::handoff(tx, &b.root, &b.work)?;
    }
    Ok(())
}
