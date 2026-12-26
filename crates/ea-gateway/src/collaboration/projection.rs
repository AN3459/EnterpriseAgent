use super::*;
use ea_protocol::CollaborationProgress;

/// Only project the viewer's own task. Do not expose hidden steps or counts.
pub(crate) fn for_task(
    state: &GatewayState,
    viewer: &str,
    task: &crate::tasks::AgentTaskRecord,
) -> Result<Option<CollaborationProgress>> {
    if viewer != task.owner_principal_id {
        return Ok(None);
    }
    let conn = state.executions.db.lock();
    let row=conn.query_row("SELECT w.work_id,w.root_revision,w.state,w.owner_agent_id,r.department_id,r.project_id,
        CASE WHEN r.state='held' THEN 'revision_held' WHEN w.state='review' THEN 'needs_human_review'
             WHEN w.state='blocked' THEN 'pending_dependency' END
        FROM task_runs t JOIN collab_work_runs c USING(run_id) JOIN collab_work_items original USING(work_id)
        JOIN collab_roots r USING(root_id) JOIN collab_work_items w ON w.root_id=r.root_id
        WHERE t.task_id=?1 AND t.session_id=?2 AND t.requester_id=?3 AND t.agent_id=?4 AND r.requester_id=?3
        AND json_extract(r.policy_json,'$.enabled') AND w.parent_id IS NOT NULL
        ORDER BY t.created_at_ms DESC, w.rowid DESC LIMIT 1",
        params![task.task_id,task.thread_session_id,viewer,task.agent_id],
        |r|Ok((CollaborationProgress{work_id:r.get(0)?,input_revision:r.get(1)?,state:r.get(2)?,owner:None,reason:r.get(6)?},
            r.get::<_,Option<String>>(3)?,r.get::<_,String>(4)?,r.get::<_,Option<String>>(5)?))).optional()?;
    let Some((mut view, agent, dept, project)) = row else {
        return Ok(None);
    };
    let Some(agent) = agent.or(conn
        .query_row(
            "SELECT agent_id FROM collab_work_runs JOIN task_runs USING(run_id)
        WHERE work_id=? AND role='executor' ORDER BY owner_epoch DESC LIMIT 1",
            [&view.work_id],
            |r| r.get(0),
        )
        .optional()?)
    else {
        return Ok(None);
    };
    if !crate::bot_conversations::authorize_bot_tx(
        &conn,
        &dept,
        project.as_deref(),
        &agent,
        viewer,
        false,
    )? {
        return Ok(None);
    }
    if view.state == "assigned" {
        view.owner = Some(conn.query_row(
            "SELECT substr(json_extract(profile_json,'$.name'),1,80) FROM agents WHERE id=?",
            [agent],
            |r| r.get(0),
        )?);
    }
    Ok(Some(view))
}
