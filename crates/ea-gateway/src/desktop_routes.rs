use crate::{GatewayState, authz::signed, desktop_policy::admin};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use rusqlite::{TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
type Error = (StatusCode, String);
type Reply = Result<Json<Value>, Error>;
fn fail(_: rusqlite::Error) -> Error {
    (StatusCode::CONFLICT, "refresh_required".into())
}
pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/desktop/hosts", get(hosts))
        .route("/api/desktop/hosts/{id}/health", get(health))
        .route("/api/desktop/hosts/{id}/commands", post(host_command))
        .route("/api/desktop/queue", get(queue))
        .route("/api/desktop/reviews", get(pending_reviews))
        .route("/api/desktop/reviews/{id}", post(review_action))
        .route("/api/runs/{id}/desktop-events", get(events))
        .route("/api/sessions/{id}/desktop-events", get(history))
        .route("/api/runs/{id}/desktop-commands", post(run_command))
}
fn devices(s: &GatewayState, id: Option<String>) -> Reply {
    let cfg = s.config.read().clone();
    let db = s.executions.db.lock();
    let rows=db.prepare("SELECT host_id,state,last_seen_ms,revision,trust_domain,COALESCE((SELECT command FROM desktop_commands WHERE subject=h.host_id AND command IN ('drain','disable','end_maintenance') ORDER BY rowid DESC LIMIT 1) IN ('drain','disable'),0) FROM desktop_hosts h WHERE ?1 IS NULL OR host_id=?1 ORDER BY host_id").map_err(fail)?.query_map([id],|r|Ok(json!({"id":r.get::<_,String>(0)?,"state":r.get::<_,String>(1)?,"seen":r.get::<_,i64>(2)?,"revision":r.get::<_,i64>(3)?,"department":r.get::<_,String>(4)?,"maintenance":r.get::<_,bool>(5)?}))).map_err(fail)?.collect::<Result<Vec<_>,_>>().map_err(fail)?;
    let audit=db.prepare("SELECT revision,actor,at_ms,reason,rules FROM computer_policy_revisions ORDER BY revision DESC LIMIT 20")
        .map_err(fail)?.query_map([],|r|Ok(json!({"revision":r.get::<_,i64>(0)?,"actor":r.get::<_,String>(1)?,"at":r.get::<_,i64>(2)?,"reason":r.get::<_,String>(3)?,"rules":serde_json::from_str::<Value>(&r.get::<_,String>(4)?).unwrap_or(Value::Null)})))
        .map_err(fail)?.collect::<rusqlite::Result<Vec<_>>>().map_err(fail)?;
    let ready = cfg.desktop.enabled
        && rows.iter().any(|row| {
            row["id"] == cfg.desktop.host_pool
                && row["state"] == "ready"
                && row["seen"].as_i64().is_some_and(|seen| {
                    (0..8000).contains(&(ea_protocol::now_ms().saturating_sub(seen)))
                })
        });
    Ok(Json(
        json!({"hosts":rows,"browser":cfg.browser,"desktop":cfg.desktop,"native_ready":ready,
            "native_capable":ea_computer::pilot::compiled(),"audit":audit,"egress":cfg.allowed_egress_hosts}),
    ))
}
async fn hosts(State(s): State<Arc<GatewayState>>, h: HeaderMap) -> Reply {
    admin(&s, &h)?;
    devices(&s, None)
}
async fn health(State(s): State<Arc<GatewayState>>, h: HeaderMap, Path(id): Path<String>) -> Reply {
    admin(&s, &h)?;
    devices(&s, Some(id))
}
async fn queue(State(s): State<Arc<GatewayState>>, h: HeaderMap) -> Reply {
    admin(&s, &h)?;
    let db = s.executions.db.lock();
    let rows=db.prepare("SELECT host_pool,state,queued_ms,run_id FROM desktop_requests ORDER BY queued_ms DESC LIMIT 100").map_err(fail)?.query_map([],|r|Ok(json!({"host":r.get::<_,String>(0)?,"phase":r.get::<_,String>(1)?,"at":r.get::<_,i64>(2)?,"run":r.get::<_,String>(3)?}))).map_err(fail)?.collect::<Result<Vec<_>,_>>().map_err(fail)?;
    Ok(Json(json!(rows)))
}
fn access(s: &GatewayState, h: &HeaderMap, sid: &str) -> Result<String, Error> {
    let p = signed(s, h)?;
    let m = s
        .session_store
        .get(sid)
        .ok()
        .flatten()
        .filter(|m| m.caller_id.as_deref() == Some(&p.id) && s.can_read_session(&p, m));
    if m.is_none() {
        return Err((StatusCode::NOT_FOUND, "missing".into()));
    }
    Ok(p.id)
}
fn session(s: &GatewayState, run: &str) -> Result<String, Error> {
    s.executions
        .db
        .lock()
        .query_row(
            "SELECT session_id FROM task_runs WHERE run_id=?",
            [run],
            |r| r.get(0),
        )
        .map_err(|_| (StatusCode::NOT_FOUND, "missing".into()))
}
#[derive(Deserialize, Default)]
struct Cursor {
    after: Option<i64>,
}
fn read(s: &GatewayState, h: &HeaderMap, sid: &str, run: Option<String>, after: i64) -> Reply {
    let actor = access(s, h, sid)?;
    let db = s.executions.db.lock();
    let rows=db.prepare("SELECT event_id,run_id,event_seq,kind,at_ms,r.revision,r.state,CASE WHEN safe_payload IN ('browser_task','computer_act','computer_observe') THEN safe_payload END FROM desktop_events e JOIN task_runs r USING(run_id)
 WHERE r.session_id=?1 AND r.requester_id=?2 AND (?3 IS NULL OR run_id=?3) AND event_seq>?4 ORDER BY e.rowid DESC LIMIT 100").map_err(fail)?.query_map(params![sid,actor,run,after],|r|{
 let state:String=r.get(6)?;
 Ok(json!({"event_id":r.get::<_,String>(0)?,"run_id":r.get::<_,String>(1)?,"event_seq":r.get::<_,i64>(2)?,"phase":r.get::<_,String>(3)?,"tool":r.get::<_,Option<String>>(7)?,"at":r.get::<_,i64>(4)?,"revision":r.get::<_,i64>(5)?,"allowed_commands":if matches!(state.as_str(),"running"|"waiting_approval"){vec!["stop","handoff"]}else{vec![]}}))
 }).map_err(fail)?.collect::<Result<Vec<_>,_>>().map_err(fail)?;
    Ok(Json(json!(rows)))
}
async fn history(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Reply {
    read(&s, &h, &id, None, 0)
}
async fn events(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(cursor): Query<Cursor>,
) -> Reply {
    read(
        &s,
        &h,
        &session(&s, &id)?,
        Some(id),
        cursor.after.unwrap_or(0),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    operation: String,
    expected_revision: i64,
    reason: String,
    command: String,
    department: Option<String>,
}
fn apply(s: &GatewayState, actor: String, id: String, v: Command, host: bool) -> Reply {
    let mut db = s.executions.db.lock();
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(fail)?;
    let now = ea_protocol::now_ms();
    let conflict = || (StatusCode::CONFLICT, "refresh_required".to_string());
    if v.operation.is_empty()
        || v.reason.trim().is_empty()
        || v.reason.len() > 256
        || id.len() > 128
    {
        return Err(conflict());
    }
    let inserted = tx
        .execute(
            "INSERT OR IGNORE INTO desktop_commands VALUES(?,?,?,?,?,?)",
            params![actor, v.operation, id, v.command, v.reason, now],
        )
        .map_err(fail)?;
    if inserted == 0 {
        if !tx.query_row("SELECT EXISTS(SELECT 1 FROM desktop_commands WHERE actor=? AND operation=? AND subject=? AND command=? AND reason=?)",params![actor,v.operation,id,v.command,v.reason],|r|r.get::<_,bool>(0)).map_err(fail)?{return Err(conflict())}
    } else if host {
        if v.command == "register" && v.expected_revision == 0 {
            let dept = v
                .department
                .filter(|d| !d.is_empty())
                .ok_or_else(conflict)?;
            if !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            {
                return Err(conflict());
            }
            tx.execute("INSERT INTO desktop_hosts(host_id,trust_domain,registration_id,bridge_instance,console_generation,state,last_seen_ms) VALUES(?,?,?,'',0,'offline',0)",params![id,dept,uuid::Uuid::new_v4().to_string()]).map_err(fail)?;
        } else {
            let state = match v.command.as_str() {
                "drain" => "draining",
                "disable" => "offline",
                "end_maintenance" => {
                    let permitted=tx.query_row("SELECT EXISTS(SELECT 1 FROM desktop_hosts WHERE host_id=?1 AND state IN ('offline','draining') AND (SELECT command FROM desktop_commands WHERE subject=?1 AND command IN ('drain','disable','end_maintenance') AND rowid<last_insert_rowid() ORDER BY rowid DESC LIMIT 1) IN ('drain','disable') AND NOT EXISTS(SELECT 1 FROM desktop_leases WHERE host_id=?1) AND NOT EXISTS(SELECT 1 FROM desktop_actions WHERE host_id=?1 AND state IN ('unknown','dispatching')))",[&id],|r|r.get::<_,bool>(0)).map_err(fail)?;
                    if !permitted {
                        return Err(conflict());
                    }
                    "offline"
                }
                "isolate" => "quarantined",
                _ => return Err(conflict()),
            };
            if tx.execute("UPDATE desktop_hosts SET state=?,revision=revision+1 WHERE host_id=? AND revision=? AND state!='quarantined'",params![state,id,v.expected_revision]).map_err(fail)?!=1{return Err(conflict())}
            tx.execute("UPDATE desktop_requests SET state='cancelled' WHERE host_pool=? AND state IN ('queued','reserving','active')",[&id]).map_err(fail)?;
        }
    } else {
        if !matches!(v.command.as_str(), "stop" | "handoff") {
            return Err(conflict());
        }
        if tx.execute("UPDATE task_runs SET state='needs_review',revision=revision+1,updated_at_ms=? WHERE run_id=? AND revision=? AND requester_id=? AND state IN ('running','waiting_approval') AND EXISTS(SELECT 1 FROM desktop_events WHERE run_id=? )",params![now,id,v.expected_revision,actor,id]).map_err(fail)?!=1{return Err(conflict())}
        tx.execute("INSERT INTO desktop_events SELECT ?1,?2,coalesce(max(event_seq),0)+1,NULL,'interrupted',?3,'',?4 FROM desktop_events WHERE run_id=?2",params![uuid::Uuid::new_v4().to_string(),id,v.command,now]).map_err(fail)?;
    }
    // Cancel only this live turn, before releasing the business lane to another claimant.
    if !host && inserted == 1 {
        let sid: String = tx
            .query_row(
                "SELECT session_id FROM task_runs WHERE run_id=?",
                [&id],
                |r| r.get(0),
            )
            .map_err(fail)?;
        if let Some(handle) = s.sessions.get(&sid) {
            handle.shutdown();
        }
    }
    tx.commit().map_err(fail)?;
    Ok(Json(json!({"ok":true})))
}
async fn host_command(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(v): Json<Command>,
) -> Reply {
    apply(&s, admin(&s, &h)?, id, v, true)
}
async fn run_command(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(v): Json<Command>,
) -> Reply {
    apply(&s, access(&s, &h, &session(&s, &id)?)?, id, v, false)
}

async fn pending_reviews(State(s): State<Arc<GatewayState>>, h: HeaderMap) -> Reply {
    admin(&s, &h)?;
    let db = s.executions.db.lock();
    let mut stmt=db.prepare("SELECT action_id,host_id,run_id,updated_ms FROM desktop_actions WHERE state='unknown'
 UNION ALL SELECT 'browser-'||b.effect,'browser',b.run_id,t.updated_at_ms FROM browser_steps b JOIN task_runs t USING(run_id)
 WHERE b.state IN ('started','unknown') AND t.state IN ('needs_review','failed','interrupted','budget_exceeded','cancelled')
 ORDER BY updated_ms,action_id LIMIT 100").map_err(fail)?;
    let rows=stmt.query_map([],|r|Ok(json!({"action_id":r.get::<_,String>(0)?,"host_id":r.get::<_,String>(1)?,"run_id":r.get::<_,String>(2)?,"updated_ms":r.get::<_,i64>(3)?}))).map_err(fail)?.collect::<rusqlite::Result<Vec<_>>>().map_err(fail)?;
    Ok(Json(json!(rows)))
}
async fn review_action(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(v): Json<crate::desktop_scheduler::Review>,
) -> Reply {
    let p = admin(&s, &h)?;
    crate::desktop_scheduler::review(
        &mut s.executions.db.lock(),
        &p,
        &id,
        &v,
        ea_protocol::now_ms(),
    )
    .map_err(|_| (StatusCode::CONFLICT, "review_conflict".into()))?;
    Ok(Json(json!({"status":"reviewed"})))
}
