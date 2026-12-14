use crate::{GatewayState, authz::signed};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use ea_protocol::now_ms;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/sessions/{id}/runs", get(session_runs))
        .route("/api/runs/{id}", get(status))
        .route("/api/runs/{id}/steps", get(steps))
        .route("/api/runs/{id}/approvals", get(approvals))
        .route("/api/runs/{id}/cancel", post(cancel))
        .route("/api/runs/{id}/resume", post(resume))
}
fn authorized(s: &GatewayState, h: &HeaderMap, id: &str) -> Result<(String, String), StatusCode> {
    let actor = signed(s, h).map_err(|e| e.0)?;
    let (sid,agent,queue):(String,String,String)=s.executions.db.lock().query_row(
 "SELECT r.session_id,r.agent_id,q.queue_id FROM task_runs r JOIN queue_entries q ON r.run_id=q.run_id
 WHERE r.run_id=? AND r.requester_id=?",params![id,actor.id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|_|StatusCode::NOT_FOUND)?;
    let meta = s
        .session_store
        .get(&sid)
        .ok()
        .flatten()
        .ok_or(StatusCode::NOT_FOUND)?;
    if !s.can_read_session(&actor, &meta) {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok((agent, queue))
}

async fn approvals(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Vec<Value>>, StatusCode> {
    authorized(&s, &h, &id)?;
    let sid: String = s
        .executions
        .db
        .lock()
        .query_row("SELECT session_id FROM task_runs WHERE run_id=?", [&id], |r| r.get(0))
        .map_err(|_| StatusCode::NOT_FOUND)?;
    let meta = s
        .session_store
        .get(&sid)
        .ok()
        .flatten()
        .ok_or(StatusCode::NOT_FOUND)?;
    let agent = meta
        .agent_id
        .as_deref()
        .and_then(|aid| s.agent_store.get(aid).ok().flatten())
        .ok_or(StatusCode::NOT_FOUND)?;
    s.executions
        .list_approvals(&id, &agent, &meta)
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
async fn status(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    authorized(&s, &h, &id)?;
    s.executions.db.lock().query_row(
 "SELECT state,revision,task_id,created_at_ms,updated_at_ms,result_json,l.parent_run_id,l.kind FROM task_runs LEFT JOIN run_links l USING(run_id) WHERE task_runs.run_id=?",[&id],
 |r|Ok(Json(json!({"run_id":id,"state":r.get::<_,String>(0)?,"revision":r.get::<_,i64>(1)?,
 "task_id":r.get::<_,Option<String>>(2)?,"created_at_ms":r.get::<_,i64>(3)?,"updated_at_ms":r.get::<_,i64>(4)?,
 "parent_run_id":r.get::<_,Option<String>>(6)?,"link":r.get::<_,Option<String>>(7)?,
 "result":r.get::<_,Option<String>>(5)?.and_then(|v|serde_json::from_str::<Value>(&v).ok())})))).map_err(|_|StatusCode::NOT_FOUND)
}
async fn steps(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Vec<Value>>, StatusCode> {
    authorized(&s, &h, &id)?;
    let db = s.executions.db.lock();
    let mut stmt = db
        .prepare(
            "SELECT revision,state,recorded_at_ms FROM run_steps WHERE run_id=? ORDER BY revision",
        )
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let rows=stmt.query_map([id],|r|Ok(json!({"revision":r.get::<_,i64>(0)?,"state":r.get::<_,String>(1)?,"at_ms":r.get::<_,i64>(2)?}))).map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    rows.collect::<rusqlite::Result<_>>()
        .map(Json)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
#[derive(Deserialize)]
struct Command {
    expected_revision: i64,
    request_key: Option<String>,
}

fn apply(s: &GatewayState, id: &str, req: &Command, operation: &str) -> Result<bool, StatusCode> {
    let key = req.request_key.as_deref();
    if key.is_some_and(|v| v.trim().is_empty() || v.len() > 256)
        || (operation == "resume" && key.is_none())
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let internal = |_: rusqlite::Error| StatusCode::INTERNAL_SERVER_ERROR;
    let mut db = s.executions.db.lock();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(internal)?;
    let now = now_ms();
    if let Some(key) = key {
        let inserted=tx.execute("INSERT INTO run_commands VALUES(?,?,?,?,?) ON CONFLICT(run_id,request_key) DO NOTHING",
            params![id,key,operation,req.expected_revision,now]).map_err(internal)?;
        if inserted == 0 {
            let same:bool=tx.query_row("SELECT operation=? AND expected_revision=? FROM run_commands WHERE run_id=? AND request_key=?",
                params![operation,req.expected_revision,id,key],|r|r.get(0)).map_err(internal)?;
            return if same {
                Ok(false)
            } else {
                Err(StatusCode::CONFLICT)
            };
        }
    }
    let sql=match operation {
        "cancel"=>"UPDATE task_runs SET state='cancelled',revision=revision+1,updated_at_ms=?1
                   WHERE run_id=?2 AND revision=?3 AND state IN ('queued','running','waiting_approval')",
        "resume"=>"UPDATE task_runs SET state='queued',revision=revision+1,updated_at_ms=?1,deadline=?1+3600000
                   WHERE run_id=?2 AND revision=?3 AND state='needs_review' AND source='human'
                   AND EXISTS(SELECT 1 FROM queue_entries WHERE run_id=?2 AND lease_epoch=0 AND lease_owner IS NULL)
                   AND NOT EXISTS(SELECT 1 FROM run_steps WHERE run_id=?2 AND state='running')
                   AND NOT EXISTS(SELECT 1 FROM run_links WHERE run_id=?2 AND kind!='fallback')",
        _=>return Err(StatusCode::BAD_REQUEST)
    };
    if tx
        .execute(sql, params![now, id, req.expected_revision])
        .map_err(internal)?
        != 1
    {
        return Err(StatusCode::CONFLICT);
    }
    tx.commit().map_err(internal)?;
    Ok(true)
}

async fn cancel(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<Command>,
) -> Result<StatusCode, StatusCode> {
    let (agent, queue) = authorized(&s, &h, &id)?;
    let sid: Option<String> = s
        .executions
        .db
        .lock()
        .query_row("SELECT session_id FROM task_runs WHERE run_id=?", [&id], |r| r.get(0))
        .ok();
    if apply(&s, &id, &req, "cancel")? {
        s.team_bot_queues.cancel_run(&agent, &queue);
        if let Some(sid) = sid {
            s.clear_session_hub_if_stopped(&sid, true);
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn resume(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<Command>,
) -> Result<StatusCode, StatusCode> {
    let (_, queue) = authorized(&s, &h, &id)?;
    if apply(&s, &id, &req, "resume")? {
        tokio::spawn(async move {
            s.replay_queued(&queue).await;
        });
    }
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
struct HistoryPage {
    before: Option<String>,
}

// Return IDs and state only. Evidence and steps require a fresh run-level
// authorization check, even for a viewer who has already paged through history.
async fn session_runs(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(sid): Path<String>,
    axum::extract::Query(page): axum::extract::Query<HistoryPage>,
) -> Result<Json<Vec<Value>>, StatusCode> {
    let actor = signed(&s, &h).map_err(|e| e.0)?;
    let meta = s
        .session_store
        .get(&sid)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .filter(|meta| {
            meta.department_id.is_some()
                && meta.caller_id.as_ref() == Some(&actor.id)
                && s.can_read_session(&actor, meta)
        })
        .ok_or(StatusCode::NOT_FOUND)?;
    let db = s.executions.db.lock();
    let internal = |_: rusqlite::Error| StatusCode::INTERNAL_SERVER_ERROR;
    let mut query = db
        .prepare(
            "SELECT r.run_id,r.state,r.revision,r.source,r.created_at_ms,r.updated_at_ms,
        r.task_id,l.parent_run_id,l.kind
        FROM task_runs r JOIN queue_entries q USING(run_id) LEFT JOIN run_links l USING(run_id)
        WHERE r.session_id=? AND r.requester_id=? AND r.department_id=? AND r.agent_id=?
        AND r.project_id IS ? AND (?6 IS NULL OR q.enqueue_seq<(
            SELECT prev.enqueue_seq FROM queue_entries prev JOIN task_runs p USING(run_id)
            WHERE p.run_id=?6 AND p.session_id=?1 AND p.requester_id=?2
            AND p.department_id=?3 AND p.agent_id=?4 AND p.project_id IS ?5))
        ORDER BY q.enqueue_seq DESC LIMIT 50",
        )
        .map_err(internal)?;
    let rows=query.query_map(params![sid,actor.id,meta.department_id,meta.agent_id,meta.project_id,page.before],|r|
        Ok(json!({
            "run_id":r.get::<_,String>(0)?, "state":r.get::<_,String>(1)?, "revision":r.get::<_,i64>(2)?,
            "source":r.get::<_,String>(3)?, "created_at_ms":r.get::<_,i64>(4)?, "updated_at_ms":r.get::<_,i64>(5)?,
            "task_id":r.get::<_,Option<String>>(6)?, "parent_run_id":r.get::<_,Option<String>>(7)?,
            "link":r.get::<_,Option<String>>(8)?
        }))).map_err(internal)?;
    rows.collect::<rusqlite::Result<_>>()
        .map(Json)
        .map_err(internal)
}
