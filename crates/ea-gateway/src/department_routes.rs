use crate::{
    GatewayState,
    authz::signed,
    departments::{Change, Error},
};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::{get, put},
};
use ea_protocol::{BotWorkspaceConfig, DepartmentView, PrincipalRecord, WorkspaceKind, now_ms};
use serde::Deserialize;
use std::sync::Arc;

type Failure = (StatusCode, String);
type Result<T> = std::result::Result<Json<T>, Failure>;
fn fail(e: Error) -> Failure {
    let status = match &e {
        Error::Denied => StatusCode::FORBIDDEN,
        Error::Missing => StatusCode::NOT_FOUND,
        Error::Conflict => StatusCode::CONFLICT,
        Error::Invalid => StatusCode::BAD_REQUEST,
        Error::Storage(err) => {
            tracing::error!(%err,"organization transaction");
            StatusCode::INTERNAL_SERVER_ERROR
        }
    };
    (status, e.to_string())
}
pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/agents/{id}/retire", axum::routing::post(retire))
        .route("/api/departments/migration-preview", get(preview))
        .route("/api/departments", get(list).post(create))
        .route("/api/departments/{id}", get(detail).patch(patch))
        .route("/api/departments/{id}/leader", put(leader))
        .route("/api/departments/{id}/members/{pid}", put(member))
        .route("/api/departments/{id}/bots/{agent}", put(bind))
}
async fn list(State(s): State<Arc<GatewayState>>, h: HeaderMap) -> Result<Vec<DepartmentView>> {
    Ok(Json(
        s.departments.list(&signed(&s, &h)?, None).map_err(fail)?,
    ))
}
fn view(s: &GatewayState, caller: &PrincipalRecord, id: &str) -> Result<DepartmentView> {
    let row = s
        .departments
        .list(caller, Some(id))
        .map_err(fail)?
        .pop()
        .ok_or_else(|| fail(Error::Missing))?;
    Ok(Json(row))
}
async fn detail(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Result<DepartmentView> {
    view(&s, &signed(&s, &h)?, &id)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    name: String,
    owner_principal_id: String,
}
async fn create(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Json(req): Json<Create>,
) -> Result<DepartmentView> {
    let actor = signed(&s, &h)?;
    let id = s
        .departments
        .create(&actor, &req.name, &req.owner_principal_id)
        .map_err(fail)?;
    view(&s, &actor, &id)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    expected_revision: i64,
    name: Option<String>,
    status: Option<String>,
}
async fn patch(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<Patch>,
) -> Result<DepartmentView> {
    let actor = signed(&s, &h)?;
    s.departments
        .change(
            &actor,
            &id,
            req.expected_revision,
            Change::Patch(req.name.as_deref(), req.status.as_deref()),
        )
        .map_err(fail)?;
    view(&s, &actor, &id)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Leader {
    expected_revision: i64,
    agent_id: String,
    reason: String,
}
async fn leader(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<Leader>,
) -> Result<DepartmentView> {
    let actor = signed(&s, &h)?;
    s.departments
        .change(
            &actor,
            &id,
            req.expected_revision,
            Change::Leader(&req.agent_id, &req.reason),
        )
        .map_err(fail)?;
    view(&s, &actor, &id)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    expected_revision: i64,
    role: String,
    active: bool,
    #[serde(default)]
    is_primary: bool,
}
async fn member(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path((id, pid)): Path<(String, String)>,
    Json(req): Json<Member>,
) -> Result<DepartmentView> {
    let actor = signed(&s, &h)?;
    s.departments
        .change(
            &actor,
            &id,
            req.expected_revision,
            Change::Member(&pid, &req.role, req.active, req.is_primary),
        )
        .map_err(fail)?;
    if !req.active {
        s.notify_permissions_updated(&pid, "department_membership_changed");
        s.invalidate_department_sessions(&id, &pid);
    }
    view(&s, &actor, &id)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bind {
    expected_revision: i64,
    job_code: String,
}
async fn bind(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path((id, agent)): Path<(String, String)>,
    Json(req): Json<Bind>,
) -> Result<DepartmentView> {
    let actor = signed(&s, &h)?;
    s.departments
        .change(
            &actor,
            &id,
            req.expected_revision,
            Change::Bind(&agent, &req.job_code),
        )
        .map_err(fail)?;
    // Existing workers and routines were created with the legacy connector scope.
    s.retire_team_bot(&agent);
    view(&s, &actor, &id)
}

async fn preview(State(s): State<Arc<GatewayState>>, h: HeaderMap) -> Result<serde_json::Value> {
    Ok(Json(s.departments.preview(&signed(&s, &h)?).map_err(fail)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Placement {
    pub department_id: String,
    pub expected_revision: i64,
    pub job_code: String,
    #[serde(default)]
    pub workspace_policy: String,
    #[serde(default)]
    pub workspace_kind: Option<WorkspaceKind>,
    #[serde(default)]
    pub default_project_id: Option<String>,
}

impl Placement {
    pub fn effective_kind(&self) -> WorkspaceKind {
        self.workspace_kind.unwrap_or_else(|| {
            let pol = if self.workspace_policy.trim().is_empty() {
                "isolated"
            } else {
                self.workspace_policy.as_str()
            };
            WorkspaceKind::default_for_job(&self.job_code, pol)
        })
    }

    pub fn effective_policy(&self) -> &'static str {
        if self.workspace_kind.is_some() {
            self.effective_kind().to_workspace_policy()
        } else if self.workspace_policy == "shared" {
            "shared"
        } else {
            "isolated"
        }
    }

    pub fn check(
        &self,
        s: &GatewayState,
        h: &HeaderMap,
        kind: ea_protocol::AgentKind,
    ) -> std::result::Result<(), Failure> {
        let valid_policy = self.workspace_kind.is_some()
            || matches!(self.workspace_policy.as_str(), "isolated" | "shared");
        if kind != ea_protocol::AgentKind::TeamBot
            || !valid_policy
            || self.job_code.trim().is_empty()
            || self.job_code.len() > 128
        {
            return Err(fail(Error::Invalid));
        }
        let actor = signed(s, h)?;
        let Json(view) = view(s, &actor, &self.department_id)?;
        if !view.can_manage || view.status == "disabled" {
            return Err(fail(Error::Denied));
        }
        if self.expected_revision != view.revision {
            return Err(fail(Error::Conflict));
        }
        Ok(())
    }
    pub fn restrict(&self, profile: &mut ea_protocol::AgentProfile) {
        profile.managers = vec![profile.owner_id.clone()];
        profile.approver_ids.clear();
        profile.mcp_inheritance = ea_protocol::McpInheritance::None;
        profile.mcp_server_ids.clear();
        profile.default_workspace_cwd = None;
        profile.isolate_worktree = self.effective_policy() == "isolated";
        profile.service_account_label = None;
        profile.published = false;
        profile.visibility = ea_protocol::BotVisibility::Private;
        profile.access_grants.clear();
    }
    pub fn provision(
        &self,
        state: &GatewayState,
        actor: &PrincipalRecord,
        profile: &ea_protocol::AgentProfile,
    ) -> std::result::Result<(), Failure> {
        let policy = self.effective_policy();
        let kind = self.effective_kind();
        state
            .departments
            .change(
                actor,
                &self.department_id,
                self.expected_revision,
                Change::Provision(profile, &self.job_code, policy),
            )
            .map_err(fail)?;
        let (author_name, author_email) = crate::workspace_provisioner::default_author_for_bot(
            Some(&profile.name),
            &self.job_code,
            Some(&self.department_id),
        );
        let cfg = BotWorkspaceConfig {
            agent_id: profile.id.clone(),
            workspace_kind: kind,
            default_project_id: self
                .default_project_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            pinned_baseline_ref: None,
            author_name,
            author_email,
            allow_remote_git: false,
            updated_at_ms: now_ms(),
            updated_by: actor.id.clone(),
        };
        if let Err(err) = state.upsert_bot_workspace_config(&actor.id, &cfg) {
            tracing::warn!(%err, agent_id = %profile.id, "failed to persist bot workspace config");
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Retire {
    department_id: String,
    expected_revision: i64,
    reason: String,
}
async fn retire(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Path(agent): Path<String>,
    Json(req): Json<Retire>,
) -> Result<DepartmentView> {
    let actor = signed(&s, &h)?;
    let _guard = s.team_bot_profile_write.lock();
    let Json(dept) = view(&s, &actor, &req.department_id)?;
    if !dept.can_manage || !dept.bots.iter().any(|b| b.agent_id == agent) {
        return Err(fail(Error::Denied));
    }
    if s.team_bot_queues.is_busy(&agent)
        || s.sessions.iter().any(|e| {
            e.value().meta.lock().agent_id.as_ref() == Some(&agent) && e.value().is_turn_active()
        })
        || s.bot_router
            .list_async_deliveries_for_agent(&agent)
            .iter()
            .any(|row| row.status == "running")
    {
        return Err((StatusCode::CONFLICT, "active_tasks".to_string()));
    }
    s.departments
        .change(
            &actor,
            &req.department_id,
            req.expected_revision,
            Change::Retire(&agent, &req.reason),
        )
        .map_err(fail)?;
    finish_retirement(&s, &agent)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    view(&s, &actor, &req.department_id)
}

pub(crate) fn finish_retirement(s: &GatewayState, agent: &str) -> anyhow::Result<()> {
    s.scheduler.disable_for_agent(agent)?;
    s.retire_team_bot(agent);
    s.departments.archive(agent)?;
    s.notify_agent_state_changed("*", &["agentCatalog"]);
    Ok(())
}
