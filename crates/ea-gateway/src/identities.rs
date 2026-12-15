//! A service identity is bound to a department, never to the current Leader.
//! Raw arguments and authentication material are not persisted in the decision log.
use crate::{
    GatewayState,
    authz::{self, signed},
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use ea_protocol::{ExecutionContext, PrincipalRecord, SystemRole, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use uuid::Uuid;
type Failure = (StatusCode, String);
type Result<T> = std::result::Result<T, Failure>;
fn denied() -> Failure {
    (StatusCode::FORBIDDEN, "connector_denied".into())
}
fn storage(_: rusqlite::Error) -> Failure {
    (StatusCode::CONFLICT, "connector_conflict".into())
}
fn key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|v| v.is_ascii_alphanumeric() || b"._-:".contains(&v))
}
struct ActiveService {
    identity: String,
    server: String,
    revision: i64,
    client: Arc<ea_mcp::department::DepartmentHttp>,
}

struct GitBinding {
    revision: i64,
    endpoint: String,
    token: String,
    expiry: i64,
}

pub struct Identities(
    Mutex<Connection>,
    dashmap::DashMap<String, ActiveService>,
    dashmap::DashMap<String, GitBinding>,
);
impl Identities {
    pub(crate) fn open(path: &std::path::Path) -> anyhow::Result<Self> {
        let mut c = xai_sqlite_journal::JournalMode::for_db_path(path).open(path)?;
        c.pragma_update(None, "foreign_keys", true)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(include_str!("identities.sql"))?;
        tx.commit()?;
        Ok(Self(Mutex::new(c), Default::default(), Default::default()))
    }
}

pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route(
            "/api/departments/{id}/identities",
            get(identities).post(create_identity),
        )
        .route(
            "/api/departments/{id}/identities/{iid}",
            axum::routing::delete(disable_identity),
        )
        .route(
            "/api/departments/{id}/connectors",
            get(connectors).post(bind),
        )
        .route(
            "/api/departments/{id}/connectors/{cid}/test",
            axum::routing::post(test_connector),
        )
        .route(
            "/api/departments/{id}/connectors/{cid}/grants",
            get(grants).post(grant),
        )
        .route(
            "/api/departments/{id}/connectors/{cid}/grants/{gid}",
            axum::routing::delete(revoke),
        )
        .route(
            "/api/departments/{id}/delegations",
            get(delegations).post(create_delegation),
        )
        .route(
            "/api/departments/{id}/delegations/{did}",
            axum::routing::delete(revoke_delegation),
        )
}
fn require_it(state: &GatewayState, h: &HeaderMap) -> Result<()> {
    if signed(state, h)?.system_role != SystemRole::SystemAdmin {
        return Err(denied());
    }
    Ok(())
}
fn manager(c: &Connection, actor: &PrincipalRecord, dept: &str) -> Result<()> {
    if !authz::manages(c, actor, dept).map_err(storage)? {
        return Err(denied());
    }
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewIdentity {
    provider: String,
    external_ref: String,
    display_label: String,
    #[serde(default)]
    default_mailbox: bool,
}
async fn create_identity(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<NewIdentity>,
) -> Result<Json<Value>> {
    require_it(&s, &h)?;
    if !key(&req.provider)
        || !key(&req.external_ref)
        || req.display_label.trim().is_empty()
        || req.display_label.len() > 128
        || ea_extensions::memory::contains_credential_pattern(&req.display_label)
    {
        return Err(denied());
    }
    let identity = format!("identity_{}", Uuid::new_v4().simple());
    s.identities.0.lock().execute("INSERT INTO service_identities(identity_id,department_id,provider,external_ref,display_label,default_mailbox) VALUES(?,?,?,?,?,?)",
        params![identity,id,req.provider,req.external_ref,req.display_label,req.default_mailbox]).map_err(storage)?;
    Ok(Json(json!({"identity_id":identity})))
}
async fn disable_identity(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path((dept, identity)): Path<(String, String)>,
) -> Result<StatusCode> {
    require_it(&s, &h)?;
    let mut conn = s.identities.0.lock();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    if tx.execute("UPDATE service_identities SET status='disabled',revision=revision+1 WHERE identity_id=? AND department_id=? AND status='active'",params![identity,dept]).map_err(storage)? != 1 { return Err(denied()); }
    tx.execute("UPDATE department_connectors SET status='disabled',revision=revision+1 WHERE identity_id=? AND status='active'",[&identity]).map_err(storage)?;
    tx.execute("UPDATE connector_grants SET status='revoked',revision=revision+1 WHERE status='active' AND connector_id IN (SELECT connector_id FROM department_connectors WHERE identity_id=?)",[&identity]).map_err(storage)?;
    tx.commit().map_err(storage)?;
    s.identities
        .1
        .retain(|_, service| service.identity != identity);
    Ok(StatusCode::NO_CONTENT)
}

async fn identities(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Vec<Value>>> {
    let actor = signed(&s, &h)?;
    let c = s.identities.0.lock();
    manager(&c, &actor, &id)?;
    let mut stmt=c.prepare("SELECT identity_id,provider,external_ref,display_label,default_mailbox,status,revision FROM service_identities WHERE department_id=? ORDER BY identity_id").map_err(storage)?;
    let rows=stmt.query_map([id],|r|Ok(json!({
        "identity_id":r.get::<_,String>(0)?,
        "provider":r.get::<_,String>(1)?,
        "external_ref":r.get::<_,String>(2)?,
        "display_label":r.get::<_,String>(3)?,
        "default_mailbox":r.get::<_,i64>(4)? != 0,
        "status":r.get::<_,String>(5)?,
        "revision":r.get::<_,i64>(6)?
    }))).map_err(storage)?;
    Ok(Json(
        rows.collect::<rusqlite::Result<_>>().map_err(storage)?,
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ceiling {
    action: String,
    resource: String,
    may_write: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bind {
    identity_id: String,
    mcp_server_id: String,
    ceiling: Vec<Ceiling>,
}
async fn bind(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<Bind>,
) -> Result<Json<Value>> {
    require_it(&s, &h)?;
    if req.ceiling.is_empty() || req.ceiling.len() > 64 {
        return Err(denied());
    }
    let mut c = s.identities.0.lock();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    let cid = format!("connector_{}", Uuid::new_v4().simple());
    if tx.execute("INSERT INTO department_connectors(connector_id,department_id,identity_id,mcp_server_id)
        SELECT ?1,?2,i.identity_id,s.id FROM service_identities i JOIN mcp_servers s ON s.owner_kind='department' AND s.owner_id=i.department_id
        AND s.account_identity=i.external_ref AND s.preset_id=i.provider
        WHERE i.department_id=?2 AND i.identity_id=?3 AND s.id=?4 AND s.enabled=1 AND i.status='active'",
        params![cid,id,req.identity_id,req.mcp_server_id]).map_err(storage)?!=1{return Err(denied())}
    for cap in req.ceiling {
        let repo = cap.action == "git_push"
            && cap.resource.split_once('/').is_some_and(|(owner, name)| {
                [owner, name]
                    .iter()
                    .all(|part| key(part) && !matches!(*part, "." | ".."))
            });
        if !key(&cap.action) || !(key(&cap.resource) || repo) {
            return Err(denied());
        }
        tx.execute(
            "INSERT INTO connector_ceiling VALUES(?,?,?,?)",
            params![cid, cap.action, cap.resource, cap.may_write],
        )
        .map_err(storage)?;
    }
    tx.commit().map_err(storage)?;
    Ok(Json(json!({"connector_id":cid})))
}
async fn connectors(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Vec<Value>>> {
    let actor = signed(&s, &h)?;
    let c = s.identities.0.lock();
    manager(&c, &actor, &id)?;
    let mut stmt=c.prepare("SELECT connector_id,identity_id,mcp_server_id,status,revision FROM department_connectors WHERE department_id=? ORDER BY connector_id").map_err(storage)?;
    let base_rows: Vec<(String, String, String, String, i64)> = stmt
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)?;
    drop(stmt);
    let mut out = Vec::with_capacity(base_rows.len());
    for (cid, iid, mcp_id, status, revision) in base_rows {
        let mut cap_stmt = c
            .prepare("SELECT action, resource_scope, may_write FROM connector_ceiling WHERE connector_id=? ORDER BY action, resource_scope")
            .map_err(storage)?;
        let ceilings: Vec<Value> = cap_stmt
            .query_map([&cid], |r| {
                Ok(json!({
                    "action": r.get::<_, String>(0)?,
                    "resource_scope": r.get::<_, String>(1)?,
                    "may_write": r.get::<_, i64>(2)? != 0,
                }))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage)?;
        let runtime_connected = s.identities.1.contains_key(&cid);
        out.push(json!({
            "connector_id": cid,
            "identity_id": iid,
            "mcp_server_id": mcp_id,
            "status": status,
            "revision": revision,
            "runtime_connected": runtime_connected,
            "ceilings": ceilings,
        }));
    }
    Ok(Json(out))
}

async fn test_connector(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path((dept, cid)): Path<(String, String)>,
) -> Result<Json<Value>> {
    let actor = signed(&s, &h)?;
    let (status, identity_id, mcp_server_id, ceiling_count) = {
        let c = s.identities.0.lock();
        manager(&c, &actor, &dept)?;
        let (st, iid, mcp_id): (String, String, String) = c
            .query_row(
                "SELECT status, identity_id, mcp_server_id FROM department_connectors WHERE department_id=?1 AND connector_id=?2",
                params![dept, cid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(|_| denied())?;
        let count: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM connector_ceiling WHERE connector_id=?1",
                [&cid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        (st, iid, mcp_id, count)
    };
    let active_service = s.identities.1.get(&cid);
    let runtime_connected = active_service.is_some();
    let revision = active_service.map(|a| a.revision);
    Ok(Json(json!({
        "connector_id": cid,
        "department_id": dept,
        "identity_id": identity_id,
        "mcp_server_id": mcp_server_id,
        "status": status,
        "runtime_connected": runtime_connected,
        "active_revision": revision,
        "ceiling_count": ceiling_count,
        "ok": status == "active",
    })))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    agent_id: String,
    action: String,
    resource: String,
    expires_at_ms: i64,
    #[serde(default)]
    leader_only: bool,
}
async fn grant(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path((dept, cid)): Path<(String, String)>,
    Json(req): Json<Grant>,
) -> Result<Json<Value>> {
    let actor = signed(&s, &h)?;
    let mut c = s.identities.0.lock();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    manager(&tx, &actor, &dept)?;
    if req.expires_at_ms <= now_ms() {
        return Err(denied());
    }
    let gid = format!("grant_{}", Uuid::new_v4().simple());
    let changed=tx.execute("INSERT INTO connector_grants(grant_id,connector_id,agent_id,action,resource_scope,approval_policy,expires_at_ms,leader_only)
        SELECT ?1,k.connector_id,b.agent_id,cap.action,cap.resource_scope,CASE WHEN cap.may_write THEN 'required' ELSE 'read_only' END,?2,?3
        FROM department_connectors k JOIN connector_ceiling cap ON cap.connector_id=k.connector_id
        JOIN department_bots b ON b.department_id=k.department_id AND b.status='active'
        JOIN departments d ON d.id=k.department_id
        WHERE k.department_id=?4 AND k.connector_id=?5 AND k.status='active' AND cap.action=?6 AND cap.resource_scope=?7
        AND b.agent_id=?8 AND (?3=0 OR d.leader_agent_id=b.agent_id)",
        params![gid,req.expires_at_ms,req.leader_only,dept,cid,req.action,req.resource,req.agent_id]).map_err(storage)?;
    if changed != 1 {
        return Err(denied());
    }
    tx.commit().map_err(storage)?;
    Ok(Json(json!({"grant_id":gid})))
}
async fn grants(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path((dept, cid)): Path<(String, String)>,
) -> Result<Json<Vec<Value>>> {
    let actor = signed(&s, &h)?;
    let c = s.identities.0.lock();
    manager(&c, &actor, &dept)?;
    let mut stmt=c.prepare("SELECT g.grant_id,g.agent_id,g.action,g.resource_scope,g.expires_at_ms,g.status,g.approval_policy,g.revision,g.leader_only
        FROM connector_grants g JOIN department_connectors k ON k.connector_id=g.connector_id
        WHERE k.department_id=? AND k.connector_id=? ORDER BY g.grant_id").map_err(storage)?;
    let rows=stmt.query_map(params![dept,cid],|r|Ok(json!({"grant_id":r.get::<_,String>(0)?,"agent_id":r.get::<_,String>(1)?,
        "action":r.get::<_,String>(2)?,"resource":r.get::<_,String>(3)?,"expires_at_ms":r.get::<_,i64>(4)?,"status":r.get::<_,String>(5)?,
        "approval_policy":r.get::<_,String>(6)?,"revision":r.get::<_,i64>(7)?,"leader_only":r.get::<_,i64>(8)? != 0}))).map_err(storage)?;
    Ok(Json(
        rows.collect::<rusqlite::Result<_>>().map_err(storage)?,
    ))
}
async fn revoke(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path((dept, cid, gid)): Path<(String, String, String)>,
) -> Result<StatusCode> {
    let actor = signed(&s, &h)?;
    let mut c = s.identities.0.lock();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    manager(&tx, &actor, &dept)?;
    if tx.execute("UPDATE connector_grants SET status='revoked',revision=revision+1 WHERE grant_id=?1 AND connector_id=?2 AND status='active'
        AND EXISTS(SELECT 1 FROM department_connectors WHERE connector_id=?2 AND department_id=?3)",params![gid,cid,dept]).map_err(storage)?!=1{return Err(denied())}
    tx.commit().map_err(storage)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewDelegation {
    grant_id: String,
    principal_id: String,
    task_id: String,
    trigger_source: String,
    expires_at_ms: i64,
}

async fn delegations(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(dept): Path<String>,
) -> Result<Json<Vec<Value>>> {
    let actor = signed(&s, &h)?;
    let c = s.identities.0.lock();
    manager(&c, &actor, &dept)?;
    let mut stmt = c
        .prepare(
            "SELECT x.delegation_id, x.grant_id, x.principal_id, x.approver_id, x.task_id, x.trigger_source, x.expires_at_ms, x.status, x.revision
             FROM delegation_grants x
             JOIN connector_grants g ON g.grant_id=x.grant_id
             JOIN department_connectors k ON k.connector_id=g.connector_id
             WHERE k.department_id=?1
             ORDER BY x.delegation_id",
        )
        .map_err(storage)?;
    let rows = stmt
        .query_map([dept], |r| {
            Ok(json!({
                "delegation_id": r.get::<_, String>(0)?,
                "grant_id": r.get::<_, String>(1)?,
                "principal_id": r.get::<_, String>(2)?,
                "approver_id": r.get::<_, String>(3)?,
                "task_id": r.get::<_, String>(4)?,
                "trigger_source": r.get::<_, String>(5)?,
                "expires_at_ms": r.get::<_, i64>(6)?,
                "status": r.get::<_, String>(7)?,
                "revision": r.get::<_, i64>(8)?,
            }))
        })
        .map_err(storage)?;
    Ok(Json(rows.collect::<rusqlite::Result<_>>().map_err(storage)?))
}

async fn create_delegation(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(dept): Path<String>,
    Json(req): Json<NewDelegation>,
) -> Result<Json<Value>> {
    let actor = signed(&s, &h)?;
    if req.expires_at_ms <= now_ms()
        || !matches!(req.trigger_source.as_str(), "routine" | "delegation")
        || req.task_id.trim().is_empty()
        || req.principal_id == actor.id
    {
        return Err(denied());
    }
    let mut c = s.identities.0.lock();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    manager(&tx, &actor, &dept)?;
    let did = format!("delg_{}", Uuid::new_v4().simple());
    let changed = tx
        .execute(
            "INSERT INTO delegation_grants(delegation_id, grant_id, principal_id, approver_id, task_id, trigger_source, expires_at_ms)
             SELECT ?1, g.grant_id, m.principal_id, ?2, ?3, ?4, ?5
             FROM connector_grants g
             JOIN department_connectors k ON k.connector_id=g.connector_id
             JOIN department_members m ON m.department_id=k.department_id AND m.principal_id=?6 AND m.status='active'
             WHERE k.department_id=?7 AND g.grant_id=?8 AND g.status='active' AND g.expires_at_ms >= ?5",
            params![
                did,
                actor.id,
                req.task_id.trim(),
                req.trigger_source,
                req.expires_at_ms,
                req.principal_id.trim(),
                dept,
                req.grant_id.trim(),
            ],
        )
        .map_err(storage)?;
    if changed != 1 {
        return Err(denied());
    }
    tx.commit().map_err(storage)?;
    Ok(Json(json!({ "delegation_id": did })))
}

async fn revoke_delegation(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path((dept, did)): Path<(String, String)>,
) -> Result<StatusCode> {
    let actor = signed(&s, &h)?;
    let mut c = s.identities.0.lock();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    manager(&tx, &actor, &dept)?;
    let changed = tx
        .execute(
            "UPDATE delegation_grants SET status='revoked', revision=revision+1
             WHERE delegation_id=?1 AND status='active'
               AND grant_id IN (
                 SELECT g.grant_id FROM connector_grants g
                 JOIN department_connectors k ON k.connector_id=g.connector_id
                 WHERE k.department_id=?2
               )",
            params![did, dept],
        )
        .map_err(storage)?;
    if changed != 1 {
        return Err(denied());
    }
    tx.commit().map_err(storage)?;
    Ok(StatusCode::NO_CONTENT)
}

fn digest(
    actor: &PrincipalRecord,
    ctx: &ExecutionContext,
    binding: &authz::Binding,
    args: &Value,
) -> String {
    let bytes = serde_json::to_vec(&(&actor.id, ctx, binding, args))
        .expect("serializable connector decision");
    blake3::hash(&bytes).to_hex().to_string()
}
impl GatewayState {
    fn connector_policy(&self) -> ea_policy::SentinelPolicy {
        let config = self.config.read();
        ea_policy::SentinelPolicy::new(config.security, config.allowed_egress_hosts.clone(), None)
    }

    /// Both identities are resolved from live sessions. The approval is bound to the
    /// full request, its arguments and every version used in the authorization check.
    pub fn approve_connector_action(
        &self,
        requester: &HeaderMap,
        approval: &HeaderMap,
        ctx: &ExecutionContext,
        args: &Value,
    ) -> Result<String> {
        let actor = signed(self, requester)?;
        let approver = signed(self, approval)?;
        let mut conn = self.identities.0.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let now = now_ms();
        let binding = authz::binding(&tx, &actor, ctx, now, &self.connector_policy())
            .map_err(|_| denied())?;
        if !binding.approval_required || binding.approver != approver.id || actor.id == approver.id
        {
            return Err(denied());
        }
        let approval_id = Uuid::new_v4().to_string();
        tx.execute("INSERT INTO connector_approvals(approval_id,approver_id,digest,expires_at_ms) VALUES(?,?,?,?)",
            params![approval_id,approver.id,digest(&actor,ctx,&binding,args),now+300_000]).map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(approval_id)
    }

    /// A caller provides a trusted adapter. It receives only the server selected
    /// by the binding and the exact arguments checked in the transaction.
    pub async fn execute_connector_action<F, Fut>(
        &self,
        requester: &HeaderMap,
        ctx: &ExecutionContext,
        args: Value,
        approval_id: Option<&str>,
        dispatch: F,
    ) -> Result<String>
    where
        F: FnOnce(String, String, Value) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<String>>,
    {
        self.dispatch_bound(
            requester,
            ctx,
            args,
            approval_id,
            |binding, action, args| dispatch(binding.server, action, args),
        )
        .await
    }

    async fn dispatch_bound<F, Fut>(
        &self,
        requester: &HeaderMap,
        ctx: &ExecutionContext,
        args: Value,
        approval_id: Option<&str>,
        dispatch: F,
    ) -> Result<String>
    where
        F: FnOnce(authz::Binding, String, Value) -> Fut,
        Fut: std::future::Future<Output = anyhow::Result<String>>,
    {
        let actor = signed(self, requester)?;
        if !key(&ctx.request_id) || !key(&ctx.task_id) {
            return Err(denied());
        }
        let verified = {
            let mut c = self.identities.0.lock();
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(storage)?;
            let now = now_ms();
            let binding = authz::binding(&tx, &actor, ctx, now, &self.connector_policy())
                .map_err(|_| denied())?;
            let digest = digest(&actor, ctx, &binding, &args);
            if binding.approval_required {
                if tx.execute("UPDATE connector_approvals SET used_at_ms=?1 WHERE approval_id=?2 AND digest=?3
                    AND approver_id=?4 AND used_at_ms IS NULL AND expires_at_ms>?1",params![now,approval_id,digest,binding.approver]).map_err(storage)?!=1{return Err(denied())}
            } else if approval_id.is_some() {
                return Err(denied());
            }
            tx.execute("INSERT INTO connector_receipts(request_id,principal_id,department_id,agent_id,task_id,identity_id,connector_id,action,resource_scope,approval_id,digest,status,created_at_ms)
                VALUES(?,?,?,?,?,?,?,?,?,?,?,'in_flight',?)",
                params![ctx.request_id,actor.id,ctx.department_id,ctx.agent_id,ctx.task_id,binding.identity,ctx.connector_id,ctx.action,ctx.resource,approval_id,digest,now]).map_err(storage)?;
            tx.commit().map_err(storage)?;
            binding
        };
        // Keep raw arguments and transport details out of the general audit feed.
        if self
            .audit_store
            .record(
                &ctx.task_id,
                &actor.id,
                "department_connector",
                &ctx.request_id,
                if approval_id.is_some() {
                    "approved"
                } else {
                    "allowed"
                },
                &ctx.department_id,
            )
            .is_err()
        {
            self.identities
                .0
                .lock()
                .execute(
                    "UPDATE connector_receipts SET status='not_sent' WHERE request_id=?",
                    [&ctx.request_id],
                )
                .map_err(storage)?;
            return Err(denied());
        }
        let result = dispatch(verified, ctx.action.clone(), args).await;
        let hash = result
            .as_ref()
            .ok()
            .map(|receipt| blake3::hash(receipt.as_bytes()).to_hex().to_string());
        self.identities
            .0
            .lock()
            .execute(
                "UPDATE connector_receipts SET status=?,receipt_hash=? WHERE request_id=?",
                params![
                    if result.is_ok() {
                        "completed"
                    } else {
                        "unknown"
                    },
                    hash,
                    ctx.request_id
                ],
            )
            .map_err(storage)?;
        result.map_err(|_| (StatusCode::BAD_GATEWAY, "connector_result_unknown".into()))
    }
}

impl GatewayState {
    /// Called by a trusted IT credential broker after it verifies the account.
    /// No REST endpoint accepts raw secrets. After restart credentials must be
    /// supplied again. Failure before the compare-and-swap keeps the old client.
    pub async fn rotate_department_http(
        &self,
        admin: &HeaderMap,
        department: &str,
        connector: &str,
        expected_revision: i64,
        verified_account: &str,
        token: String,
        expires_at_ms: i64,
    ) -> Result<()> {
        require_it(self, admin)?;
        let (identity, server): (String,String) = self.identities.0.lock().query_row(
            "SELECT i.identity_id,k.mcp_server_id FROM department_connectors k
             JOIN service_identities i ON i.identity_id=k.identity_id AND i.department_id=k.department_id
             JOIN departments d ON d.id=k.department_id
             WHERE k.department_id=? AND k.connector_id=? AND k.revision=? AND i.external_ref=?
             AND i.status='active' AND k.status='active' AND d.status='active'",
             params![department,connector,expected_revision,verified_account],|r|Ok((r.get(0)?,r.get(1)?))
        ).map_err(|_|denied())?;
        let client = self
            .mcp_hub
            .connect_department_http(department, &server, verified_account, token, expires_at_ms)
            .await
            .map_err(|_| denied())?;
        require_it(self, admin)?;
        let mut conn = self.identities.0.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        {
            let mut stmt = tx
                .prepare("SELECT action FROM connector_ceiling WHERE connector_id=?")
                .map_err(storage)?;
            let mut actions = stmt
                .query_map([connector], |r| r.get::<_, String>(0))
                .map_err(storage)?;
            if !actions.all(|a| a.is_ok_and(|action| client.supports(&action))) {
                return Err(denied());
            }
        }
        if tx.execute("UPDATE department_connectors SET revision=revision+1 WHERE connector_id=?1 AND department_id=?2
            AND revision=?3 AND status='active' AND identity_id=?4 AND mcp_server_id=?5
            AND EXISTS(SELECT 1 FROM departments WHERE id=?2 AND status='active')
            AND EXISTS(SELECT 1 FROM service_identities WHERE identity_id=?4 AND status='active')
            AND EXISTS(SELECT 1 FROM mcp_servers WHERE id=?5 AND enabled=1 AND owner_kind='department' AND owner_id=?2)",
            params![connector,department,expected_revision,identity,server]).map_err(storage)?!=1 {return Err(denied());}
        tx.commit().map_err(storage)?;
        self.identities.1.insert(
            connector.to_owned(),
            ActiveService {
                identity,
                server,
                revision: expected_revision + 1,
                client: Arc::new(client),
            },
        );
        Ok(())
    }

    /// Return only a receipt digest. Untrusted server text must never be
    /// forwarded into a rollout or treated as a workflow instruction.
    pub async fn execute_department_http(
        &self,
        requester: &HeaderMap,
        ctx: &ExecutionContext,
        args: Value,
        approval_id: Option<&str>,
    ) -> Result<String> {
        if !args.is_object()
            || !self
                .identities
                .1
                .get(&ctx.connector_id)
                .is_some_and(|s| s.client.supports(&ctx.action))
        {
            return Err(denied());
        }
        self.dispatch_bound(
            requester,
            ctx,
            args,
            approval_id,
            |binding, action, payload| async move {
                let client = self
                    .identities
                    .1
                    .get(&ctx.connector_id)
                    .filter(|s| {
                        s.identity == binding.identity
                            && s.server == binding.server
                            && s.revision == binding.versions[3]
                    })
                    .map(|s| s.client.clone())
                    .ok_or_else(|| anyhow::anyhow!("Connector changed"))?;
                let result = client
                    .submit(&action, &ctx.resource, &ctx.request_id, payload)
                    .await?;
                Ok(blake3::hash(&serde_json::to_vec(&result)?)
                    .to_hex()
                    .to_string())
            },
        )
        .await
    }

    /// IT broker only. Bind a verified Git token to one connector revision in memory.
    pub fn rotate_department_git(
        &self,
        admin: &HeaderMap,
        department: &str,
        connector: &str,
        revision: i64,
        account: &str,
        token: String,
        expiry: i64,
    ) -> Result<()> {
        require_it(self, admin)?;
        if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) || expiry <= now_ms() {
            return Err(denied());
        }
        let mut conn = self.identities.0.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(storage)?;
        let server: String = tx.query_row(
            "SELECT k.mcp_server_id FROM department_connectors k
             JOIN service_identities i ON i.identity_id=k.identity_id AND i.department_id=k.department_id
             JOIN departments d ON d.id=k.department_id
             WHERE k.department_id=? AND k.connector_id=? AND k.revision=? AND i.external_ref=?
             AND i.provider='gitea' AND i.status='active' AND k.status='active' AND d.status='active'",
            params![department, connector, revision, account], |r| r.get(0)
        ).map_err(|_| denied())?;
        let endpoint = self
            .mcp_hub
            .department_git_endpoint(department, &server, account)
            .ok_or_else(denied)?;
        tx.execute(
            "UPDATE department_connectors SET revision=revision+1 WHERE connector_id=?",
            [connector],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        self.identities.2.insert(
            connector.to_owned(),
            GitBinding {
                revision: revision + 1,
                endpoint,
                token,
                expiry,
            },
        );
        Ok(())
    }

    /// Resolve Git HTTP relay credentials from an active department service identity + connector
    /// grant (never falling back to legacy personal/global Hub entries for department bots).
    pub fn resolve_git_relay_creds(&self, agent_id: &str) -> Option<ea_core::tools::GitRelayCreds> {
        let dept = self.departments.department_of(agent_id).ok()?;
        if let Some(dept_id) = dept {
            let now = now_ms();
            let conn = self.identities.0.lock();
            let mut stmt = conn
                .prepare(
                    "SELECT k.mcp_server_id, i.external_ref, k.connector_id, g.resource_scope, g.expires_at_ms, k.revision
                     FROM connector_grants g
                     JOIN department_connectors k ON k.connector_id = g.connector_id
                     JOIN service_identities i ON i.identity_id = k.identity_id AND i.department_id = k.department_id
                     JOIN departments d ON d.id = k.department_id
                     JOIN department_bots b ON b.agent_id=g.agent_id AND b.department_id=d.id
                     JOIN connector_ceiling c ON c.connector_id=k.connector_id AND c.action=g.action AND c.resource_scope=g.resource_scope
                     WHERE d.id=?1 AND g.agent_id=?2 AND b.status='active' AND d.status='active'
                       AND i.status='active' AND k.status='active' AND g.status='active'
                       AND (g.leader_only=0 OR d.leader_agent_id=b.agent_id)
                       AND g.action='git_push' AND c.may_write=1
                       AND g.approval_policy='required' AND length(trim(g.resource_scope))>0
                       AND g.expires_at_ms>?3 ORDER BY g.grant_id",
                )
                .ok()?;
            let grants = stmt
                .query_map(params![dept_id, agent_id, now], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })
                .ok()?;
            for row in grants {
                let (server, account, connector, repo, expires, revision) = row.ok()?;
                let Some(binding) = self.identities.2.get(&connector) else {
                    continue;
                };
                if binding.revision != revision
                    || binding.expiry <= now
                    || self
                        .mcp_hub
                        .department_git_endpoint(&dept_id, &server, &account)
                        .as_ref()
                        != Some(&binding.endpoint)
                {
                    continue;
                }
                return Some(ea_core::tools::GitRelayCreds {
                    base_url: binding.endpoint.clone(),
                    account_login: account,
                    access_token: binding.token.clone(),
                    require_write_approval: true,
                    allowed_repos: vec![repo],
                    protected_refs: Vec::new(),
                    expires_at_ms: Some(expires.min(binding.expiry)),
                    max_pushes: None,
                });
            }
            return None;
        }

        let legacy = self.mcp_hub.gitea_git_credentials(agent_id)?;
        Some(ea_core::tools::GitRelayCreds {
            base_url: legacy.base_url,
            account_login: legacy.account_login,
            access_token: legacy.access_token,
            require_write_approval: legacy.require_write_approval,
            allowed_repos: Vec::new(),
            protected_refs: Vec::new(),
            expires_at_ms: None,
            max_pushes: None,
        })
    }
}
