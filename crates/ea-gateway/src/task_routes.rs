//! Task Threads + Background Work API implementation.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use ea_core::read_rollout_events_after;
use ea_protocol::{
    AgentTaskView, AgentWorkSnapshot, AsyncBotTaskView, EventMsg, MessageAuthor, Op, SessionMeta,
    SubagentRecord, Submission, now_ms,
};
use serde::Deserialize;

use crate::GatewayState;
use crate::routes_ext::{project_agent_for_viewer, resolve_caller_principal};

#[derive(Deserialize)]
pub struct CreateTaskRequest {
    pub title: Option<String>,
    pub parent_session_id: Option<String>,
    pub source_entry_seq: Option<u64>,
    pub initial_prompt: Option<String>,
    pub cwd: Option<PathBuf>,
}

#[derive(Deserialize)]
pub struct TaskListQuery {
    #[serde(default)]
    pub include_recently_done: bool,
}

#[derive(Deserialize)]
pub struct PatchTaskRequest {
    pub status: Option<String>,
    pub pinned: Option<bool>,
    pub last_read_seq: Option<u64>,
    pub title: Option<String>,
}

fn runtime_state(state: &GatewayState, rec: &crate::tasks::AgentTaskRecord) -> (String, u64) {
    let meta = state
        .session_store
        .get(&rec.thread_session_id)
        .ok()
        .flatten();
    let unread = meta
        .as_ref()
        .map(|m| m.last_seq.saturating_sub(rec.last_read_seq))
        .unwrap_or(0);
    if rec.status == "done" {
        return ("done".to_string(), unread);
    }
    if meta.as_ref().is_some_and(|m| m.department_id.is_some()) {
        match state.executions.task_runtime(rec) {
            Ok(Some(status)) => {
                let runtime = match status.as_str() {
                    "accepted" | "queued" | "running" | "verifying" | "waiting_child" => "in_progress",
                    "completed" | "cancelled" => "idle",
                    _ => "blocked",
                };
                return (runtime.into(), unread);
            }
            Err(_) => return ("blocked".into(), unread),
            Ok(None) => {}
        }
    }
    if let Some(handle) = state.sessions.get(&rec.thread_session_id) {
        if handle.has_any_pending_approval() {
            return ("blocked".to_string(), unread);
        }
        if handle.is_turn_active() {
            return ("in_progress".to_string(), unread);
        }
    }
    ("idle".to_string(), unread)
}

fn visible_task(state: &GatewayState, caller: &ea_protocol::PrincipalRecord, task: &crate::tasks::AgentTaskRecord) -> bool {
    if !state.departments.has_jobs() { return true; }
    state.session_store.get(&task.thread_session_id).ok().flatten()
        .is_some_and(|meta| state.can_read_session(caller,&meta))
}

fn task_view(
    state: &GatewayState,
    viewer: &str,
    rec: &crate::tasks::AgentTaskRecord,
) -> AgentTaskView {
    let (runtime, unread) = runtime_state(state, rec);
    let mut view = rec.to_view(&runtime, unread);
    view.collaboration = crate::collaboration::projection::for_task(state, viewer, rec)
        .ok()
        .flatten();
    view
}

fn quote_from_parent(data_dir: &Path, parent: &SessionMeta, seq: u64) -> Option<String> {
    let rollout = data_dir
        .join("sessions")
        .join(&parent.session_id)
        .join("rollout.jsonl");
    let events = read_rollout_events_after(&rollout, seq.saturating_sub(1));
    let event = events.into_iter().find(|e| e.seq == seq)?;
    let text = match &event.msg {
        EventMsg::TurnStarted { user_prompt, .. } => user_prompt.clone(),
        EventMsg::TextDelta { delta, .. }
        | EventMsg::ReasoningDelta { delta, .. }
        | EventMsg::ToolOutputDelta { chunk: delta, .. } => delta.clone(),
        EventMsg::ToolCallStarted {
            tool_name,
            args_summary,
            ..
        } => format!("{tool_name} {args_summary}"),
        other => serde_json::to_string(other).unwrap_or_default(),
    };
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let compact = if compact.is_empty() {
        text.trim().to_string()
    } else {
        compact
    };
    if compact.is_empty() {
        None
    } else {
        Some(compact.chars().take(1200).collect())
    }
}

fn default_task_title(quote: Option<&str>) -> String {
    let raw = quote
        .unwrap_or("Task thread")
        .trim()
        .trim_start_matches(|c: char| c == '#' || c == '-' || c == '>')
        .trim();
    let first = raw
        .split(['\n', '。', '.', '!', '?', '！', '？'])
        .next()
        .unwrap_or(raw)
        .trim();
    first.chars().take(72).collect()
}

fn thread_origin_block(parent: &SessionMeta, seq: Option<u64>, quote: &str) -> String {
    format!(
        "<thread_origin parent_session_id=\"{}\" entry_seq=\"{}\">{}</thread_origin>",
        parent.session_id,
        seq.map(|s| s.to_string()).unwrap_or_default(),
        quote
    )
}

fn submit_initial_prompt(
    state: &Arc<GatewayState>,
    handle: &ea_core::SessionHandle,
    session_id: &str,
    caller: &ea_protocol::PrincipalRecord,
    prompt: String,
) -> anyhow::Result<()> {
    state
        .submit_with_rbac(
            handle,
            &caller.id,
            Submission {
                id: format!("sub_{}", uuid::Uuid::new_v4()),
                session_id: session_id.to_string(),
                op: Op::UserTurn {
                    prompt,
                    author: Some(MessageAuthor::from_principal(caller)),
                    mentioned_agent_ids: Vec::new(),
                    reply_to_seq: None,
                    attachments: Vec::new(),
                    client_turn_id: None,
                    display_text: None,
                    initiator: None,
                    delivery_mode: None,
                    in_reply_to_message_id: None,
                    client_stream_id: None,
                    client_seq: None,
                    pending_attachments: Vec::new(),
                },
            },
        )
        .map_err(anyhow::Error::msg)
}

fn department_scope(state: &GatewayState, agent: &str, principal: &str)
    -> Result<Option<String>,(StatusCode,String)> {
    let denied = || (StatusCode::FORBIDDEN, "Department access denied".to_string());
    let dept = state.departments.department_of(agent).map_err(|_| denied())?;
    if dept.as_ref().is_some_and(|d| !state.departments.active_member(d,agent,principal)) {
        return Err(denied());
    }
    Ok(dept)
}

pub async fn create_task_thread(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
    Json(req): Json<CreateTaskRequest>,
) -> Result<Json<AgentTaskView>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if project_agent_for_viewer(&state, &caller, &agent).is_none() {
        return Err((StatusCode::FORBIDDEN, "agent is not visible".to_string()));
    }

    let dept = department_scope(&state, &agent_id, &caller.id)?;
    if dept.is_some() && req.cwd.is_some() {
        return Err((StatusCode::BAD_REQUEST, "Department workspace is managed".into()));
    }
    let parent_meta = if let Some(pid) = req.parent_session_id.as_deref() {
        let meta = state
            .session_store
            .get(pid)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or((StatusCode::NOT_FOUND, "parent session not found".to_string()))?;
        if !state.can_read_session(&caller, &meta)
            || dept != meta.department_id
            || (dept.is_some() && meta.agent_id.as_deref() != Some(agent_id.as_str()))
        {
            return Err((StatusCode::FORBIDDEN, "access denied to parent session".to_string()));
        }
        Some(meta)
    } else {
        None
    };

    let source_quote = match (&parent_meta, req.source_entry_seq) {
        (Some(parent), Some(seq)) => quote_from_parent(&state.data_dir, parent, seq),
        _ => None,
    };
    if let Some(quote) = &source_quote {
        tracing::debug!(
            parent = parent_meta.as_ref().map(|m| m.session_id.as_str()),
            quote_chars = quote.chars().count(),
            "captured task thread origin"
        );
    }
    let title = req
        .title
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| default_task_title(source_quote.as_deref()));

    let cwd = req.cwd.or_else(|| {
        parent_meta.as_ref().map(|p| {
            p.source_repo_cwd
                .clone()
                .unwrap_or_else(|| p.cwd.clone())
        })
    });
    // Only allocate a fresh worktree when the parent actually points at an external Git repo.
    // Group-room workspaces and managed sandboxes are not Git repositories.
    let use_worktree = Some(
        parent_meta
            .as_ref()
            .is_some_and(|p| p.source_repo_cwd.is_some())
            && agent.isolate_worktree,
    );
    let meta = state
        .create_session_for_agent_with_prefix(
            Some(format!("Task · {title}")),
            if dept.is_some() { None } else { cwd },
            None,
            None,
            None,
            Some(agent_id.clone()),
            Some(caller.id.clone()),
            if dept.is_some() { None } else { use_worktree },
            None,
            parent_meta.as_ref().and_then(|p|p.project_id.clone()),
        )
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let task = state
        .tasks
        .create(
            &agent_id,
            &caller.id,
            req.parent_session_id.as_deref(),
            &meta.session_id,
            req.source_entry_seq,
            source_quote.as_deref(),
            &title,
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if let Some(handle) = state.sessions.get(&meta.session_id).map(|h| h.clone()) {
        {
            let mut m = handle.meta.lock();
            m.parent_session_id = req.parent_session_id.clone();
            m.task_id = Some(task.task_id.clone());
            m.updated_at_ms = now_ms();
            state.session_store.upsert(&m)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            drop(m);
        }
        let origin = parent_meta.as_ref().map(|parent| {
            thread_origin_block(
                parent,
                req.source_entry_seq,
                source_quote.as_deref().unwrap_or(""),
            )
        });
        let initial = req
            .initial_prompt
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty());
        let prompt = match (origin, initial) {
            (Some(origin), Some(initial)) => Some(format!("{origin}\n\n{initial}")),
            (Some(origin), None) => Some(origin),
            (None, Some(initial)) => Some(initial.to_string()),
            (None, None) => None,
        };
        if let Some(prompt) = prompt {
            submit_initial_prompt(&state, &handle, &meta.session_id, &caller, prompt)
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
        }
    }

    Ok(Json(task_view(&state, &caller.id, &task)))
}

pub async fn list_task_threads(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
    Query(q): Query<TaskListQuery>,
) -> Result<Json<Vec<AgentTaskView>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if !agent.is_visible_to_principal(&caller) {
        return Err((StatusCode::FORBIDDEN, "agent is not visible".to_string()));
    }
    department_scope(&state, &agent_id, &caller.id)?;
    let rows = state
        .tasks
        .list_for_owner(&agent_id, &caller.id, q.include_recently_done)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        rows.iter()
            .filter(|r| visible_task(&state, &caller, r))
            .map(|r| task_view(&state, &caller.id, r))
            .collect(),
    ))
}

pub async fn patch_task_thread(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((agent_id, task_id)): AxumPath<(String, String)>,
    Json(req): Json<PatchTaskRequest>,
) -> Result<Json<AgentTaskView>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    department_scope(&state, &agent_id, &caller.id)?;
    let existing = state
        .tasks
        .get(&task_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "task not found".to_string()))?;
    if existing.agent_id != agent_id {
        return Err((StatusCode::NOT_FOUND, "task not found".to_string()));
    }
    if existing.owner_principal_id != caller.id || !visible_task(&state,&caller,&existing) {
        return Err((StatusCode::FORBIDDEN, "task belongs to another member".to_string()));
    }
    let updated = state
        .tasks
        .update(
            &task_id,
            req.status.as_deref(),
            req.pinned,
            req.last_read_seq,
            req.title.as_deref(),
        )
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "task not found".to_string()))?;
    Ok(Json(task_view(&state, &caller.id, &updated)))
}

pub async fn get_agent_work(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
) -> Result<Json<AgentWorkSnapshot>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    department_scope(&state, &agent.id, &caller.id)?;
    if !agent.is_visible_to_principal(&caller) {
        return Err((StatusCode::FORBIDDEN, "agent is not visible".to_string()));
    }
    let tasks = state
        .tasks
        .list_for_owner(&agent_id, &caller.id, true)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .iter()
        .filter(|r| visible_task(&state,&caller,r))
        .map(|r| task_view(&state, &caller.id, r))
        .collect();

    let mut subagents: Vec<SubagentRecord> = Vec::new();
    for entry in state.sessions.iter() {
        let meta = entry.value().meta.lock().clone();
        if meta.agent_id.as_deref() != Some(agent_id.as_str())
            || !state.can_read_session(&caller, &meta)
        {
            continue;
        }
        for record in entry.value().list_subagents() {
            if !subagents.iter().any(|s| s.subagent_id == record.subagent_id) {
                subagents.push(record);
            }
        }
    }
    subagents.sort_by_key(|s| s.started_at_ms);
    let async_tasks: Vec<AsyncBotTaskView> = state
        .bot_router
        .list_async_deliveries_for_agent(&agent_id)
        .into_iter()
        .filter(|t| t.caller_id.as_deref().is_none_or(|c| c == caller.id))
        .collect();
    let can_manage_agent = agent
        .effective_role_for(&caller)
        .is_some_and(|r| matches!(r, ea_protocol::BotAccessRole::Owner | ea_protocol::BotAccessRole::Manager));
    let routines = state
        .scheduler
        .list_for_agent(Some(&agent_id))
        .unwrap_or_default()
        .into_iter()
        .filter(|r| {
            can_manage_agent || r.created_by.as_deref() == Some(caller.id.as_str())
        })
        .collect();

    let queue = (agent.kind == ea_protocol::AgentKind::TeamBot)
        .then(|| state.team_bot_queues.snapshot(&state, &agent, &caller))
        .transpose()
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    Ok(Json(AgentWorkSnapshot {
        agent_id,
        tasks,
        subagents,
        async_tasks,
        routines,
        generated_at_ms: now_ms(),
        queue,
    }))
}



fn visible_team_bot(
    state: &GatewayState,
    headers: &HeaderMap,
    agent_id: &str,
) -> Result<(ea_protocol::AgentProfile, ea_protocol::PrincipalRecord), (StatusCode, String)> {
    if !state.is_authorized(headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let caller = resolve_caller_principal(state, headers)?;
    let agent = state.agent_store.get(agent_id)
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .filter(|agent| agent.kind == ea_protocol::AgentKind::TeamBot)
        .ok_or((StatusCode::NOT_FOUND, "Team Bot not found".into()))?;
    department_scope(&state, &agent.id, &caller.id)?;
    if !agent.is_visible_to_principal(&caller) {
        return Err((StatusCode::FORBIDDEN, "agent is not visible".into()));
    }
    Ok((agent, caller))
}

pub async fn get_team_bot_queue(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
) -> Result<Json<ea_protocol::TeamBotQueueSnapshot>, (StatusCode, String)> {
    let (agent, caller) = visible_team_bot(&state, &headers, &agent_id)?;
    state.team_bot_queues.snapshot(&state, &agent, &caller)
        .map(Json)
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

pub async fn cancel_team_bot_queue_item(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((agent_id, queue_id)): AxumPath<(String, String)>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let (agent, caller) = visible_team_bot(&state, &headers, &agent_id)?;
    state.team_bot_queues.cancel(&state, &agent, &caller, &queue_id)
        .map(|()| Json(serde_json::json!({ "cancelled": true })))
        .map_err(|status| (status, "Queued task could not be cancelled".into()))
}
