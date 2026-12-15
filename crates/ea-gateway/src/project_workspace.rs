//! A project grants access to one configured root and named department jobs.
//! Sessions operate on private copies. Only explicit publication touches the root.
use crate::{GatewayState, WorkspaceResolver, authz::signed};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, patch, post, put},
};
use ea_protocol::{
    DepartmentProjectView, PrincipalRecord, ProjectChangeSetPreview, ProjectFileChange,
    ProjectMemberView, ProjectPublishResult, ProjectPublishSelection, SessionMeta, SystemRole,
    now_ms,
};
use rusqlite::{TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::{Component, Path as FsPath, PathBuf},
    sync::Arc,
};
type Error = (StatusCode, String);
type Result<T> = std::result::Result<T, Error>;
fn deny() -> Error {
    (StatusCode::FORBIDDEN, "project_access_denied".into())
}
fn conflict() -> Error {
    (StatusCode::CONFLICT, "project_version_conflict".into())
}
fn it(s: &GatewayState, h: &HeaderMap) -> Result<PrincipalRecord> {
    let actor = signed(s, h)?;
    if actor.system_role != SystemRole::SystemAdmin {
        return Err(deny());
    }
    Ok(actor)
}
pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/project-roots", get(roots))
        .route("/api/departments/{dept}/projects", get(list_dept_projects).post(create))
        .route("/api/projects/{project}", patch(update_project))
        .route("/api/projects/{project}/members", put(upsert_member))
        .route("/api/projects/{project}/members/{member}", delete(remove))
        .route("/api/sessions/{id}/project-file", get(preview).put(publish))
        .route("/api/sessions/{id}/project-changes", get(preview_changes))
        .route("/api/sessions/{id}/project-changes/publish", post(publish_changes))
}

fn configured(s: &GatewayState) -> Vec<(String, PathBuf)> {
    s.config
        .read()
        .workspace_roots
        .iter()
        .filter_map(|raw| {
            let path = s.validate_team_bot_workspace(raw).ok()?;
            if raw != &path || path.parent().is_none() {
                return None;
            }
            let key = blake3::hash(path.as_os_str().as_encoded_bytes())
                .to_hex()
                .to_string();
            Some((key, path))
        })
        .collect()
}
async fn roots(State(s): State<Arc<GatewayState>>, h: HeaderMap) -> Result<Json<Value>> {
    it(&s, &h)?;
    Ok(Json(json!(
        configured(&s)
            .into_iter()
            .map(|(id, p)| json!({"resource_id":id,"name":p.file_name().and_then(|n|n.to_str())}))
            .collect::<Vec<_>>()
    )))
}
fn normalize_project_role(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "owner" => Some("owner"),
        "editor" | "writer" => Some("editor"),
        "viewer" | "reader" => Some("viewer"),
        _ => None,
    }
}

fn require_dept_or_system_admin(s: &GatewayState, h: &HeaderMap, dept: &str) -> Result<PrincipalRecord> {
    let actor = signed(s, h)?;
    if actor.system_role == SystemRole::SystemAdmin || s.departments.is_department_admin(dept, &actor) {
        return Ok(actor);
    }
    Err(deny())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    principal_id: String,
    role: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    resource_id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    write_policy: Option<String>,
    agents: Vec<String>,
    members: Vec<Member>,
}
async fn create(
    State(s): State<Arc<GatewayState>>,
    Path(dept): Path<String>,
    h: HeaderMap,
    Json(req): Json<Create>,
) -> Result<Json<Value>> {
    it(&s, &h)?;
    let Some((_, root_path)) = configured(&s).into_iter().find(|(id, _)| id == &req.resource_id)
    else {
        return Err(deny());
    };
    if req.agents.is_empty() || req.members.is_empty() {
        return Err(deny());
    }
    let write_policy = match req.write_policy.as_deref() {
        None => "publish_via_copy",
        Some("read_only") => "read_only",
        Some("publish_via_copy") => "publish_via_copy",
        Some(_) => return Err(deny()),
    };
    let project_name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            root_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Project")
                .to_string()
        });
    let project = format!("project_{}", uuid::Uuid::new_v4().simple());
    let now = now_ms();
    let mut c = s.departments.database();
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| conflict())?;
    if tx.execute("INSERT INTO projects(id,department_id,owner_principal_id,repository_resource_id,status)
 SELECT ?1,id,owner_principal_id,?2,'active' FROM departments WHERE id=?3 AND status='active'",params![project,req.resource_id,dept]).map_err(|_|conflict())?!=1{return Err(deny())}
    tx.execute(
        "INSERT INTO project_metadata(project_id, name, write_policy, created_at_ms) VALUES(?1, ?2, ?3, ?4)",
        params![project, project_name, write_policy, now],
    )
    .map_err(|_| conflict())?;
    for agent in req.agents {
        if tx.execute("INSERT INTO project_bots SELECT ?1,agent_id FROM department_bots WHERE department_id=?2 AND agent_id=?3 AND status='active' AND workspace_policy='isolated'",params![project,dept,agent]).map_err(|_|conflict())?!=1{return Err(deny())}
    }
    for m in req.members {
        let Some(role) = normalize_project_role(&m.role) else {
            return Err(deny());
        };
        if tx.execute("INSERT INTO project_members SELECT ?1,principal_id,?2 FROM department_members WHERE department_id=?3 AND principal_id=?4 AND status='active'",params![project,role,dept,m.principal_id]).map_err(|_|conflict())?!=1{return Err(deny())}
    }
    tx.commit().map_err(|_| conflict())?;
    Ok(Json(json!({"project_id": project, "name": project_name, "write_policy": write_policy})))
}

async fn list_dept_projects(
    State(s): State<Arc<GatewayState>>,
    Path(dept): Path<String>,
    h: HeaderMap,
) -> Result<Json<Vec<DepartmentProjectView>>> {
    let caller = signed(&s, &h)?;
    let is_admin = caller.system_role == SystemRole::SystemAdmin
        || s.departments.is_department_admin(&dept, &caller);
    let roots_map: BTreeMap<String, PathBuf> = configured(&s).into_iter().collect();
    let c = s.departments.database();
    let mut stmt = c
        .prepare(
            "SELECT p.id, p.repository_resource_id, COALESCE(pm.name, p.id), COALESCE(pm.write_policy, 'publish_via_copy'), COALESCE(pm.created_at_ms, 0)
             FROM projects p
             LEFT JOIN project_metadata pm ON pm.project_id = p.id
             WHERE p.department_id=?1 AND p.status='active'
             ORDER BY COALESCE(pm.created_at_ms, 0) DESC, p.id",
        )
        .map_err(|_| deny())?;
    let base_rows: Vec<(String, String, String, String, i64)> = stmt
        .query_map([&dept], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .map_err(|_| deny())?
        .filter_map(|r| r.ok())
        .collect();

    let mut views = Vec::new();
    for (pid, res_id, raw_name, write_policy, created_at_ms) in base_rows {
        let allowed_bots: Vec<String> = c
            .prepare("SELECT agent_id FROM project_bots WHERE project_id=?1 ORDER BY agent_id")
            .map_err(|_| deny())?
            .query_map([&pid], |r| r.get(0))
            .map_err(|_| deny())?
            .filter_map(|r| r.ok())
            .collect();
        let members: Vec<ProjectMemberView> = c
            .prepare("SELECT principal_id, role FROM project_members WHERE project_id=?1 ORDER BY principal_id")
            .map_err(|_| deny())?
            .query_map([&pid], |r| {
                Ok(ProjectMemberView {
                    principal_id: r.get(0)?,
                    role: r.get(1)?,
                })
            })
            .map_err(|_| deny())?
            .filter_map(|r| r.ok())
            .collect();
        if !is_admin && !members.iter().any(|m| m.principal_id == caller.id) {
            continue;
        }
        let root_path_obj = roots_map.get(&res_id);
        let name = if raw_name == pid {
            root_path_obj
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .map(ToString::to_string)
                .unwrap_or(raw_name)
        } else {
            raw_name
        };
        let root_label = if is_admin {
            root_path_obj
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| res_id.clone())
        } else {
            root_path_obj
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or(&name)
                .to_string()
        };
        views.push(DepartmentProjectView {
            id: pid,
            department_id: dept.clone(),
            name,
            root_path: root_label,
            write_policy,
            allowed_bots,
            members,
            created_at_ms,
        });
    }
    Ok(Json(views))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateProjectReq {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    write_policy: Option<String>,
    #[serde(default)]
    allowed_bots: Option<Vec<String>>,
}

async fn update_project(
    State(s): State<Arc<GatewayState>>,
    Path(project): Path<String>,
    h: HeaderMap,
    Json(req): Json<UpdateProjectReq>,
) -> Result<Json<Value>> {
    let dept: String = s
        .departments
        .database()
        .query_row(
            "SELECT department_id FROM projects WHERE id=?1 AND status='active'",
            [&project],
            |r| r.get(0),
        )
        .map_err(|_| deny())?;
    require_dept_or_system_admin(&s, &h, &dept)?;
    if let Some(wp) = &req.write_policy
        && !matches!(wp.as_str(), "read_only" | "publish_via_copy")
    {
        return Err(deny());
    }

    let mut c = s.departments.database();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| conflict())?;
    let current_name: String = tx
        .query_row(
            "SELECT COALESCE((SELECT name FROM project_metadata WHERE project_id=?1), ?1)",
            [&project],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| project.clone());
    let current_policy: String = tx
        .query_row(
            "SELECT COALESCE((SELECT write_policy FROM project_metadata WHERE project_id=?1), 'publish_via_copy')",
            [&project],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| "publish_via_copy".to_string());
    let next_name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(ToString::to_string)
        .unwrap_or(current_name);
    let next_policy = req.write_policy.unwrap_or(current_policy);
    tx.execute(
        "INSERT INTO project_metadata(project_id, name, write_policy, created_at_ms) VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(project_id) DO UPDATE SET name=excluded.name, write_policy=excluded.write_policy",
        params![project, next_name, next_policy, now_ms()],
    )
    .map_err(|_| conflict())?;

    if let Some(bots) = req.allowed_bots {
        tx.execute("DELETE FROM project_bots WHERE project_id=?1", [&project])
            .map_err(|_| conflict())?;
        for agent in bots {
            if tx
                .execute(
                    "INSERT INTO project_bots SELECT ?1, agent_id FROM department_bots WHERE department_id=?2 AND agent_id=?3 AND status='active' AND workspace_policy='isolated'",
                    params![project, dept, agent],
                )
                .map_err(|_| conflict())?
                != 1
            {
                return Err(deny());
            }
        }
    }
    tx.commit().map_err(|_| conflict())?;
    Ok(Json(json!({"project_id": project, "name": next_name, "write_policy": next_policy})))
}

async fn upsert_member(
    State(s): State<Arc<GatewayState>>,
    Path(project): Path<String>,
    h: HeaderMap,
    Json(req): Json<Member>,
) -> Result<Json<ProjectMemberView>> {
    let dept: String = s
        .departments
        .database()
        .query_row(
            "SELECT department_id FROM projects WHERE id=?1 AND status='active'",
            [&project],
            |r| r.get(0),
        )
        .map_err(|_| deny())?;
    require_dept_or_system_admin(&s, &h, &dept)?;
    let Some(role) = normalize_project_role(&req.role) else {
        return Err(deny());
    };
    let updated = s
        .departments
        .database()
        .execute(
            "INSERT INTO project_members(project_id, principal_id, role)
             SELECT ?1, principal_id, ?2 FROM department_members
             WHERE department_id=?3 AND principal_id=?4 AND status='active'
             ON CONFLICT(project_id, principal_id) DO UPDATE SET role=excluded.role",
            params![project, role, dept, req.principal_id],
        )
        .map_err(|_| conflict())?;
    if updated != 1 {
        return Err(deny());
    }
    s.notify_permissions_updated(&req.principal_id, "project_membership_changed");
    Ok(Json(ProjectMemberView {
        principal_id: req.principal_id,
        role: role.to_string(),
    }))
}
async fn remove(
    State(s): State<Arc<GatewayState>>,
    Path((project, member)): Path<(String, String)>,
    h: HeaderMap,
) -> Result<StatusCode> {
    it(&s, &h)?;
    if s.departments
        .database()
        .execute(
            "DELETE FROM project_members WHERE project_id=? AND principal_id=?",
            params![project, member],
        )
        .map_err(|_| conflict())?
        != 1
    {
        return Err(deny());
    }
    let ids: std::collections::HashSet<_> = s
        .sessions
        .iter()
        .filter_map(|entry| {
            let meta = entry.meta.lock();
            (meta.project_id.as_ref() == Some(&project) && meta.caller_id.as_ref() == Some(&member))
                .then(|| entry.key().clone())
        })
        .collect();
    for id in &ids {
        if let Some((_, handle)) = s.sessions.remove(id) {
            handle.retire()
        }
    }
    s.bot_router.remove_worker_sessions(&ids);
    s.notify_permissions_updated(&member, "project_membership_changed");
    Ok(StatusCode::NO_CONTENT)
}

impl GatewayState {
    pub(crate) fn overlaps_project(&self, path: &FsPath) -> bool {
        if !self.departments.has_jobs() {
            return false;
        }
        configured(self).iter().any(|(id, root)| {
            (path.starts_with(root) || root.starts_with(path))
                && self
                    .departments
                    .database()
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM projects WHERE repository_resource_id=?)",
                        [id],
                        |r| r.get(0),
                    )
                    .unwrap_or(true)
        })
    }

    pub(crate) fn project_access(&self, meta: &SessionMeta, principal: &str, write: bool) -> bool {
        let Some(project) = &meta.project_id else {
            return !write;
        };
        if meta.caller_id.as_deref() != Some(principal) {
            return false;
        }
        let resource=self.departments.database().query_row(
   "SELECT p.repository_resource_id FROM projects p JOIN project_members m ON m.project_id=p.id
    JOIN project_bots b ON b.project_id=p.id
    JOIN project_copies c ON c.project_id=p.id AND c.agent_id=b.agent_id AND c.principal_id=m.principal_id
    WHERE p.status='active' AND p.id=? AND p.department_id=? AND b.agent_id=? AND m.principal_id=?
    AND c.session_id=? AND c.revoked=0 AND c.resource_id=p.repository_resource_id
    AND (m.role IN ('owner','editor') OR (m.role='viewer' AND ?=0))",
    params![project,meta.department_id,meta.agent_id,principal,meta.session_id,write],|r|r.get::<_,String>(0));
        resource.is_ok_and(|id| configured(self).iter().any(|(key, _)| key == &id))
    }

    pub(crate) fn prepare_project(
        &self,
        project: &str,
        dept: &str,
        agent: &str,
        principal: &str,
        session: &str,
        dest: &FsPath,
    ) -> anyhow::Result<()> {
        let resource:String=self.departments.database().query_row(
   "SELECT p.repository_resource_id FROM projects p JOIN project_members m ON m.project_id=p.id
    JOIN project_bots b ON b.project_id=p.id WHERE p.status='active' AND p.id=? AND p.department_id=? AND b.agent_id=? AND m.principal_id=? AND m.role IN ('owner','editor','viewer')",
    params![project,dept,agent,principal],|r|r.get(0))?;
        let (_, root) = configured(self)
            .into_iter()
            .find(|(id, _)| id == &resource)
            .ok_or_else(|| anyhow::anyhow!("Project root unavailable"))?;
        anyhow::ensure!(
            std::fs::read_dir(dest)?.next().is_none(),
            "Nonempty task copy"
        );
        let _lease = self.repo_ledger.publication_lease(&self.data_dir, &root)?;
        if let Some(expected_ref) = self
            .resolve_bot_workspace_config(agent)?
            .pinned_baseline_ref
            .filter(|s| !s.trim().is_empty())
        {
            verify_pinned_baseline_ref(&root, &expected_ref)?;
        }
        let mut files = vec![];
        copy_tree(&root, dest, FsPath::new(""), &mut files)?;
        let mut c = self.departments.database();
        let tx = c.transaction()?;
        tx.execute("INSERT INTO project_copies(session_id,project_id,principal_id,agent_id,resource_id) VALUES(?,?,?,?,?)",params![session,project,principal,agent,resource])?;
        for (name, digest) in files {
            tx.execute(
                "INSERT INTO project_baselines VALUES(?,?,?)",
                params![session, name, digest],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn verify_pinned_baseline_ref(root: &FsPath, expected_ref: &str) -> anyhow::Result<()> {
    let trimmed = expected_ref.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let rev_parse = |args: &[&str]| -> anyhow::Result<String> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .map_err(|e| anyhow::anyhow!("pinned_baseline_ref verification failed: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            anyhow::bail!("pinned_baseline_ref verification failed: {err}");
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let head_sha = rev_parse(&["rev-parse", "HEAD"])
        .map_err(|e| anyhow::anyhow!("pinned_baseline_ref mismatch: {e}"))?;
    anyhow::ensure!(
        matches!(trimmed.len(), 40 | 64) && trimmed.bytes().all(|b| b.is_ascii_hexdigit()),
        "pinned_baseline_ref mismatch: full commit SHA required"
    );
    let target_sha = trimmed;
    if !head_sha.eq_ignore_ascii_case(&target_sha) {
        anyhow::bail!(
            "pinned_baseline_ref mismatch: expected `{trimmed}` ({target_sha}), repository HEAD is `{head_sha}`"
        );
    }
    Ok(())
}

fn is_safe_build_dotfile(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        ".gitignore"
            | ".gitattributes"
            | ".editorconfig"
            | ".nvmrc"
            | ".node-version"
            | ".python-version"
            | ".ruby-version"
            | ".tool-versions"
            | ".cargo"
            | ".github"
            | ".env.example"
            | ".env.sample"
            | ".env.template"
            | ".npmrc.example"
            | ".prettierrc"
            | ".prettierrc.json"
            | ".eslintrc"
            | ".eslintrc.json"
            | ".eslintrc.cjs"
    )
}

fn is_forbidden_dot_component(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == ".git"
        || lower.starts_with(".ea_")
        || lower == ".env"
        || (lower.starts_with(".env.") && !is_safe_build_dotfile(name))
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
        || lower.starts_with("id_rsa")
        || lower.starts_with("id_ed25519")
        || (lower == ".npmrc" && !is_safe_build_dotfile(name))
        || lower == ".pypirc"
        || lower == ".netrc"
}

fn valid(path: &FsPath) -> bool {
    let mut comps = path.components().peekable();
    if comps.peek().is_none() {
        return false;
    }
    for c in comps {
        let Component::Normal(s) = c else {
            return false;
        };
        let Some(v) = s.to_str() else {
            return false;
        };
        if v.is_empty() || v.contains('\\') || is_forbidden_dot_component(v) {
            return false;
        }
        if v.starts_with('.') && !is_safe_build_dotfile(v) {
            return false;
        }
    }
    true
}
fn copy_tree(
    root: &FsPath,
    dest: &FsPath,
    dir: &FsPath,
    files: &mut Vec<(String, String)>,
) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(root.join(dir))? {
        let e = entry?;
        let rel = dir.join(e.file_name());
        if !valid(&rel) {
            continue;
        }
        let kind = e.file_type()?;
        anyhow::ensure!(!kind.is_symlink(), "Project symlink rejected");
        let target = dest.join(&rel);
        if kind.is_dir() {
            std::fs::create_dir(&target)?;
            copy_tree(root, dest, &rel, files)?;
        } else if kind.is_file() {
            std::fs::copy(e.path(), &target)?;
            files.push((rel.to_str().unwrap().to_owned(), fingerprint(&target)?));
        }
    }
    Ok(())
}
fn fingerprint(p: &FsPath) -> std::io::Result<String> {
    let mut h = blake3::Hasher::new();
    h.update_reader(std::fs::File::open(p)?)?;
    Ok(h.finalize().to_hex().to_string())
}

#[derive(Deserialize)]
struct FileQuery {
    path: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publish {
    path: String,
    expected_source: String,
    expected_copy: String,
    #[serde(default)]
    confirm_merge: bool,
}

async fn preview(
    State(s): State<Arc<GatewayState>>,
    Path(id): Path<String>,
    h: HeaderMap,
    Query(q): Query<FileQuery>,
) -> Result<Json<Value>> {
    tokio::task::spawn_blocking(move || file_action(&s, &h, &id, &q.path, None))
        .await
        .map_err(|_| conflict())?
}
async fn publish(
    State(s): State<Arc<GatewayState>>,
    Path(id): Path<String>,
    h: HeaderMap,
    Json(req): Json<Publish>,
) -> Result<Json<Value>> {
    tokio::task::spawn_blocking(move || file_action(&s, &h, &id, &req.path, Some(&req)))
        .await
        .map_err(|_| conflict())?
}
fn file_action(
    s: &GatewayState,
    h: &HeaderMap,
    id: &str,
    name: &str,
    req: Option<&Publish>,
) -> Result<Json<Value>> {
    let caller = signed(s, h)?;
    let meta = WorkspaceResolver(s)
        .readable(&caller, Some(id), None)
        .ok_or_else(deny)?;
    if meta.project_id.is_none()
        || !s.project_access(&meta, &caller.id, req.is_some())
        || !valid(FsPath::new(name))
    {
        return Err(deny());
    }
    let (resource,base):(String,String)=s.departments.database().query_row(
 "SELECT c.resource_id,b.digest FROM project_copies c JOIN project_baselines b ON b.session_id=c.session_id
  WHERE c.session_id=? AND b.relative_path=? AND c.revoked=0",params![id,name],|r|Ok((r.get(0)?,r.get(1)?))).map_err(|_|deny())?;
    let (_, root) = configured(s)
        .into_iter()
        .find(|(key, _)| key == &resource)
        .ok_or_else(deny)?;
    let _lease = s
        .repo_ledger
        .publication_lease(&s.data_dir, &root)
        .map_err(|_| conflict())?;
    let source = root.join(name);
    let copy = meta.cwd.join(name);
    for path in [&source, &copy] {
        if dunce::canonicalize(path).map_err(|_| deny())? != *path || !path.is_file() {
            return Err(deny());
        }
    }
    let current = fingerprint(&source).map_err(|_| deny())?;
    let proposed = fingerprint(&copy).map_err(|_| deny())?;
    let Some(req) = req else {
        return Ok(Json(
            json!({"baseline":base,"source":current,"copy":proposed,"conflict":base!=current}),
        ));
    };
    let agent = s
        .agent_store
        .get(meta.agent_id.as_deref().ok_or_else(deny)?)
        .ok()
        .flatten()
        .ok_or_else(deny)?;
    if !matches!(agent.effective_role_for(&caller),Some(role) if role!=ea_protocol::BotAccessRole::Viewer)
    {
        return Err(deny());
    }
    if current != req.expected_source
        || proposed != req.expected_copy
        || (base != current && (!req.confirm_merge || proposed == base))
    {
        return Err(conflict());
    }
    let mut temp = tempfile::NamedTempFile::new_in(source.parent().ok_or_else(deny)?)
        .map_err(|_| conflict())?;
    std::io::copy(
        &mut std::fs::File::open(&copy).map_err(|_| deny())?,
        &mut temp,
    )
    .map_err(|_| conflict())?;
    temp.flush().map_err(|_| conflict())?;
    temp.as_file()
        .set_permissions(source.metadata().map_err(|_| deny())?.permissions())
        .map_err(|_| conflict())?;
    temp.as_file().sync_all().map_err(|_| conflict())?;
    if fingerprint(temp.path()).map_err(|_| conflict())? != proposed
        || fingerprint(&source).map_err(|_| conflict())? != current
    {
        return Err(conflict());
    }
    if signed(s, h)?.id != caller.id
        || !s.can_read_session(&caller, &meta)
        || !s.project_access(&meta, &caller.id, true)
    {
        return Err(deny());
    }
    let mut c = s.departments.database();
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| conflict())?;
    if tx.execute("UPDATE project_baselines SET digest=? WHERE session_id=? AND relative_path=? AND digest=?
    AND EXISTS(SELECT 1 FROM project_copies c JOIN project_members m ON c.project_id=m.project_id AND c.principal_id=m.principal_id
     WHERE c.session_id=? AND c.revoked=0 AND m.role IN ('owner','editor'))",params![proposed,id,name,base,id]).map_err(|_|conflict())?!=1{return Err(conflict())}
    temp.persist(&source).map_err(|_| conflict())?;
    tx.commit().map_err(|_| conflict())?;
    Ok(Json(json!({"published":true,"digest":proposed})))
}

fn collect_tree_digests(
    root: &FsPath,
    dir: &FsPath,
    out: &mut BTreeMap<String, String>,
) -> anyhow::Result<()> {
    let full = root.join(dir);
    if !full.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(full)? {
        let e = entry?;
        let rel = dir.join(e.file_name());
        if !valid(&rel) {
            continue;
        }
        let kind = e.file_type()?;
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            collect_tree_digests(root, &rel, out)?;
        } else if kind.is_file() {
            if let Some(rel_str) = rel.to_str() {
                out.insert(rel_str.to_owned(), fingerprint(&e.path())?);
            }
        }
    }
    Ok(())
}

fn compute_session_project_changes(
    s: &GatewayState,
    meta: &SessionMeta,
    caller: &PrincipalRecord,
) -> Result<(PathBuf, ProjectChangeSetPreview)> {
    let project_id = meta.project_id.clone().ok_or_else(deny)?;
    let (resource, project_name, write_policy): (String, String, String) = s
        .departments
        .database()
        .query_row(
            "SELECT p.repository_resource_id, COALESCE(pm.name, p.id), COALESCE(pm.write_policy, 'publish_via_copy')
             FROM projects p
             LEFT JOIN project_metadata pm ON pm.project_id=p.id
             WHERE p.id=?1 AND p.status='active'",
            [&project_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(|_| deny())?;
    let (_, root) = configured(s)
        .into_iter()
        .find(|(key, _)| key == &resource)
        .ok_or_else(deny)?;

    let mut baselines = BTreeMap::<String, String>::new();
    {
        let conn = s.departments.database();
        let mut stmt = conn
            .prepare("SELECT relative_path, digest FROM project_baselines WHERE session_id=?1")
            .map_err(|_| deny())?;
        let rows = stmt
            .query_map([&meta.session_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|_| deny())?;
        for r in rows {
            if let Ok((k, v)) = r {
                baselines.insert(k, v);
            }
        }
    }

    let mut copy_map = BTreeMap::new();
    let mut root_map = BTreeMap::new();
    collect_tree_digests(&meta.cwd, FsPath::new(""), &mut copy_map).map_err(|_| deny())?;
    collect_tree_digests(&root, FsPath::new(""), &mut root_map).map_err(|_| deny())?;

    let all_paths: BTreeSet<String> = baselines
        .keys()
        .chain(copy_map.keys())
        .chain(root_map.keys())
        .cloned()
        .collect();

    let mut changes = Vec::new();
    for path in all_paths {
        let b = baselines.get(&path).cloned();
        let c = copy_map.get(&path).cloned();
        let r = root_map.get(&path).cloned();
        let (kind, conflict_flag, conflict_reason) = match (&b, &c, &r) {
            (None, Some(_), None) => ("added", false, None),
            (None, Some(cd), Some(rd)) => {
                if cd == rd {
                    continue;
                }
                (
                    "added",
                    true,
                    Some("File was also created in the project root".into()),
                )
            }
            (Some(bd), Some(cd), Some(rd)) => {
                if cd == bd {
                    continue;
                }
                let is_conflict = rd != bd && cd != rd;
                (
                    "modified",
                    is_conflict,
                    is_conflict.then(|| "Project root changed since session baseline".into()),
                )
            }
            (Some(bd), Some(cd), None) => {
                let _ = (bd, cd);
                (
                    "modified",
                    true,
                    Some("Original file was deleted from project root".into()),
                )
            }
            (Some(bd), None, Some(rd)) => {
                let is_conflict = rd != bd;
                (
                    "deleted",
                    is_conflict,
                    is_conflict.then(|| "Project root changed since session baseline".into()),
                )
            }
            (Some(_), None, None) => continue,
            (None, None, _) => continue,
        };
        changes.push(ProjectFileChange {
            relative_path: path,
            kind: kind.into(),
            baseline_digest: b,
            copy_digest: c,
            root_digest: r,
            conflict: conflict_flag,
            conflict_reason,
        });
    }

    let agent_allows_write = meta
        .agent_id
        .as_deref()
        .and_then(|aid| s.agent_store.get(aid).ok().flatten())
        .is_some_and(|a| {
            matches!(
                a.effective_role_for(caller),
                Some(role) if role != ea_protocol::BotAccessRole::Viewer
            )
        });
    let can_publish = write_policy == "publish_via_copy"
        && s.project_access(meta, &caller.id, true)
        && agent_allows_write;
    let has_conflicts = changes.iter().any(|ch| ch.conflict);

    Ok((
        root,
        ProjectChangeSetPreview {
            session_id: meta.session_id.clone(),
            project_id,
            project_name,
            write_policy,
            can_publish,
            has_conflicts,
            changes,
        },
    ))
}

async fn preview_changes(
    State(s): State<Arc<GatewayState>>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<ProjectChangeSetPreview>> {
    tokio::task::spawn_blocking(move || {
        let caller = signed(&s, &h)?;
        let meta = WorkspaceResolver(&s)
            .readable(&caller, Some(&id), None)
            .ok_or_else(deny)?;
        if meta.project_id.is_none() || !s.project_access(&meta, &caller.id, false) {
            return Err(deny());
        }
        let (_root, view) = compute_session_project_changes(&s, &meta, &caller)?;
        Ok(Json(view))
    })
    .await
    .map_err(|_| conflict())?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishChangesReq {
    #[serde(default)]
    changes: Vec<ProjectPublishSelection>,
    #[serde(default)]
    confirm_merge: bool,
}

async fn publish_changes(
    State(s): State<Arc<GatewayState>>,
    Path(id): Path<String>,
    h: HeaderMap,
    Json(req): Json<PublishChangesReq>,
) -> Result<Json<ProjectPublishResult>> {
    tokio::task::spawn_blocking(move || {
        let caller = signed(&s, &h)?;
        let meta = WorkspaceResolver(&s)
            .readable(&caller, Some(&id), None)
            .ok_or_else(deny)?;
        if meta.project_id.is_none() || !s.project_access(&meta, &caller.id, true) {
            return Err(deny());
        }
        let (root, current_view) = compute_session_project_changes(&s, &meta, &caller)?;
        if !current_view.can_publish {
            return Err(deny());
        }
        let _lease = s
            .repo_ledger
            .publication_lease(&s.data_dir, &root)
            .map_err(|_| conflict())?;

        // Re-compute under the publication lease to prevent TOCTOU races.
        let (_, view) = compute_session_project_changes(&s, &meta, &caller)?;
        let live_by_path: BTreeMap<String, &ProjectFileChange> = view
            .changes
            .iter()
            .map(|c| (c.relative_path.clone(), c))
            .collect();

        let targets: Vec<(&ProjectFileChange, Option<ProjectPublishSelection>)> = if req.changes.is_empty() {
            view.changes.iter().map(|c| (c, None)).collect()
        } else {
            let mut list = Vec::new();
            for sel in req.changes {
                if !valid(FsPath::new(&sel.relative_path)) {
                    return Err(deny());
                }
                let live = live_by_path
                    .get(&sel.relative_path)
                    .copied()
                    .ok_or_else(conflict)?;
                if let Some(exp_root) = &sel.expected_root_digest
                    && live.root_digest.as_ref() != Some(exp_root)
                {
                    return Err(conflict());
                }
                if let Some(exp_copy) = &sel.expected_copy_digest
                    && live.copy_digest.as_ref() != Some(exp_copy)
                {
                    return Err(conflict());
                }
                list.push((live, Some(sel)));
            }
            list
        };

        if targets.is_empty() {
            return Ok(Json(ProjectPublishResult {
                published_count: 0,
                published_paths: Vec::new(),
                skipped_paths: Vec::new(),
                baseline_updated: false,
            }));
        }

        // Strict pre-flight conflict check: if ANY selected file has a conflict without merge
        // confirmation, reject with 409 BEFORE touching any file in project root.
        if targets.iter().any(|(ch, _)| ch.conflict && !req.confirm_merge) {
            return Err(conflict());
        }

        // Apply files transactionally with in-memory rollback buffer.
        let mut backups: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
        let mut apply_err = false;
        let mut published_paths = Vec::new();
        for (ch, _) in &targets {
            let rel = FsPath::new(&ch.relative_path);
            let dst = root.join(rel);
            let src = meta.cwd.join(rel);
            let prev = if dst.exists() {
                match std::fs::read(&dst) {
                    Ok(bytes) => Some(bytes),
                    Err(_) => {
                        apply_err = true;
                        break;
                    }
                }
            } else {
                None
            };
            backups.push((dst.clone(), prev));
            if ch.kind == "deleted" {
                if dst.exists() && std::fs::remove_file(&dst).is_err() {
                    apply_err = true;
                    break;
                }
            } else {
                if let Some(parent) = dst.parent()
                    && std::fs::create_dir_all(parent).is_err()
                {
                    apply_err = true;
                    break;
                }
                let Ok(bytes) = std::fs::read(&src) else {
                    apply_err = true;
                    break;
                };
                if std::fs::write(&dst, &bytes).is_err() {
                    apply_err = true;
                    break;
                }
            }
            published_paths.push(ch.relative_path.clone());
        }

        if apply_err {
            for (dst, prev) in backups.into_iter().rev() {
                match prev {
                    Some(bytes) => {
                        let _ = std::fs::write(&dst, &bytes);
                    }
                    None => {
                        let _ = std::fs::remove_file(&dst);
                    }
                }
            }
            return Err(conflict());
        }

        let mut c = s.departments.database();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| conflict())?;
        for (ch, _) in &targets {
            if ch.kind == "deleted" {
                tx.execute(
                    "DELETE FROM project_baselines WHERE session_id=?1 AND relative_path=?2",
                    params![meta.session_id, ch.relative_path],
                )
                .map_err(|_| conflict())?;
            } else if let Some(digest) = &ch.copy_digest {
                tx.execute(
                    "INSERT INTO project_baselines(session_id, relative_path, digest) VALUES(?1, ?2, ?3)
                     ON CONFLICT(session_id, relative_path) DO UPDATE SET digest=excluded.digest",
                    params![meta.session_id, ch.relative_path, digest],
                )
                .map_err(|_| conflict())?;
            }
        }
        tx.commit().map_err(|_| conflict())?;
        let _ = s.audit_store.record(
            &meta.session_id,
            &caller.id,
            "project_publish_batch",
            &view.project_id,
            "published",
            &published_paths.join(", "),
        );

        Ok(Json(ProjectPublishResult {
            published_count: published_paths.len(),
            published_paths,
            skipped_paths: Vec::new(),
            baseline_updated: true,
        }))
    })
    .await
    .map_err(|_| conflict())?
}
