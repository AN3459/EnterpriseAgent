//! Explicit handoff of a single attachment version. Recipients never receive
//! the source session, attachment path or authority to browse its directory.
use crate::{GatewayState, authz::signed};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use ea_protocol::now_ms;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

type Failure = (StatusCode, String);
fn hidden() -> Failure {
    (StatusCode::NOT_FOUND, "Artifact unavailable".into())
}

pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/sessions/{id}/artifacts", post(publish))
        .route(
            "/api/artifacts/{artifact}/versions/{version}",
            get(download).delete(revoke),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publish {
    attachment_id: String,
    recipient_id: String,
    expires_at_ms: i64,
    artifact_id: Option<String>,
    expected_version: Option<i64>,
}

async fn content(s: &GatewayState, sid: &str, aid: &str) -> Result<Vec<u8>, Failure> {
    let data = s.data_dir.clone();
    let sid = sid.to_owned();
    let aid = aid.to_owned();
    tokio::task::spawn_blocking(move || {
        let data = dunce::canonicalize(data).ok()?;
        let dir = ea_core::attachments::attachments_dir(&data, &sid);
        if dunce::canonicalize(&dir).ok()? != dir {
            return None;
        }
        let record = ea_core::attachments::read_index(&data, &sid)
            .into_iter()
            .find(|r| r.session_id == sid && r.attachment_id == aid)?;
        let target = dir.join(format!("{}_{}", aid.strip_prefix("att_")?, record.filename));
        if dunce::canonicalize(&target).ok()? != target
            || !target.is_file()
            || target.metadata().ok()?.len() != record.byte_size
            || record.byte_size > crate::attachments::MAX_FILE_BYTES as u64
        {
            return None;
        }
        std::fs::read(target).ok()
    })
    .await
    .map_err(|_| hidden())?
    .ok_or_else(hidden)
}

async fn publish(
    State(s): State<Arc<GatewayState>>,
    Path(sid): Path<String>,
    h: HeaderMap,
    Json(req): Json<Publish>,
) -> Result<Json<Value>, Failure> {
    let actor = signed(&s, &h)?;
    let meta = s
        .session_store
        .get(&sid)
        .ok()
        .flatten()
        .ok_or_else(hidden)?;
    if meta.caller_id.as_ref() != Some(&actor.id)
        || !s.can_read_session(&actor, &meta)
        || req.expires_at_ms <= now_ms()
        || req.artifact_id.is_some() != req.expected_version.is_some()
        || req.expected_version.is_some_and(|v| v < 1)
    {
        return Err(hidden());
    }
    let dept = meta.department_id.ok_or_else(hidden)?;
    let agent = meta.agent_id.ok_or_else(hidden)?;
    let bytes = content(&s, &sid, &req.attachment_id).await?;
    let digest = blake3::hash(&bytes).to_hex().to_string();
    if signed(&s, &h)?.id != actor.id {
        return Err(hidden());
    }
    let artifact = req
        .artifact_id
        .unwrap_or_else(|| format!("artifact_{}", uuid::Uuid::new_v4().simple()));
    let previous = req.expected_version.unwrap_or(0);
    let version = previous.checked_add(1).ok_or_else(hidden)?;
    let count=s.departments.database().execute("INSERT INTO department_artifacts
        (artifact_id,version,department_id,agent_id,owner_id,recipient_id,session_id,attachment_id,digest,expires_at_ms)
        SELECT ?1,?2,?3,?4,?5,?6,?7,?8,?9,?10
        FROM department_bots b JOIN departments d ON b.department_id=d.id
        JOIN department_members m ON m.department_id=d.id AND m.principal_id=?5 AND m.status='active'
        JOIN department_members r ON r.department_id=d.id AND r.principal_id=?6 AND r.status='active'
        WHERE d.id=?3 AND b.agent_id=?4 AND b.status='active' AND d.status='active'
        AND (NOT EXISTS(SELECT 1 FROM project_copies WHERE session_id=?7)
            OR EXISTS(SELECT 1 FROM authorized_project_handoffs WHERE session_id=?7 AND recipient_id=?6))
        AND ?11=coalesce((SELECT max(version) FROM department_artifacts WHERE artifact_id=?1),0)
        AND (?11=0 OR EXISTS(SELECT 1 FROM department_artifacts WHERE artifact_id=?1 AND version=?11
            AND owner_id=?5 AND recipient_id=?6 AND session_id=?7 AND revoked=0))",
        params![artifact,version,dept,agent,actor.id,req.recipient_id,sid,req.attachment_id,digest,req.expires_at_ms,previous]).map_err(|_|hidden())?;
    if count != 1 {
        return Err(hidden());
    }
    Ok(Json(
        json!({"artifact_id":artifact,"version":version,"digest":digest,"scope":"recipient","expires_at_ms":req.expires_at_ms}),
    ))
}

fn resolve(
    s: &GatewayState,
    actor: &str,
    id: &str,
    version: i64,
) -> Result<(String, String, String), Failure> {
    s.departments.database().query_row("SELECT a.session_id,a.attachment_id,a.digest FROM department_artifacts a
        JOIN sessions source ON source.session_id=a.session_id
        JOIN department_bots b ON b.department_id=a.department_id AND b.agent_id=a.agent_id AND b.status='active'
        JOIN departments d ON d.id=b.department_id AND d.status='active'
        JOIN department_members m ON m.department_id=d.id AND m.principal_id=a.owner_id AND m.status='active'
        JOIN department_members r ON r.department_id=d.id AND r.principal_id=a.recipient_id AND r.status='active'
        WHERE a.artifact_id=? AND a.version=? AND a.recipient_id=? AND a.expires_at_ms>? AND a.revoked=0
        AND (NOT EXISTS(SELECT 1 FROM project_copies WHERE session_id=a.session_id)
            OR EXISTS(SELECT 1 FROM authorized_project_handoffs WHERE session_id=a.session_id AND recipient_id=a.recipient_id))",
        params![id,version,actor,now_ms()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).map_err(|_|hidden())
}

async fn download(
    State(s): State<Arc<GatewayState>>,
    Path((id, v)): Path<(String, i64)>,
    h: HeaderMap,
) -> Result<Response, Failure> {
    let actor = signed(&s, &h)?;
    let reference = resolve(&s, &actor.id, &id, v)?;
    let bytes = content(&s, &reference.0, &reference.1).await?;
    if blake3::hash(&bytes).to_hex().as_str() != reference.2
        || resolve(&s, &signed(&s, &h)?.id, &id, v)? != reference
    {
        return Err(hidden());
    }
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream"),
            (header::CONTENT_DISPOSITION, "attachment"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

async fn revoke(
    State(s): State<Arc<GatewayState>>,
    Path((id, v)): Path<(String, i64)>,
    h: HeaderMap,
) -> Result<StatusCode, Failure> {
    let actor = signed(&s, &h)?;
    if s.departments.database().execute("UPDATE department_artifacts SET revoked=1 WHERE artifact_id=? AND version=? AND owner_id=? AND revoked=0",params![id,v,actor.id]).map_err(|_|hidden())?!=1 {return Err(hidden())}
    Ok(StatusCode::NO_CONTENT)
}
