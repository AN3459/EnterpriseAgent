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

pub struct Identities(Mutex<Connection>, dashmap::DashMap<String, ActiveService>);
impl Identities {
    pub(crate) fn open(path: &std::path::Path) -> anyhow::Result<Self> {
        let mut c = xai_sqlite_journal::JournalMode::for_db_path(path).open(path)?;
        c.pragma_update(None, "foreign_keys", true)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(include_str!("identities.sql"))?;
        tx.commit()?;
        Ok(Self(Mutex::new(c), Default::default()))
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
            "/api/departments/{id}/connectors/{cid}/grants",
            get(grants).post(grant),
        )
        .route(
            "/api/departments/{id}/connectors/{cid}/grants/{gid}",
            axum::routing::delete(revoke),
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
    let mut stmt=c.prepare("SELECT identity_id,provider,display_label,status,revision FROM service_identities WHERE department_id=? ORDER BY identity_id").map_err(storage)?;
    let rows=stmt.query_map([id],|r|Ok(json!({"identity_id":r.get::<_,String>(0)?,"provider":r.get::<_,String>(1)?,"display_label":r.get::<_,String>(2)?,"status":r.get::<_,String>(3)?,"revision":r.get::<_,i64>(4)?}))).map_err(storage)?;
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
        if !key(&cap.action) || !key(&cap.resource) {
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
    let mut stmt=c.prepare("SELECT connector_id,identity_id,status,revision FROM department_connectors WHERE department_id=? ORDER BY connector_id").map_err(storage)?;
    let rows=stmt.query_map([id],|r|Ok(json!({"connector_id":r.get::<_,String>(0)?,"identity_id":r.get::<_,String>(1)?,"status":r.get::<_,String>(2)?,"revision":r.get::<_,i64>(3)?}))).map_err(storage)?;
    Ok(Json(
        rows.collect::<rusqlite::Result<_>>().map_err(storage)?,
    ))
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
    let mut stmt=c.prepare("SELECT g.grant_id,g.agent_id,g.action,g.resource_scope,g.expires_at_ms,g.status,g.approval_policy,g.revision
        FROM connector_grants g JOIN department_connectors k ON k.connector_id=g.connector_id
        WHERE k.department_id=? AND k.connector_id=? ORDER BY g.grant_id").map_err(storage)?;
    let rows=stmt.query_map(params![dept,cid],|r|Ok(json!({"grant_id":r.get::<_,String>(0)?,"agent_id":r.get::<_,String>(1)?,
        "action":r.get::<_,String>(2)?,"resource":r.get::<_,String>(3)?,"expires_at_ms":r.get::<_,i64>(4)?,"status":r.get::<_,String>(5)?,
        "approval_policy":r.get::<_,String>(6)?,"revision":r.get::<_,i64>(7)?}))).map_err(storage)?;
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
}
