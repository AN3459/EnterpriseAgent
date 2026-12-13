//! A project grants access to one configured root and named department jobs.
//! Sessions operate on private copies. Only explicit publication touches the root.
use crate::{GatewayState, WorkspaceResolver, authz::signed};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
};
use ea_protocol::{PrincipalRecord, SessionMeta, SystemRole};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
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
        .route("/api/departments/{dept}/projects", post(create))
        .route("/api/projects/{project}/members/{member}", delete(remove))
        .route("/api/sessions/{id}/project-file", get(preview).put(publish))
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
    if !configured(&s).iter().any(|(id, _)| id == &req.resource_id)
        || req.agents.is_empty()
        || req.members.is_empty()
    {
        return Err(deny());
    }
    let project = format!("project_{}", uuid::Uuid::new_v4().simple());
    let mut c = s.departments.database();
    let tx = c
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| conflict())?;
    if tx.execute("INSERT INTO projects(id,department_id,owner_principal_id,repository_resource_id,status)
 SELECT ?1,id,owner_principal_id,?2,'active' FROM departments WHERE id=?3 AND status='active'",params![project,req.resource_id,dept]).map_err(|_|conflict())?!=1{return Err(deny())}
    for agent in req.agents {
        if tx.execute("INSERT INTO project_bots SELECT ?1,agent_id FROM department_bots WHERE department_id=?2 AND agent_id=?3 AND status='active' AND workspace_policy='isolated'",params![project,dept,agent]).map_err(|_|conflict())?!=1{return Err(deny())}
    }
    for m in req.members {
        if !matches!(m.role.as_str(),"editor"|"viewer"|"owner") || tx.execute("INSERT INTO project_members SELECT ?1,principal_id,?2 FROM department_members WHERE department_id=?3 AND principal_id=?4 AND status='active'",params![project,m.role,dept,m.principal_id]).map_err(|_|conflict())?!=1{return Err(deny())}
    }
    tx.commit().map_err(|_| conflict())?;
    Ok(Json(json!({"project_id":project})))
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

fn valid(path: &FsPath) -> bool {
    path.components().all(|p|matches!(p,Component::Normal(s) if s.to_str().is_some_and(|v|!v.starts_with('.') && !v.contains('\\'))))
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
