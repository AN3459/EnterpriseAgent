//! The caller is obtained from a server session. Neither employee IDs nor access
//! scopes supplied by a client serve as authentication.
use crate::GatewayState;
use axum::http::{HeaderMap, StatusCode};
use ea_protocol::{PrincipalRecord, SystemRole};
use rusqlite::{Connection, params};
use serde::Serialize;

pub(crate) fn signed(
    state: &GatewayState,
    headers: &HeaderMap,
) -> Result<PrincipalRecord, (StatusCode, String)> {
    if !state.is_authorized(headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    let session = headers
        .get("x-ea-session-token")
        .and_then(|s| s.to_str().ok())
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .and_then(|token| state.agent_store.resolve_auth_session(token).ok().flatten())
        .ok_or((
            StatusCode::UNAUTHORIZED,
            "Employee sign-in is required".into(),
        ))?;
    Ok(session.principal)
}

pub(crate) fn manages(
    c: &Connection,
    actor: &PrincipalRecord,
    dept: &str,
) -> rusqlite::Result<bool> {
    c.query_row("SELECT EXISTS(SELECT 1 FROM departments d WHERE d.id=?1 AND d.status!='disabled' AND
        (?2 OR EXISTS(SELECT 1 FROM department_members m WHERE m.department_id=d.id AND m.principal_id=?3 AND m.status='active' AND m.role='admin')))",
        params![dept,actor.system_role==SystemRole::SystemAdmin,actor.id],|r|r.get(0))
}

#[derive(Serialize)]
pub(crate) struct Binding {
    pub identity: String,
    pub server: String,
    pub approver: String,
    pub approval_required: bool,
    pub transport_digest: String,
    pub versions: [i64; 6],
}

/// Read all the authority inputs in the transaction which consumes the approval.
/// Exact action and resource keys are intentional. No substring or prefix matching.
pub(crate) fn binding(
    c: &Connection,
    actor: &PrincipalRecord,
    ctx: &ea_protocol::ExecutionContext,
    now: i64,
    policy: &ea_policy::SentinelPolicy,
) -> rusqlite::Result<Binding> {
    c.query_row("SELECT i.identity_id,s.id,d.owner_principal_id,
        ceiling.may_write OR g.approval_policy='required',d.revision,b.revision,i.revision,k.revision,g.revision,coalesce(x.revision,0),s.spec_json
        FROM departments d JOIN department_members m ON m.department_id=d.id AND m.principal_id=?1 AND m.status='active'
        JOIN department_bots b ON b.department_id=d.id AND b.status='active' AND b.agent_id=?2
        JOIN connector_grants g ON g.agent_id=b.agent_id AND g.grant_id=?3 AND g.status='active' AND g.expires_at_ms>?4
        JOIN department_connectors k ON k.connector_id=g.connector_id AND k.department_id=d.id AND k.status='active'
        JOIN connector_ceiling ceiling ON ceiling.connector_id=k.connector_id AND ceiling.action=g.action AND ceiling.resource_scope=g.resource_scope
        JOIN service_identities i ON i.identity_id=k.identity_id AND i.department_id=d.id AND i.status='active'
        JOIN mcp_servers s ON s.id=k.mcp_server_id AND s.owner_kind='department' AND s.owner_id=d.id AND s.enabled=1
        AND s.account_identity=i.external_ref AND s.preset_id=i.provider
        JOIN department_members owner ON owner.department_id=d.id AND owner.principal_id=d.owner_principal_id AND owner.status='active' AND owner.role='admin'
        JOIN projects p ON p.department_id=d.id AND p.status='active' AND p.id=?5
        JOIN project_members pm ON pm.project_id=p.id AND pm.principal_id=m.principal_id
        LEFT JOIN delegation_grants x ON x.delegation_id=?6 AND x.grant_id=g.grant_id AND x.principal_id=m.principal_id
        AND x.task_id=?7 AND x.status='active' AND x.expires_at_ms>?4 AND x.approver_id=d.owner_principal_id AND x.trigger_source=?8
        WHERE d.status='active' AND d.id=?9 AND g.action=?10 AND g.resource_scope=?11 AND k.connector_id=?12
        AND p.repository_resource_id=g.resource_scope AND (g.leader_only=0 OR d.leader_agent_id=b.agent_id)
        AND ((?6 IS NULL AND ?8='human') OR (?8 IN ('routine','delegation') AND x.delegation_id IS NOT NULL AND x.approver_id!=m.principal_id))
        AND (pm.role IN ('owner','editor') OR (pm.role='viewer' AND ceiling.may_write=0))",
        params![actor.id,ctx.agent_id,ctx.grant_id,now,ctx.project_id,ctx.delegation_id,ctx.task_id,ctx.source,
            ctx.department_id,ctx.action,ctx.resource,ctx.connector_id],
        |r| {
            let spec: String = r.get(10)?;
            let invalid = || rusqlite::Error::InvalidQuery;
            let transport = serde_json::from_str(&spec).map_err(|_| invalid())?;
            let hosts = ea_mcp::store::department_hosts(&transport).map_err(|_| invalid())?;
            let approval_required = match policy.evaluate_department_connector(&hosts, r.get(3)?) {
                ea_policy::PolicyVerdict::Deny { .. } => return Err(invalid()),
                ea_policy::PolicyVerdict::Ask { .. } => true,
                ea_policy::PolicyVerdict::Allow => false,
            };
            Ok(Binding {
                identity: r.get(0)?,
                server: r.get(1)?,
                approver: r.get(2)?,
                approval_required,
                transport_digest: blake3::hash(spec.as_bytes()).to_hex().to_string(),
                versions: [r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?],
            })
        })
}

/// Resolve both WS entry points before loading a session. Reject ambiguous
/// credentials, even if one token would be valid by itself.
pub(crate) fn socket_identity(
    state: &GatewayState,
    headers: &HeaderMap,
    query: Option<&str>,
    legacy_id: Option<String>,
) -> Option<(PrincipalRecord, Option<String>)> {
    let header = crate::routes_ext::signed_in_token(headers);
    let query = query.map(str::trim);
    if (headers.contains_key("x-ea-session-token") && header.is_none())
        || query == Some("")
        || matches!((query, header), (Some(a), Some(b)) if a != b)
    {
        return None;
    }
    if let Some(token) = header.or(query) {
        let session = state.agent_store.resolve_auth_session(token).ok()??;
        return Some((session.principal, Some(token.into())));
    }
    if state.departments.has_jobs()
        || state.mcp_hub.has_private_history()
        || state.config.read().enterprise.mode != ea_protocol::DeploymentMode::Legacy
    {
        return None;
    }
    let id = legacy_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| crate::routes_ext::extract_caller_id(headers));
    Some((state.agent_store.resolve_principal(&id), None))
}

// A daemon hosting department jobs cannot use implicit local identities.
// WS endpoints authenticate during upgrade. PTY requires signed headers itself.
// External Gitea webhook deliveries (`POST /api/webhooks/gitea/{department_id}`)
// authenticate via constant-time HMAC-SHA256 (`X-Gitea-Signature`) inside `rd_pipeline`.
pub(crate) async fn employee_boundary(
    axum::extract::State(state): axum::extract::State<std::sync::Arc<GatewayState>>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<axum::response::Response, StatusCode> {
    let path = request.uri().path();
    let is_hmac_gitea_webhook = request.method() == axum::http::Method::POST
        && path
            .strip_prefix("/api/webhooks/gitea/")
            .is_some_and(|dept| !dept.is_empty() && !dept.contains('/'));
    if !is_hmac_gitea_webhook
        && !matches!(
            path,
            "/api/health" | "/api/readiness" | "/api/admin/drain" | "/api/auth/login" | "/ws" | "/ws/user"
        )
        && (state.config.read().enterprise.mode != ea_protocol::DeploymentMode::Legacy
            || state.departments.has_jobs())
    {
        signed(&state, request.headers()).map_err(|e| e.0)?;
    }
    state.recover_runs().await.map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(next.run(request).await)
}
