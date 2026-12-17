//! Derive authority only from the server's durable run and dispatch records.
use crate::{GatewayState, desktop_policy};
use anyhow::{Result, ensure};
use ea_policy::computer::{Decision, Verdict};
use ea_protocol::now_ms;
use rusqlite::params;
use serde_json::Value;

pub fn project(budget: &Value, tools: &[String]) -> Option<String> {
    let project = budget.get("desktop_project_id")?.as_str()?;
    let targets = budget.get("desktop_targets")?.as_array()?;
    if project.trim().is_empty()
        || targets.is_empty()
        || targets.iter().any(|t| {
            t.as_str().is_none_or(|s| {
                s.is_empty()
                    || s.len() > 64
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            })
        })
        || !tools
            .iter()
            .any(|t| ea_core::context::requires_explicit_capability(t))
    {
        return None;
    }
    Some(project.to_owned())
}

pub(super) fn authority(
    s: &GatewayState,
    run: &str,
    host: &str,
    target: &str,
    op: &str,
) -> Result<Option<Decision>> {
    if run.is_empty() {
        return Ok(None);
    }
    let (source,sid,agent,project_id,principal,department) = s.executions.db.lock().query_row(
        "SELECT source,session_id,agent_id,project_id,requester_id,department_id FROM task_runs WHERE run_id=? AND state='running'",
        [run],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?)))?;
    if source == "human" {
        ensure!(
            !["wfs_", "bcw_", "rtw_"]
                .iter()
                .any(|prefix| sid.starts_with(prefix))
        );
        return Ok(None);
    }
    ensure!(source == "delegation");
    if sid.starts_with("wfs_") {
        let (budget,tools,jobs)=s.executions.db.lock().query_row(
            "SELECT d.budget_json,d.allowed_tools_json,d.allowed_jobs_json FROM task_runs r
             JOIN workflow_runs w ON w.root_run_id=r.root_run_id AND w.department_id=r.department_id
              AND w.requester_id=r.requester_id AND w.state='running'
             JOIN workflow_definitions d ON d.definition_id=w.definition_id AND d.version=w.definition_version
              AND d.department_id=w.department_id AND d.status='published' AND length(d.approved_by)>0
             WHERE r.run_id=? AND instr(r.request_key,'wf_'||w.workflow_run_id||'_')=1",
            [run],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?;
        let budget: Value = serde_json::from_str(&budget)?;
        let tools: Vec<String> = serde_json::from_str(&tools)?;
        let jobs: Vec<String> = serde_json::from_str(&jobs)?;
        let job = s.departments.job_code_of(&agent)?.unwrap_or_default();
        let tool = match op {
            "read" | "download" => "browser_task",
            "inspect" => "computer_observe",
            _ => "computer_act",
        };
        ensure!(
            !job.is_empty()
                && jobs.contains(&job)
                && tools.iter().any(|t| t == tool)
                && project(&budget, &tools) == Some(project_id)
                && budget["desktop_targets"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == target))
                && (!matches!(op, "download" | "export")
                    || tools.iter().any(|t| t == "shared_publish"))
        );
        return Ok(None);
    }
    // One directed assignment only. An informational message or an
    // untraceable forwarding chain cannot act as a capability.
    ensure!(sid.starts_with("bcw_"));
    let (parent_sid,parent_id,steps)=s.executions.db.lock().query_row(
       "SELECT p.session_id,p.run_id,(SELECT count(*) FROM desktop_actions WHERE run_id=p.run_id)+
         (SELECT count(*) FROM browser_steps WHERE run_id=p.run_id)
        FROM task_runs child JOIN bot_deliveries b ON child.request_key='bc_deliv_'||b.delivery_id
        JOIN bot_messages m ON m.message_id=b.message_id AND m.kind='delegation'
        JOIN bot_conversations c ON c.conversation_id=b.conversation_id AND c.status='open'
        JOIN task_runs p ON p.run_id=c.root_run_id AND p.agent_id=m.sender_id AND p.source='human'
        WHERE child.run_id=?1 AND b.target_agent_id=?2 AND b.status='processing' AND b.lease_until_ms>?3
          AND b.caller_principal_id=?4 AND p.requester_id=?4 AND c.project_id=?5 AND p.project_id=?5
          AND p.department_id=?6 AND c.department_id=?6 AND p.deadline>?3
          AND p.state IN ('running','waiting_child') AND p.agent_id!=?2",
        params![run,agent,now_ms(),principal,project_id,department],
        |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,u32>(2)?)))?;
    let parent = s
        .session_store
        .get(&parent_sid)?
        .ok_or_else(|| anyhow::anyhow!("origin_missing"))?;
    ensure!(
        parent.project_id.as_ref() == Some(&project_id)
            && parent.department_id.as_ref() == Some(&department)
            && parent.caller_id.as_ref() == Some(&principal)
    );
    let decision =
        desktop_policy::decide_inner(s, &parent, host, target, op, &parent_id, steps, true, None)?;
    ensure!(matches!(decision.verdict, Verdict::Allow | Verdict::Ask));
    Ok(Some(decision))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn workflow_project_is_an_explicit_published_template_input() {
        let tools = vec!["browser_task".into()];
        let b = json!({"desktop_project_id":"p","desktop_targets":["weekly"]});
        assert_eq!(project(&b, &tools).as_deref(), Some("p"));
        assert!(project(&b, &[]).is_none());
        for invalid in [
            json!({}),
            json!({"desktop_project_id":"p","desktop_targets":[]}),
            json!({"desktop_project_id":"p","desktop_targets":["https://example.test"]}),
        ] {
            assert!(project(&invalid, &tools).is_none());
        }
    }
}
