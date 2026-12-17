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
    publish_as(db, actor, v, false)
}
fn publish_as(db: &mut Connection, actor: &str, v: &Change, restrict: bool) -> Result<i64> {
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
        ensure!(
            rule.actions.iter().all(|a| matches!(
                a.as_str(),
                "read"
                    | "inspect"
                    | "edit_copy"
                    | "export"
                    | "download"
                    | "upload"
                    | "send"
                    | "publish"
                    | "delete"
                    | "login"
                    | "mfa"
                    | "payment"
            )) && [rule.host.as_str(), &rule.resource, &rule.identity]
                .iter()
                .all(|x| !x.is_empty()
                    && x.len() <= 512
                    && x.trim() == *x
                    && !x.chars().any(char::is_control)),
            "invalid_rule"
        );
        if restrict {
            let old = tx
                .query_row(
                    "SELECT rule FROM computer_policy_bindings WHERE scope=? AND target=?",
                    params![rule.scope, rule.target],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            ensure!(
                old.and_then(|body| serde_json::from_str::<Rule>(&body).ok())
                    .is_some_and(|o| rule.restricts(&o)),
                "ceiling_exceeded"
            );
        }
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
    pinned: bool,
) -> Result<Decision> {
    let parent = crate::desktop_origin::authority(s, run, host, target, op)?;
    decide_inner(s, m, host, target, op, run, steps, pinned, parent)
}
pub(super) fn decide_inner(
    s: &GatewayState,
    m: &SessionMeta,
    host: &str,
    target: &str,
    op: &str,
    run: &str,
    steps: u32,
    pinned: bool,
    parent: Option<Decision>,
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
    let auth = s.departments.department_of(agent)?.as_deref() == Some(dept)
        && !job.is_empty()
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
    let browser = matches!(op, "read" | "download");
    let cfg = s.config.read().clone();
    let native = matches!(op, "inspect" | "edit_copy" | "export");
    let ready = ((browser && cfg.browser.enabled && cfg.browser.slots > 0)
        || (native && cfg.desktop.enabled && ea_computer::pilot::compiled()))
        && cfg.desktop.host_pool == host
        && crate::desktop_tools::registered(s, m, host)
        && !s.is_draining();
    let (live, _, _) =
        crate::tool_profiles::resolve_live_allowed_tools(s, Some(agent), Some(dept), Some(&job));
    let permits = |tool: &str| {
        live.as_ref()
            .is_some_and(|ids| ids.iter().any(|id| id == tool))
            && (!pinned
                || m.pinned_tool_ids
                    .as_ref()
                    .is_some_and(|ids| ids.iter().any(|id| id == tool)))
    };
    let tool_ok = if browser {
        permits("web_fetch") && (op != "download" || permits("shared_publish"))
    } else {
        permits("read_file") && (op != "export" || permits("shared_publish"))
    };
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
    let mut d = resolve(&tx, &keys, target, op, auth, steps)?;
    if let Some(origin) = parent {
        if origin.verdict == Verdict::Ask && d.verdict == Verdict::Allow {
            d.verdict = Verdict::Ask;
            d.reason_code = "delegated_confirmation";
        }
        d.effective_revision = blake3::hash(&serde_json::to_vec(&(
            &d.effective_revision,
            &origin.effective_revision,
        ))?)
        .to_hex()
        .to_string();
    }
    if (browser || native) && matches!(d.verdict, Verdict::Allow | Verdict::Ask) {
        let tool = match op {
            "inspect" => "computer_observe",
            "export" | "edit_copy" => "computer_act",
            _ => "browser_task",
        };
        let current_pin = !pinned || tx.query_row(
          "SELECT EXISTS(SELECT 1 FROM desktop_pins WHERE session_id=? AND revision=? AND instr(','||tools||',',','||?||',')>0)",
          params![m.session_id,revision(&tx)?,tool], |r|r.get::<_,bool>(0))?;
        let body: String = tx.query_row(
            "SELECT rule FROM computer_policy_bindings WHERE scope='enterprise' AND target=?",
            [target],
            |r| r.get(0),
        )?;
        let rule: Rule = serde_json::from_str(&body)?;
        let blocked = if !current_pin {
            Some("session_rebuild_required")
        } else if !tool_ok {
            Some("tool_scope_denied")
        } else if !ready {
            Some("device_unavailable")
        } else if native {
            (rule.resource != "com.enterpriseagent.fixture" || rule.identity != "fixture")
                .then_some("adapter_unavailable")
        } else if rule.identity != "anonymous"
            || !cfg
                .allowed_egress_hosts
                .iter()
                .any(|h| rule.resource == format!("https://{h}"))
        {
            Some("origin_unavailable")
        } else {
            None
        };
        if let Some(reason) = blocked {
            d.verdict = Verdict::Deny;
            d.reason_code = reason;
        }
    }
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
fn can_edit(s: &GatewayState, p: &ea_protocol::PrincipalRecord, scope: &str) -> bool {
    if p.system_role == SystemRole::SystemAdmin {
        return true;
    }
    if let Some(id) = scope.strip_prefix("bot:") {
        let Some(d) = s.departments.department_of(id).ok().flatten() else {
            return false;
        };
        return s.departments.is_department_admin(&d, p)
            || s.agent_store
                .get(id)
                .ok()
                .flatten()
                .and_then(|a| a.effective_role_for(p))
                .is_some_and(|r| {
                    matches!(
                        r,
                        ea_protocol::BotAccessRole::Owner | ea_protocol::BotAccessRole::Manager
                    )
                });
    }
    let dept = scope
        .strip_prefix("department:")
        .or_else(|| scope.strip_prefix("job:")?.split_once(':').map(|(d, _)| d));
    dept.is_some_and(|d| s.departments.is_department_admin(d, p))
}
async fn list(State(s): State<Arc<GatewayState>>, h: HeaderMap) -> Reply {
    let p = signed(&s, &h)?;
    let read = || -> Result<_> {
        let mut db = s.executions.db.lock();
        let tx = db.transaction()?;
        let rows = tx
            .prepare("SELECT rule FROM computer_policy_bindings ORDER BY target,scope")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok((revision(&tx)?, rows))
    };
    let (version, rows) =
        read().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "policy_error".into()))?;
    let mut rules = vec![];
    for body in rows {
        let rule: Rule = serde_json::from_str(&body)
            .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "policy_error".into()))?;
        if can_edit(&s, &p, &rule.scope) {
            rules.push(rule);
        }
    }
    let limited = p.system_role != SystemRole::SystemAdmin;
    if limited && rules.is_empty() {
        return Err((StatusCode::FORBIDDEN, "scope_denied".into()));
    }
    Ok(Json(
        json!({"revision":version,"restrict_only":limited,"rules":rules,"tools":ea_core::context::computer_definitions()}),
    ))
}
async fn save(State(s): State<Arc<GatewayState>>, h: HeaderMap, Json(v): Json<Change>) -> Reply {
    let p = signed(&s, &h)?;
    if v.rules.is_empty() || !v.rules.iter().all(|r| can_edit(&s, &p, &r.scope)) {
        return Err((StatusCode::FORBIDDEN, "scope_denied".into()));
    }
    let mut db = s.executions.db.lock();
    publish_as(&mut db, &p.id, &v, p.system_role!=SystemRole::SystemAdmin)
        .map(|r| Json(json!({"revision":r})))
        .map_err(|e|match e.to_string().as_str(){
            "ceiling_exceeded" => (StatusCode::FORBIDDEN,"ceiling_exceeded".into()),
            "operation_conflict"|"revision_conflict" => {
                let changed:Vec<_>=v.rules.iter().filter(|r|db.query_row(
                    "SELECT revision>? FROM computer_policy_bindings WHERE scope=? AND target=?",
                    params![v.expected_revision,r.scope,r.target],|row|row.get::<_,bool>(0)).unwrap_or(false))
                    .map(|r|json!({"scope":r.scope,"target":r.target})).collect();
                (StatusCode::CONFLICT,json!({"reason_code":"refresh_policy","revision":revision(&db).ok(),"changed":changed}).to_string())
            }
            _ => (StatusCode::BAD_REQUEST,"invalid_change".into())
        })
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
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
    let p = signed(&s, &h)?;
    let m = s
        .session_store
        .get(&v.session_id)
        .ok()
        .flatten()
        .ok_or((StatusCode::NOT_FOUND, "missing_session".into()))?;
    if !m
        .agent_id
        .as_ref()
        .is_some_and(|a| can_edit(&s, &p, &format!("bot:{a}")))
    {
        return Err((StatusCode::FORBIDDEN, "scope_denied".into()));
    }
    decide(&s, &m, &v.host, &v.target, &v.op, "", 0, true)
        .map(|d| Json(json!(d)))
        .map_err(|_| (StatusCode::FORBIDDEN, "scope_denied".into()))
}
pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/desktop/policy", get(list).post(save))
        .route("/api/desktop/preview", post(preview))
}
