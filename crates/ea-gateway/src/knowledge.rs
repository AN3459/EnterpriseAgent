//! Knowledge is explicitly proposed and reviewed by two distinct employees.
//! Neither project membership nor a review decision is supplied by a model.
use crate::{GatewayState, authz::signed};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, put},
};
use ea_protocol::now_ms;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

type Failure = (StatusCode, String);
type Result<T> = std::result::Result<T, Failure>;
fn denied() -> Failure {
    (StatusCode::FORBIDDEN, "knowledge_denied".into())
}
fn conflict(_: rusqlite::Error) -> Failure {
    (StatusCode::CONFLICT, "knowledge_conflict".into())
}

pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/sessions/{sid}/knowledge", get(search).post(propose))
        .route("/api/sessions/{sid}/knowledge/reviews", get(pending))
        .route("/api/sessions/{sid}/knowledge/{entry}", put(decide))
}

struct Scope {
    dept: String,
    agent: String,
    kind: String,
    target: String,
    actor: String,
}
fn scope(s: &GatewayState, h: &HeaderMap, sid: &str) -> Result<Scope> {
    let caller = signed(s, h)?;
    let meta = s
        .session_store
        .get(sid)
        .map_err(|_| denied())?
        .ok_or_else(denied)?;
    if !s.can_read_session(&caller, &meta) || meta.caller_id.as_ref() != Some(&caller.id) {
        return Err(denied());
    }
    let agent = meta.agent_id.ok_or_else(denied)?;
    if !s
        .agent_store
        .get(&agent)
        .ok()
        .flatten()
        .is_some_and(|a| a.is_visible_to_principal(&caller))
    {
        return Err(denied());
    }
    let dept = meta.department_id.ok_or_else(denied)?;
    let (kind, target) = match meta.project_id {
        Some(id) => ("project", id),
        None => ("department", dept.clone()),
    };
    Ok(Scope {
        dept,
        agent,
        kind: kind.into(),
        target,
        actor: caller.id,
    })
}

fn authority(c: &Connection, x: &Scope, review: bool) -> Result<()> {
    let ok: bool = c
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM departments d
 JOIN department_members m ON m.department_id=d.id AND m.principal_id=?1 AND m.status='active'
 JOIN department_bots b ON b.department_id=d.id AND b.agent_id=?2 AND b.status='active'
 WHERE d.id=?3 AND d.status='active' AND
 ((?4='department' AND (?5=0 OR d.owner_principal_id=m.principal_id)) OR
 (?4='project' AND EXISTS(SELECT 1 FROM projects p
 JOIN project_members pm ON pm.project_id=p.id AND pm.principal_id=m.principal_id
 JOIN project_bots pb ON pb.project_id=p.id AND pb.agent_id=b.agent_id
 WHERE p.department_id=d.id AND p.status='active' AND p.id=?6
 AND (pm.role='owner' OR (?5=0 AND pm.role='editor'))))))",
            params![x.actor, x.agent, x.dept, x.kind, review, x.target],
            |r| r.get(0),
        )
        .map_err(conflict)?;
    if !ok {
        return Err(denied());
    }
    Ok(())
}

#[derive(Deserialize)]
struct Search {
    #[serde(default)]
    q: String,
}
async fn search(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(sid): Path<String>,
    Query(q): Query<Search>,
) -> Result<Json<Vec<Value>>> {
    let x = scope(&s, &h, &sid)?;
    s.memory_store
        .knowledge_for_session(&sid, &x.actor, &q.q)
        .map(Json)
        .map_err(|_| denied())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    topic: String,
    content: String,
    source_ref: String,
    valid_until: i64,
}
async fn propose(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(sid): Path<String>,
    Json(p): Json<Proposal>,
) -> Result<Json<Value>> {
    let x = scope(&s, &h, &sid)?;
    if p.topic.len() > 128
        || p.content.len() > 4096
        || p.source_ref.len() > 128
        || p.valid_until <= now_ms()
        || [&p.topic, &p.content, &p.source_ref]
            .iter()
            .any(|v| v.trim().is_empty() || ea_extensions::memory::contains_credential_pattern(v))
        || !p
            .source_ref
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b))
    {
        return Err(denied());
    }
    let mut c = s.departments.database();
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(conflict)?;
    authority(&tx, &x, false)?;
    let (version, previous): (i64, Option<String>) = tx
        .query_row(
            "SELECT coalesce(max(version),0)+1,max(CASE WHEN state='published' THEN id END)
 FROM knowledge_entries WHERE scope_kind=? AND scope_id=? AND agent_id=? AND topic=?",
            params![x.kind, x.target, x.agent, p.topic],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(conflict)?;
    let id = uuid::Uuid::new_v4().to_string();
    let digest = blake3::hash(
        &serde_json::to_vec(&(
            &x.kind,
            &x.target,
            &x.agent,
            &p.topic,
            &p.content,
            &p.source_ref,
            p.valid_until,
            version,
            &id,
        ))
        .map_err(|_| denied())?,
    )
    .to_hex()
    .to_string();
    tx.execute("INSERT INTO knowledge_entries(id,department_id,agent_id,scope_kind,scope_id,topic,content,source_ref,version,valid_until,proposer_id,state,supersedes,digest)
 VALUES(?,?,?,?,?,?,?,?,?,?,?,'pending',?,?)",params![id,x.dept,x.agent,x.kind,x.target,p.topic,p.content,p.source_ref,version,p.valid_until,x.actor,previous,digest]).map_err(conflict)?;
    tx.commit().map_err(conflict)?;
    Ok(Json(
        json!({"entry_id":id,"version":version,"digest":digest}),
    ))
}

async fn pending(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(sid): Path<String>,
) -> Result<Json<Vec<Value>>> {
    let x = scope(&s, &h, &sid)?;
    let c = s.departments.database();
    authority(&c, &x, true)?;
    let mut stmt=c.prepare("SELECT id,topic,content,source_ref,version,digest,valid_until,proposer_id,supersedes,state
 FROM knowledge_entries WHERE department_id=? AND agent_id=? AND scope_kind=? AND scope_id=?
 ORDER BY rowid DESC LIMIT 100").map_err(conflict)?;
    let rows=stmt.query_map(params![x.dept,x.agent,x.kind,x.target],|r|Ok(json!({
 "entry_id":r.get::<_,String>(0)?,"topic":r.get::<_,String>(1)?,"content":r.get::<_,String>(2)?,
 "source_ref":r.get::<_,String>(3)?,"version":r.get::<_,i64>(4)?,"digest":r.get::<_,String>(5)?,
 "valid_until":r.get::<_,i64>(6)?,"proposer_id":r.get::<_,String>(7)?,"supersedes":r.get::<_,Option<String>>(8)?,
 "state":r.get::<_,String>(9)?
 }))).map_err(conflict)?;
    Ok(Json(
        rows.collect::<rusqlite::Result<_>>().map_err(conflict)?,
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    action: String,
    digest: String,
}
async fn decide(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path((sid, id)): Path<(String, String)>,
    Json(req): Json<Decision>,
) -> Result<StatusCode> {
    let x = scope(&s, &h, &sid)?;
    let mut c = s.departments.database();
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(conflict)?;
    authority(&tx, &x, true)?;
    let (topic,prior,author,status,expiry):(String,Option<String>,String,String,i64)=tx.query_row(
 "SELECT topic,supersedes,proposer_id,state,valid_until FROM knowledge_entries WHERE id=? AND department_id=? AND agent_id=? AND scope_kind=? AND scope_id=? AND digest=?",
 params![id,x.dept,x.agent,x.kind,x.target,req.digest],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).map_err(|_|denied())?;
    match req.action.as_str() {
        "publish" if status == "pending" && author != x.actor && expiry > now_ms() => {
            let active:Option<String>=tx.query_row("SELECT id FROM knowledge_entries WHERE agent_id=? AND scope_kind=? AND scope_id=? AND topic=? AND state='published'",params![x.agent,x.kind,x.target,topic],|r|r.get(0)).optional().map_err(conflict)?;
            if active != prior {
                return Err((StatusCode::CONFLICT, "knowledge_conflict".into()));
            }
            tx.execute(
                "UPDATE knowledge_entries SET state='superseded' WHERE id=?",
                [prior],
            )
            .map_err(conflict)?;
            tx.execute(
                "UPDATE knowledge_entries SET state='published',reviewer_id=? WHERE id=?",
                params![x.actor, id],
            )
            .map_err(conflict)?;
        }
        "revoke" if matches!(status.as_str(), "published" | "pending") => {
            tx.execute(
                "UPDATE knowledge_entries SET state='revoked' WHERE id=?",
                [id],
            )
            .map_err(conflict)?;
        }
        _ => return Err(denied()),
    }
    tx.commit().map_err(conflict)?;
    Ok(StatusCode::NO_CONTENT)
}
