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
        .route("/api/runs/{id}", get(status))
        .route("/api/runs/{id}/steps", get(steps))
        .route("/api/runs/{id}/cancel", post(cancel))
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
async fn status(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    authorized(&s, &h, &id)?;
    s.executions.db.lock().query_row(
 "SELECT state,revision,task_id,created_at_ms,updated_at_ms,result_json FROM task_runs WHERE run_id=?",[&id],
 |r|Ok(Json(json!({"run_id":id,"state":r.get::<_,String>(0)?,"revision":r.get::<_,i64>(1)?,
 "task_id":r.get::<_,Option<String>>(2)?,"created_at_ms":r.get::<_,i64>(3)?,"updated_at_ms":r.get::<_,i64>(4)?,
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
struct Cancel {
    expected_revision: i64,
}
async fn cancel(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<Cancel>,
) -> Result<StatusCode, StatusCode> {
    let (agent, queue) = authorized(&s, &h, &id)?;
    let updated=s.executions.db.lock().execute("UPDATE task_runs SET state='cancelled',revision=revision+1,updated_at_ms=? WHERE run_id=? AND revision=? AND state IN ('queued','running','waiting_approval')",params![now_ms(),id,req.expected_revision]).map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    if updated != 1 {
        return Err(StatusCode::CONFLICT);
    }
    s.team_bot_queues.cancel_run(&agent, &queue);
    Ok(StatusCode::NO_CONTENT)
}
