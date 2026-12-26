//! Shared Leader triage, direct specialist routing, deterministic status queries,
//! group dispatch priority, and independent QA enforcement.

use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Json, Router, routing::post};
use ea_protocol::{AgentKind, AgentProfile, PrincipalRecord};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::GatewayState;
use crate::authz::signed;

pub const MAX_EXPLICIT_GROUP_TARGETS: usize = 4;

pub(crate) enum GroupDispatchPlan {
    DirectMentions { targets: Vec<AgentProfile> },
    ReplyTarget { target: AgentProfile },
    PrimaryLead { target: AgentProfile },
}

/// Shared group routing resolver enforcing:
/// 1) Explicit recipients / `@mentions` (error if unknown explicit recipient or exceeds max fanout),
/// 2) Reply-to agent speaker priority,
/// 3) Group Primary fallback (distinct from department Leader).
pub(crate) fn resolve_group_dispatch(
    prompt: &str,
    mentioned_agent_ids: &[String],
    reply_target: Option<AgentProfile>,
    primary_agent_id: Option<&str>,
    members: &[AgentProfile],
    max_targets: usize,
) -> Result<GroupDispatchPlan, String> {
    let direct = |mut targets: Vec<AgentProfile>| {
        if let Some(index) = reply_target
            .as_ref()
            .and_then(|reply| targets.iter().position(|m| m.id == reply.id))
        {
            let primary = targets.remove(index);
            targets.insert(0, primary);
        }
        GroupDispatchPlan::DirectMentions { targets }
    };
    if !mentioned_agent_ids.is_empty() {
        let mut targets = Vec::new();
        for raw_id in mentioned_agent_ids {
            let trimmed = raw_id.trim();
            let member = members
                .iter()
                .find(|m| m.id == trimmed || m.handle.eq_ignore_ascii_case(trimmed.trim_start_matches('@')))
                .ok_or_else(|| format!("Invalid explicit recipient `{trimmed}` for this room"))?;
            if !targets.iter().any(|existing: &AgentProfile| existing.id == member.id) {
                targets.push(member.clone());
            }
        }
        if targets.len() > max_targets {
            return Err(format!(
                "Too many explicit recipients ({}); max allowed is {max_targets}",
                targets.len()
            ));
        }
        return Ok(direct(targets));
    }

    let prompt_mentions = crate::group_room::extract_explicit_mentions(prompt, &[], members);
    if !prompt_mentions.is_empty() {
        if prompt_mentions.len() > max_targets {
            return Err(format!(
                "Too many explicit recipients ({}); max allowed is {max_targets}",
                prompt_mentions.len()
            ));
        }
        return Ok(direct(prompt_mentions));
    }

    if let Some(target) = reply_target {
        return Ok(GroupDispatchPlan::ReplyTarget { target });
    }

    let primary = primary_agent_id
        .and_then(|pid| members.iter().find(|m| m.id == pid))
        .or_else(|| members.first())
        .cloned()
        .ok_or_else(|| "Group room has no available member bots".to_string())?;
    Ok(GroupDispatchPlan::PrimaryLead { target: primary })
}

/// Answers status / progress queries deterministically from persisted `task_runs` with zero LLM calls.
pub(crate) fn try_deterministic_status_query(
    state: &GatewayState,
    caller: &PrincipalRecord,
    session_id: &str,
    prompt: &str,
) -> Option<String> {
    let normalized = prompt.trim().to_ascii_lowercase();
    let is_status = matches!(
        normalized.as_str(),
        "/status" | "status" | "task status" | "进度" | "查询进度" | "任务进度"
    );
    if !is_status {
        return None;
    }
    let meta = state.session_store.get(session_id).ok().flatten()?;
    if !state.can_read_session(caller, &meta) {
        return None;
    }
    let row: Option<(String, String, i64, Option<String>, Option<String>)> = state
        .executions
        .db
        .lock()
        .query_row(
            "SELECT r.run_id, r.state, r.revision, r.result_json, r.task_id
             FROM task_runs r JOIN queue_entries q USING(run_id)
             WHERE r.session_id=?1 AND r.requester_id=?2
             ORDER BY q.enqueue_seq DESC LIMIT 1",
            rusqlite::params![session_id, caller.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((run_id, run_state, revision, result_json, task_id)) = row else {
        return Some(format!(
            "Session `{session_id}` has no recorded durable runs yet."
        ));
    };
    let parsed = result_json
        .as_deref()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    let verified = parsed
        .as_ref()
        .and_then(|v| v.get("verified").and_then(|b| b.as_bool()))
        .unwrap_or(false);
    let failure = parsed
        .as_ref()
        .and_then(|v| v.get("failure").and_then(|f| f.as_str()))
        .unwrap_or("none");
    Some(format!(
        "run_id={run_id} state={run_state} revision={revision} verified={verified} failure={failure} task_id={}",
        task_id.as_deref().unwrap_or("none")
    ))
}

/// Resolves an active independent QA bot in `department_id` strictly distinct from `dev_agent_id`.
pub(crate) fn resolve_independent_qa_job(
    state: &GatewayState,
    department_id: &str,
    dev_agent_id: &str,
) -> anyhow::Result<Option<AgentProfile>> {
    let Some(qa_id) = state
        .departments
        .active_bot_by_job(department_id, "qa", Some(dev_agent_id))?
    else {
        return Ok(None);
    };
    let Some(profile) = state.agent_store.get(&qa_id)? else {
        return Ok(None);
    };
    if profile.kind != AgentKind::TeamBot || profile.id == dev_agent_id {
        return Ok(None);
    }
    Ok(Some(profile))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DispatchRequest {
    prompt: String,
    session_id: Option<String>,
    target_agent_id: Option<String>,
    workflow_definition_id: Option<String>,
}

async fn resolve_department_dispatch(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(department_id): AxumPath<String>,
    Json(req): Json<DispatchRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    let is_member: bool = state
        .departments
        .database()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM departments d
                JOIN department_members m ON m.department_id=d.id
                WHERE d.id=?1 AND d.status='active' AND m.principal_id=?2 AND m.status='active')",
            rusqlite::params![department_id, caller.id],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if !is_member {
        return Err((StatusCode::FORBIDDEN, "department membership required".into()));
    }

    if let Some(sid) = req.session_id.as_deref()
        && let Some(summary) = try_deterministic_status_query(&state, &caller, sid, &req.prompt)
    {
        return Ok(Json(json!({
            "route": "deterministic_status",
            "leader_calls": 0,
            "summary": summary,
        })));
    }

    if let Some(target_id) = req.target_agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !state.departments.active_member(&department_id, target_id, &caller.id) {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("explicit recipient `{target_id}` is unavailable in department `{department_id}`"),
            ));
        }
        let agent = state
            .agent_store
            .get(target_id)
            .ok()
            .flatten()
            .filter(|a| a.kind == AgentKind::TeamBot && a.is_visible_to_principal(&caller))
            .ok_or_else(|| {
                (
                    StatusCode::FORBIDDEN,
                    format!("explicit recipient `{target_id}` is not visible to caller"),
                )
            })?;
        return Ok(Json(json!({
            "route": "direct_specialist",
            "leader_calls": 0,
            "agent_id": agent.id,
            "handle": agent.handle,
        })));
    }

    if let Some(def_id) = req
        .workflow_definition_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let def = state
            .workflows
            .get_published_definition(&department_id, def_id, None)
            .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        return Ok(Json(json!({
            "route": "workflow",
            "leader_calls": 0,
            "definition_id": def.definition_id,
            "version": def.version,
        })));
    }

    let leader_id = state
        .departments
        .leader_of(&department_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| {
            (
                StatusCode::CONFLICT,
                format!("department `{department_id}` has no active Leader"),
            )
        })?;
    Ok(Json(json!({
        "route": "leader_triage",
        "leader_calls": 1,
        "leader_agent_id": leader_id,
    })))
}

pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new().route(
        "/api/departments/{id}/dispatch",
        post(resolve_department_dispatch),
    )
}
