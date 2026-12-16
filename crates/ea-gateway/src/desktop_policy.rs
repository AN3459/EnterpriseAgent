use crate::{GatewayState, authz::signed};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use ea_policy::computer::*;
use ea_protocol::{SessionMeta, SystemRole, now_ms};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
pub const SCHEMA: &str = include_str!("desktop.sql");
pub fn revision(db: &Connection) -> Result<i64> {
    Ok(db.query_row(
        "SELECT coalesce(max(revision),0) FROM computer_policy_revisions",
        [],
        |r| r.get(0),
    )?)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub expected_revision: i64,
    pub operation: String,
    pub reason: String,
    pub rules: Vec<Rule>,
}
pub fn publish(db: &mut Connection, actor: &str, v: &Change) -> Result<i64> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let body = serde_json::to_string(&v.rules)?;
    if let Some((rev,rules,reason,parent))=tx.query_row("SELECT revision,rules,reason,parent FROM computer_policy_revisions WHERE actor=? AND operation=?",params![actor,v.operation],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?))).optional()?{
 ensure!(rules==body&&reason==v.reason&&parent==v.expected_revision,"operation_conflict");return Ok(rev)}
    ensure!(revision(&tx)? == v.expected_revision, "revision_conflict");
    ensure!(
        !v.reason.trim().is_empty() && !v.operation.is_empty() && (1..=64).contains(&v.rules.len()),
        "invalid_change"
    );
    tx.execute("INSERT INTO computer_policy_revisions(parent,actor,operation,reason,at_ms,rules) VALUES(?,?,?,?,?,?)",params![v.expected_revision,actor,v.operation,v.reason,now_ms(),body])?;
    let rev = tx.last_insert_rowid();
    let mut seen = std::collections::HashSet::new();
    for rule in &v.rules {
        ensure!(
            seen.insert((&rule.scope, &rule.target))
                && rule.max_steps <= 40
                && rule.scope.len() <= 256,
            "invalid_rule"
        );
        ensure!(
            rule.scope == "enterprise"
                || ["host:", "department:", "job:", "bot:", "project:", "task:"]
                    .iter()
                    .any(|p| rule.scope.starts_with(p) && rule.scope.len() > p.len()),
            "invalid_scope"
        );
        ea_computer::Intent {
            target: rule.target.clone(),
            op: "inspect".into(),
        }
        .validate("computer_observe")?;
        tx.execute("INSERT INTO computer_policy_bindings VALUES(?,?,?,?) ON CONFLICT(scope,target) DO UPDATE SET revision=excluded.revision,rule=excluded.rule",params![rule.scope,rule.target,rev,serde_json::to_string(rule)?])?;
    }
    tx.commit()?;
    Ok(rev)
}
pub fn resolve(
    db: &Connection,
    keys: &[String],
    target: &str,
    op: &str,
    authorized: bool,
    steps: u32,
) -> Result<Decision> {
    let mut rules = Vec::new();
    let mut versions = Vec::new();
    for key in keys {
        let row = db
            .query_row(
                "SELECT revision,rule FROM computer_policy_bindings WHERE scope=? AND target=?",
                params![key, target],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((rev, body)) = row {
            versions.push(rev);
            rules.push(serde_json::from_str::<Rule>(&body)?);
        }
    }
    let revision = blake3::hash(&serde_json::to_vec(&(&versions, &rules))?)
        .to_hex()
        .to_string();
    Ok(evaluate_computer_action(
        &Context {
            authorized,
            delegated: false,
            delegation_valid: false,
            now: now_ms(),
            steps,
            required: keys,
            rules: &rules,
            revision,
        },
        target,
        op,
    ))
}
pub(crate) fn decide(
    s: &GatewayState,
    m: &SessionMeta,
    host: &str,
    target: &str,
    op: &str,
    run: &str,
    steps: u32,
) -> Result<Decision> {
    let agent = m
        .agent_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("bot_required"))?;
    let dept = m
        .department_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("department_required"))?;
    let project = m
        .project_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("project_required"))?;
    let caller = m
        .caller_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("caller_required"))?;
    let person = s.agent_store.resolve_principal(caller);
    let role = s
        .agent_store
        .get(agent)?
        .and_then(|a| a.effective_role_for(&person));
    let job = s.departments.job_code_of(agent)?.unwrap_or_default();
    let auth = !job.is_empty()
        && m.mode == ea_protocol::AgentMode::Execute
        && role.is_some()
        && role != Some(ea_protocol::BotAccessRole::Viewer)
        && s.department_access(m, caller)
        && s.project_access(m, caller, !matches!(op, "read" | "inspect"));
    let mut keys = vec![
        "enterprise".to_string(),
        format!("host:{host}"),
        format!("department:{dept}"),
        format!("job:{dept}:{job}"),
        format!("bot:{agent}"),
        format!("project:{project}"),
    ];
    let mut db = s.executions.db.lock();
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let task = format!("task:{run}");
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM computer_policy_bindings WHERE scope=?)",
        [&task],
        |r| r.get::<_, bool>(0),
    )? {
        keys.push(task)
    }
    let d = resolve(&tx, &keys, target, op, auth, steps)?;
    tx.execute(
        "INSERT INTO computer_decisions(session_id,revision,decision,at_ms) VALUES(?,?,?,?)",
        params![
            m.session_id,
            d.effective_revision,
            serde_json::to_string(&d)?,
            now_ms()
        ],
    )?;
    tx.commit()?;
    Ok(d)
}
type Reply = Result<Json<Value>, (StatusCode, String)>;
pub(crate) fn admin(s: &GatewayState, h: &HeaderMap) -> Result<String, (StatusCode, String)> {
    let p = signed(s, h)?;
    if p.system_role != SystemRole::SystemAdmin {
        return Err((StatusCode::FORBIDDEN, "admin_required".into()));
    }
    Ok(p.id)
}
async fn list(State(s): State<Arc<GatewayState>>, h: HeaderMap) -> Reply {
    admin(&s, &h)?;
    let db = s.executions.db.lock();
    let read = || -> Result<Value> {
        let rows = db
            .prepare("SELECT rule FROM computer_policy_bindings ORDER BY target,scope")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(
            json!({"revision":revision(&db)?,"rules":rows.iter().map(|x|serde_json::from_str::<Value>(x)).collect::<Result<Vec<_>,_>>()?,"tools":ea_core::context::computer_definitions()}),
        )
    };
    read()
        .map(Json)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "policy_error".into()))
}
async fn save(State(s): State<Arc<GatewayState>>, h: HeaderMap, Json(v): Json<Change>) -> Reply {
    let actor = admin(&s, &h)?;
    let mut db = s.executions.db.lock();
    publish(&mut db, &actor, &v)
        .map(|r| Json(json!({"revision":r})))
        .map_err(|_| (StatusCode::CONFLICT, "refresh_policy".into()))
}
#[derive(Deserialize)]
struct Preview {
    session_id: String,
    host: String,
    target: String,
    op: String,
}
async fn preview(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Json(v): Json<Preview>,
) -> Reply {
    admin(&s, &h)?;
    let m = s
        .session_store
        .get(&v.session_id)
        .ok()
        .flatten()
        .ok_or((StatusCode::NOT_FOUND, "missing_session".into()))?;
    decide(&s, &m, &v.host, &v.target, &v.op, "", 0)
        .map(|d| Json(json!(d)))
        .map_err(|_| (StatusCode::FORBIDDEN, "scope_denied".into()))
}
pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/desktop/policy", get(list).post(save))
        .route("/api/desktop/preview", post(preview))
}
