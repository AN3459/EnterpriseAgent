//! Server-enforced workspace provisioning, controlled Git initialization,
//! consolidated sandbox diagnostics, legacy shared workspace migration,
//! and SHA-bound remote Git approval gates.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use ea_protocol::{
    AgentMode, BotWorkspaceConfig, GitRemoteApprovalView, LegacyWorkspaceMigrationPreview,
    LegacyWorkspaceMigrationResult, PrincipalRecord, SessionMeta, SystemRole,
    WorkspaceDiagnosticCheck, WorkspaceDiagnosticReport, WorkspaceKind, now_ms,
};
use ea_sandbox::{ShellExecRequest, run_sandboxed_shell, shell_sandbox_status};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::{GatewayState, WorkspaceResolver, authz::signed};

type ApiErr = (StatusCode, String);
type ApiResult<T> = std::result::Result<Json<T>, ApiErr>;

fn api_err(status: StatusCode, msg: impl Into<String>) -> ApiErr {
    (status, msg.into())
}

pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route(
            "/api/agents/{id}/workspace-config",
            get(get_agent_workspace_config).put(put_agent_workspace_config),
        )
        .route("/api/workspaces/diagnose", post(diagnose_ad_hoc))
        .route(
            "/api/agents/{id}/workspace/diagnose",
            post(diagnose_agent),
        )
        .route(
            "/api/sessions/{id}/workspace/diagnose",
            post(diagnose_session),
        )
        .route(
            "/api/agents/{id}/workspace/migration-preview",
            get(migration_preview),
        )
        .route("/api/agents/{id}/workspace/migrate", post(migrate_legacy))
        .route(
            "/api/sessions/{id}/git-remote-approvals",
            get(list_git_remote_approvals).post(create_git_remote_approval),
        )
        .route(
            "/api/sessions/{id}/git-remote-approvals/{approval_id}/decision",
            post(decide_git_remote_approval),
        )
}

fn sanitize_identity_component(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "bot".to_string()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn default_author_for_bot(
    agent_name: Option<&str>,
    job_code: &str,
    dept_id: Option<&str>,
) -> (String, String) {
    let name = agent_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("{} Bot", job_code.trim()));
    let job_slug = sanitize_identity_component(job_code);
    let dept_slug = dept_id
        .map(sanitize_identity_component)
        .unwrap_or_else(|| "enterprise".to_string());
    let email = format!("{job_slug}@{dept_slug}.local");
    (name, email)
}

/// Runs `git` on the trusted host without inheriting user `~/.gitconfig`, templates,
/// credential helpers, SSH agent sockets, or API secrets.
pub(crate) fn run_host_git(
    cwd: &Path,
    args: &[&str],
    author: Option<(&str, &str)>,
) -> anyhow::Result<String> {
    let inherited_path = std::env::var("PATH")
        .unwrap_or_else(|_| "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".into());
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd)
        .args(args)
        .env_clear()
        .env("PATH", inherited_path)
        .env("LANG", "en_US.UTF-8")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TEMPLATE_DIR", "")
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some((name, email)) = author {
        cmd.env("GIT_AUTHOR_NAME", name)
            .env("GIT_AUTHOR_EMAIL", email)
            .env("GIT_COMMITTER_NAME", name)
            .env("GIT_COMMITTER_EMAIL", email);
    }
    let out = cmd.output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        anyhow::bail!(
            "host git {:?} failed (exit {:?}): {}{}",
            args,
            out.status.code(),
            stderr.trim(),
            if stderr.trim().is_empty() { stdout.trim() } else { "" }
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Initializes a clean, isolated local Git repository if `.git` is absent; if `.git` already exists,
/// preserves all uncommitted changes and returns the current HEAD SHA (never auto-resetting).
pub(crate) fn ensure_git_repo_initialized(
    cwd: &Path,
    author_name: &str,
    author_email: &str,
    default_branch: &str,
    init_commit_message: &str,
) -> anyhow::Result<(String, bool)> {
    let dot_git = cwd.join(".git");
    if dot_git.exists() {
        // Standalone .git dir required for managed & project copies; validate worktree is healthy.
        run_host_git(cwd, &["rev-parse", "--is-inside-work-tree"], None)?;
        let _ = run_host_git(cwd, &["config", "user.name", author_name], None);
        let _ = run_host_git(cwd, &["config", "user.email", author_email], None);
        let _ = run_host_git(cwd, &["config", "core.hooksPath", "/dev/null"], None);
        let sha = run_host_git(cwd, &["rev-parse", "--verify", "HEAD"], None).unwrap_or_default();
        return Ok((sha, true));
    }

    run_host_git(cwd, &["init", "-b", default_branch], None)?;
    run_host_git(cwd, &["config", "user.name", author_name], None)?;
    run_host_git(cwd, &["config", "user.email", author_email], None)?;
    run_host_git(cwd, &["config", "core.hooksPath", "/dev/null"], None)?;
    run_host_git(cwd, &["config", "advice.defaultBranchName", "false"], None)?;

    let gitignore_path = cwd.join(".gitignore");
    if !gitignore_path.exists() {
        std::fs::write(&gitignore_path, ".ea_*\n*.tmp\n.DS_Store\n")?;
    }
    run_host_git(cwd, &["add", "-A"], None)?;
    let has_head = run_host_git(cwd, &["rev-parse", "--verify", "HEAD"], None).is_ok();
    if !has_head {
        run_host_git(
            cwd,
            &["commit", "--allow-empty", "-m", init_commit_message],
            Some((author_name, author_email)),
        )?;
    }
    let sha = run_host_git(cwd, &["rev-parse", "--verify", "HEAD"], None)?;
    Ok((sha, true))
}

impl GatewayState {
    pub(crate) fn workspace_mutex(&self, path: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let key = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.workspace_locks
            .entry(key)
            .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
            .value()
            .clone()
    }

    pub fn resolve_bot_workspace_config(&self, agent_id: &str) -> anyhow::Result<BotWorkspaceConfig> {
        let agent = self.agent_store.get(agent_id).ok().flatten();
        let dept_info = self.departments.bot_department_info(agent_id)?;
        let saved = self
            .departments
            .database()
            .query_row(
                "SELECT workspace_kind, default_project_id, pinned_baseline_ref, author_name, author_email, allow_remote_git, updated_at_ms, updated_by
                 FROM bot_workspace_configs WHERE agent_id=?1",
                [agent_id],
                |r| {
                    let kind_raw: String = r.get(0)?;
                    let kind = WorkspaceKind::from_wire(&kind_raw).unwrap_or(WorkspaceKind::DocumentDir);
                    Ok(BotWorkspaceConfig {
                        agent_id: agent_id.to_string(),
                        workspace_kind: kind,
                        default_project_id: r.get(1)?,
                        pinned_baseline_ref: r.get(2)?,
                        author_name: r.get(3)?,
                        author_email: r.get(4)?,
                        allow_remote_git: r.get::<_, i64>(5)? != 0,
                        updated_at_ms: r.get(6)?,
                        updated_by: r.get(7)?,
                    })
                },
            )
            .optional()?;
        if let Some(cfg) = saved {
            return Ok(cfg);
        }

        let (dept_id, job_code, ws_policy) = match dept_info {
            Some((d, j, p)) => (Some(d), j, p),
            None => (None, "general".to_string(), "shared".to_string()),
        };
        let workspace_kind = if dept_id.is_some() {
            WorkspaceKind::default_for_job(&job_code, &ws_policy)
        } else {
            WorkspaceKind::LegacyShared
        };
        let (author_name, author_email) =
            default_author_for_bot(agent.as_ref().map(|a| a.name.as_str()), &job_code, dept_id.as_deref());
        Ok(BotWorkspaceConfig {
            agent_id: agent_id.to_string(),
            workspace_kind,
            default_project_id: None,
            pinned_baseline_ref: None,
            author_name,
            author_email,
            allow_remote_git: false,
            updated_at_ms: 0,
            updated_by: "system_default".to_string(),
        })
    }

    pub fn upsert_bot_workspace_config(
        &self,
        actor_id: &str,
        config: &BotWorkspaceConfig,
    ) -> anyhow::Result<BotWorkspaceConfig> {
        let now = now_ms();
        let policy = config.workspace_kind.to_workspace_policy();
        let mut c = self.departments.database();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO bot_workspace_configs
             (agent_id, workspace_kind, default_project_id, pinned_baseline_ref, author_name, author_email, allow_remote_git, updated_at_ms, updated_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(agent_id) DO UPDATE SET
               workspace_kind = excluded.workspace_kind,
               default_project_id = excluded.default_project_id,
               pinned_baseline_ref = excluded.pinned_baseline_ref,
               author_name = excluded.author_name,
               author_email = excluded.author_email,
               allow_remote_git = excluded.allow_remote_git,
               updated_at_ms = excluded.updated_at_ms,
               updated_by = excluded.updated_by",
            params![
                config.agent_id,
                config.workspace_kind.as_str(),
                config.default_project_id,
                config.pinned_baseline_ref,
                config.author_name,
                config.author_email,
                i64::from(config.allow_remote_git),
                now,
                actor_id,
            ],
        )?;
        let _ = tx.execute(
            "UPDATE department_bots SET workspace_policy=?1 WHERE agent_id=?2",
            params![policy, config.agent_id],
        )?;
        tx.commit()?;
        let mut out = config.clone();
        out.updated_at_ms = now;
        out.updated_by = actor_id.to_string();
        Ok(out)
    }

    /// Provisions or verifies a session workspace directory according to its resolved `WorkspaceKind`.
    /// Never initializes `.git` or commits inside `LegacyShared` or `DocumentDir` workspaces.
    pub(crate) async fn provision_session_workspace(
        &self,
        meta: &mut SessionMeta,
    ) -> anyhow::Result<()> {
        let Some(agent_id) = meta.agent_id.clone() else {
            return Ok(());
        };
        let cfg = self.resolve_bot_workspace_config(&agent_id)?;
        let kind = if meta.project_id.is_some() {
            WorkspaceKind::AuthorizedProjectCopy
        } else if cfg.workspace_kind == WorkspaceKind::AuthorizedProjectCopy {
            if meta.project_id.is_none() {
                meta.project_id = cfg.default_project_id.clone();
            }
            if meta.project_id.is_some() {
                WorkspaceKind::AuthorizedProjectCopy
            } else {
                WorkspaceKind::ManagedGitRepo
            }
        } else {
            cfg.workspace_kind
        };

        meta.workspace_kind = Some(kind);
        let short_id: String = meta
            .session_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .take(16)
            .collect();
        let branch_name = format!("ea/task-{short_id}");

        let lock = self.workspace_mutex(&meta.cwd);
        let _guard = lock.lock().await;

        match kind {
            WorkspaceKind::DocumentDir => {
                meta.git_initialized = Some(false);
            }
            WorkspaceKind::ManagedGitRepo => {
                let cwd = meta.cwd.clone();
                let author_name = cfg.author_name.clone();
                let author_email = cfg.author_email.clone();
                let (sha, init) = tokio::task::spawn_blocking(move || {
                    ensure_git_repo_initialized(
                        &cwd,
                        &author_name,
                        &author_email,
                        "main",
                        "Initialize managed workspace",
                    )
                })
                .await??;
                meta.git_initialized = Some(init);
                meta.baseline_sha = (!sha.is_empty()).then_some(sha);
                meta.task_branch = Some("main".to_string());
            }
            WorkspaceKind::AuthorizedProjectCopy => {
                let cwd = meta.cwd.clone();
                let author_name = cfg.author_name.clone();
                let author_email = cfg.author_email.clone();
                let branch_clone = branch_name.clone();
                let (sha, init) = tokio::task::spawn_blocking(move || {
                    ensure_git_repo_initialized(
                        &cwd,
                        &author_name,
                        &author_email,
                        &branch_clone,
                        "Project copy baseline",
                    )
                })
                .await??;
                meta.git_initialized = Some(init);
                meta.baseline_sha = (!sha.is_empty()).then_some(sha);
                meta.task_branch = Some(branch_name);
            }
            WorkspaceKind::LegacyShared => {
                // Never auto-run git init or commit inside a legacy shared directory.
                let has_git = meta.cwd.join(".git").exists();
                meta.git_initialized = Some(has_git);
            }
        }

        let now = now_ms();
        self.departments.database().execute(
            "INSERT INTO session_workspace_meta
             (session_id, agent_id, department_id, workspace_kind, git_initialized, default_branch, baseline_sha, task_branch, project_id, author_name, author_email, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(session_id) DO UPDATE SET
               workspace_kind = excluded.workspace_kind,
               git_initialized = excluded.git_initialized,
               baseline_sha = COALESCE(session_workspace_meta.baseline_sha, excluded.baseline_sha),
               task_branch = COALESCE(session_workspace_meta.task_branch, excluded.task_branch),
               project_id = excluded.project_id,
               updated_at_ms = excluded.updated_at_ms",
            params![
                meta.session_id,
                meta.agent_id,
                meta.department_id,
                kind.as_str(),
                i64::from(meta.git_initialized.unwrap_or(false)),
                "main",
                meta.baseline_sha,
                meta.task_branch,
                meta.project_id,
                cfg.author_name,
                cfg.author_email,
                now,
                now,
            ],
        )?;
        Ok(())
    }

    pub fn build_git_push_authz_hook(
        self: &Arc<Self>,
        session_id: String,
    ) -> ea_core::tools::GitPushAuthzFn {
        let weak = Arc::downgrade(self);
        Arc::new(move |repo: &str, target_ref: Option<&str>, new_sha: Option<&str>| {
            let Some(gw) = weak.upgrade() else {
                return Err("gateway shutting down".into());
            };
            verify_and_consume_git_push_approval(&gw, &session_id, repo, target_ref, new_sha)
        })
    }
}

pub fn normalize_branch_ref(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("refs/") {
        trimmed.to_string()
    } else {
        format!("refs/heads/{trimmed}")
    }
}

pub fn is_protected_branch_ref(raw: &str) -> bool {
    let norm = normalize_branch_ref(raw);
    matches!(norm.as_str(), "refs/heads/main" | "refs/heads/master")
        || norm.starts_with("refs/heads/release/")
        || norm.starts_with("refs/heads/hotfix/")
        || norm.starts_with("refs/tags/")
}

/// Server-side verification & atomic single-use consumption of a SHA-bound remote Git push ticket.
pub fn verify_and_consume_git_push_approval(
    state: &GatewayState,
    session_id: &str,
    repo: &str,
    target_ref: Option<&str>,
    new_sha: Option<&str>,
) -> Result<bool, String> {
    let norm_ref = target_ref.map(normalize_branch_ref);
    let now = now_ms();

    let mut conn = state.departments.database();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("approval db lock error: {e}"))?;

    let rows: Vec<(String, String, String, String, String, i64, Option<i64>)> = {
        let mut stmt = tx
            .prepare(
                "SELECT id, repo, target_ref, commit_sha, status, expires_at_ms, consumed_at_ms
                 FROM git_remote_approvals
                 WHERE session_id=?1
                 ORDER BY created_at_ms DESC",
            )
            .map_err(|e| e.to_string())?;
        let iter = stmt
            .query_map([session_id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        iter.filter_map(|r| r.ok()).collect()
    };

    if rows.is_empty() {
        if norm_ref.as_deref().is_some_and(is_protected_branch_ref) {
            return Err("protected_branch_requires_admin_approval".into());
        }
        return Ok(false);
    }

    let matching = rows.iter().find(|(_, r_repo, r_ref, _, _, _, _)| {
        r_repo.eq_ignore_ascii_case(repo)
            && norm_ref
                .as_deref()
                .is_none_or(|nr| normalize_branch_ref(r_ref) == nr)
    });

    let Some((id, _, r_ref, approved_sha, status, expires_at_ms, consumed_at_ms)) = matching else {
        if norm_ref.as_deref().is_some_and(is_protected_branch_ref) {
            return Err("protected_branch_requires_admin_approval".into());
        }
        return Ok(false);
    };

    if status != "approved" {
        return Err(format!("git_push_approval_not_approved:{status}"));
    }
    if consumed_at_ms.is_some() {
        return Err("git_push_approval_already_consumed".into());
    }
    if now > *expires_at_ms {
        return Err("git_push_approval_expired".into());
    }
    if !new_sha.is_some_and(|sha| {
        matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit()) && sha == approved_sha
    }) {
        return Err("git_push_commit_sha_mismatch".into());
    }
    if norm_ref.is_none_or(|nr| normalize_branch_ref(r_ref) != nr) {
        return Err("git_push_target_ref_mismatch".into());
    }

    let updated = tx
        .execute(
            "UPDATE git_remote_approvals
             SET consumed_at_ms=?1
             WHERE id=?2 AND status='approved' AND consumed_at_ms IS NULL AND expires_at_ms >= ?1",
            params![now, id],
        )
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())?;
    if updated != 1 {
        return Err("git_push_approval_race_invalidated".into());
    }
    Ok(true)
}

fn require_bot_manager(
    s: &GatewayState,
    h: &HeaderMap,
    agent_id: &str,
) -> std::result::Result<(PrincipalRecord, ea_protocol::AgentProfile), ApiErr> {
    let caller = signed(s, h)?;
    let agent = s
        .agent_store
        .get(agent_id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "Bot not found"))?;
    if !agent.can_manage_by(&caller) {
        return Err(api_err(StatusCode::FORBIDDEN, "Bot management denied"));
    }
    Ok((caller, agent))
}

async fn get_agent_workspace_config(
    State(s): State<Arc<GatewayState>>,
    AxumPath(agent_id): AxumPath<String>,
    h: HeaderMap,
) -> ApiResult<BotWorkspaceConfig> {
    let _ = signed(&s, &h)?;
    let _agent = s
        .agent_store
        .get(&agent_id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "Bot not found"))?;
    let cfg = s
        .resolve_bot_workspace_config(&agent_id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(cfg))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateWorkspaceConfigReq {
    workspace_kind: WorkspaceKind,
    #[serde(default)]
    default_project_id: Option<String>,
    #[serde(default)]
    pinned_baseline_ref: Option<String>,
    #[serde(default)]
    author_name: Option<String>,
    #[serde(default)]
    author_email: Option<String>,
    #[serde(default)]
    allow_remote_git: Option<bool>,
}

async fn put_agent_workspace_config(
    State(s): State<Arc<GatewayState>>,
    AxumPath(agent_id): AxumPath<String>,
    h: HeaderMap,
    Json(req): Json<UpdateWorkspaceConfigReq>,
) -> ApiResult<BotWorkspaceConfig> {
    let (caller, _agent) = require_bot_manager(&s, &h, &agent_id)?;
    let mut cfg = s
        .resolve_bot_workspace_config(&agent_id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    cfg.workspace_kind = req.workspace_kind;
    cfg.default_project_id = req
        .default_project_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    cfg.pinned_baseline_ref = req
        .pinned_baseline_ref
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(name) = req.author_name.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        cfg.author_name = name;
    }
    if let Some(email) = req.author_email.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        cfg.author_email = email;
    }
    if let Some(remote) = req.allow_remote_git {
        cfg.allow_remote_git = remote;
    }
    let saved = s
        .upsert_bot_workspace_config(&caller.id, &cfg)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    s.notify_permissions_updated(&caller.id, "workspace_config_updated");
    Ok(Json(saved))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct DiagnoseReq {
    #[serde(default)]
    workspace_kind: Option<WorkspaceKind>,
    #[serde(default)]
    job_code: Option<String>,
    #[serde(default)]
    mode: Option<AgentMode>,
    #[serde(default)]
    probe_write: bool,
}

async fn diagnose_ad_hoc(
    State(s): State<Arc<GatewayState>>,
    h: HeaderMap,
    Json(req): Json<DiagnoseReq>,
) -> ApiResult<WorkspaceDiagnosticReport> {
    let caller = signed(&s, &h)?;
    let job_code = req.job_code.unwrap_or_else(|| "dev".into());
    let kind = req
        .workspace_kind
        .unwrap_or_else(|| WorkspaceKind::default_for_job(&job_code, "isolated"));
    let mode = req.mode.unwrap_or(AgentMode::Execute);
    let temp = tempfile::tempdir().map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let (author_name, author_email) = default_author_for_bot(None, &job_code, None);
    let mut git_initialized = false;
    let mut baseline_sha = None;
    let mut branch = None;
    if matches!(
        kind,
        WorkspaceKind::ManagedGitRepo | WorkspaceKind::AuthorizedProjectCopy
    ) {
        let p = temp.path().to_path_buf();
        let an = author_name.clone();
        let ae = author_email.clone();
        let (sha, ok) = tokio::task::spawn_blocking(move || {
            ensure_git_repo_initialized(&p, &an, &ae, "main", "Diagnostic probe baseline")
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        git_initialized = ok;
        baseline_sha = Some(sha);
        branch = Some("main".into());
    }
    let report = run_diagnostic_probe(
        &s,
        DiagnosticTarget {
            label: format!("ad_hoc:{}", caller.id),
            cwd: temp.path().to_path_buf(),
            workspace_kind: kind,
            mode,
            git_initialized,
            branch,
            baseline_sha,
            author_name: Some(author_name),
            author_email: Some(author_email),
            allow_remote_git: false,
            has_gitea_cred: false,
            probe_write: req.probe_write,
        },
    )
    .await;
    Ok(Json(report))
}

async fn diagnose_agent(
    State(s): State<Arc<GatewayState>>,
    AxumPath(agent_id): AxumPath<String>,
    h: HeaderMap,
    Json(req): Json<DiagnoseReq>,
) -> ApiResult<WorkspaceDiagnosticReport> {
    let _caller = signed(&s, &h)?;
    let agent = s
        .agent_store
        .get(&agent_id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "Bot not found"))?;
    let cfg = s
        .resolve_bot_workspace_config(&agent_id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let kind = req.workspace_kind.unwrap_or(cfg.workspace_kind);
    let mode = req.mode.unwrap_or(agent.default_mode);
    let temp = tempfile::tempdir().map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut git_initialized = false;
    let mut baseline_sha = None;
    let mut branch = None;
    if matches!(
        kind,
        WorkspaceKind::ManagedGitRepo | WorkspaceKind::AuthorizedProjectCopy
    ) {
        let p = temp.path().to_path_buf();
        let an = cfg.author_name.clone();
        let ae = cfg.author_email.clone();
        let (sha, ok) = tokio::task::spawn_blocking(move || {
            ensure_git_repo_initialized(&p, &an, &ae, "main", "Agent diagnostic probe baseline")
        })
        .await
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        git_initialized = ok;
        baseline_sha = Some(sha);
        branch = Some("main".into());
    }
    let has_gitea_cred = s.resolve_git_relay_creds(&agent_id).is_some();
    let report = run_diagnostic_probe(
        &s,
        DiagnosticTarget {
            label: format!("agent:{}", agent.handle),
            cwd: temp.path().to_path_buf(),
            workspace_kind: kind,
            mode,
            git_initialized,
            branch,
            baseline_sha,
            author_name: Some(cfg.author_name),
            author_email: Some(cfg.author_email),
            allow_remote_git: cfg.allow_remote_git,
            has_gitea_cred,
            probe_write: req.probe_write,
        },
    )
    .await;
    Ok(Json(report))
}

async fn diagnose_session(
    State(s): State<Arc<GatewayState>>,
    AxumPath(session_id): AxumPath<String>,
    h: HeaderMap,
    Json(req): Json<DiagnoseReq>,
) -> ApiResult<WorkspaceDiagnosticReport> {
    let caller = signed(&s, &h)?;
    let meta = s
        .session_store
        .get(&session_id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "Session not found"))?;
    if !s.can_read_session(&caller, &meta) || !WorkspaceResolver(&s).check(&meta) {
        return Err(api_err(StatusCode::FORBIDDEN, "Session access denied"));
    }
    let cfg = meta
        .agent_id
        .as_deref()
        .and_then(|aid| s.resolve_bot_workspace_config(aid).ok());
    let kind = meta
        .workspace_kind
        .or_else(|| cfg.as_ref().map(|c| c.workspace_kind))
        .unwrap_or(WorkspaceKind::DocumentDir);
    let has_gitea_cred = meta
        .agent_id
        .as_deref()
        .is_some_and(|aid| s.resolve_git_relay_creds(aid).is_some());
    let report = run_diagnostic_probe(
        &s,
        DiagnosticTarget {
            label: format!("session:{session_id}"),
            cwd: meta.cwd.clone(),
            workspace_kind: kind,
            mode: req.mode.unwrap_or(meta.mode),
            git_initialized: meta.git_initialized.unwrap_or_else(|| meta.cwd.join(".git").exists()),
            branch: meta.task_branch.clone(),
            baseline_sha: meta.baseline_sha.clone(),
            author_name: cfg.as_ref().map(|c| c.author_name.clone()),
            author_email: cfg.as_ref().map(|c| c.author_email.clone()),
            allow_remote_git: cfg.as_ref().is_some_and(|c| c.allow_remote_git),
            has_gitea_cred,
            probe_write: req.probe_write,
        },
    )
    .await;
    Ok(Json(report))
}

struct DiagnosticTarget {
    label: String,
    cwd: PathBuf,
    workspace_kind: WorkspaceKind,
    mode: AgentMode,
    git_initialized: bool,
    branch: Option<String>,
    baseline_sha: Option<String>,
    author_name: Option<String>,
    author_email: Option<String>,
    allow_remote_git: bool,
    has_gitea_cred: bool,
    probe_write: bool,
}

async fn run_diagnostic_probe(
    state: &GatewayState,
    target: DiagnosticTarget,
) -> WorkspaceDiagnosticReport {
    let checked_at_ms = now_ms();
    let sbx_status = shell_sandbox_status();
    let require_sandbox = cfg!(target_os = "macos") || cfg!(target_os = "windows");
    let mut checks = Vec::new();
    let mut observed_branch = target.branch.clone();
    let mut observed_sha = target.baseline_sha.clone();

    // Consolidated single sandboxed read-only probe inspecting git, repo state, tmpdir, and toolchain.
    let probe_cmd = "\
echo \"GIT_VER=$(git --version 2>/dev/null | head -n 1)\"; \
echo \"TMP_OK=$(test -d \"$TMPDIR\" && test -w \"$TMPDIR\" && echo 1 || echo 0)\"; \
if [ -d .git ]; then \
  echo \"GIT_REPO=1\"; \
  echo \"GIT_HEAD=$(git rev-parse --short HEAD 2>/dev/null || echo none)\"; \
  echo \"GIT_BRANCH=$(git symbolic-ref --short HEAD 2>/dev/null || echo detached)\"; \
  echo \"GIT_DIRTY=$(git status --porcelain 2>/dev/null | wc -l | tr -d ' ')\"; \
else \
  echo \"GIT_REPO=0\"; \
fi; \
for tool in cargo rustc node npm python3; do \
  if command -v $tool >/dev/null 2>&1; then echo \"TOOL_$tool=1\"; else echo \"TOOL_$tool=0\"; fi; \
done";

    let probe_req = ShellExecRequest {
        call_id: format!("diag_{}", uuid::Uuid::new_v4().simple()),
        command: probe_cmd.to_string(),
        workspace_cwd: target.cwd.clone(),
        data_dir: state.data_dir.clone(),
        timeout: Duration::from_secs(15),
        extra_read_dirs: Vec::new(),
        require_sandbox,
        read_only: true,
        sandbox_exec_override: None,
    };

    let (sandbox_enforced, probe_output) = match run_sandboxed_shell(
        probe_req,
        None,
        None,
        CancellationToken::new(),
    )
    .await
    {
        Ok(res) => {
            let enforced = res.sandbox_mode != "unsandboxed" || !require_sandbox;
            checks.push(WorkspaceDiagnosticCheck {
                id: "sandbox".into(),
                label: "Sandbox Runtime".into(),
                status: if res.exit_code == 0 && enforced {
                    "pass".into()
                } else {
                    "fail".into()
                },
                detail: format!("mode={}, exit_code={}", res.sandbox_mode, res.exit_code),
                remediation: if res.exit_code == 0 {
                    None
                } else {
                    Some("Verify host sandbox binary and directory permissions".into())
                },
            });
            (enforced, res.llm_output)
        }
        Err(err) => {
            checks.push(WorkspaceDiagnosticCheck {
                id: "sandbox".into(),
                label: "Sandbox Runtime".into(),
                status: "fail".into(),
                detail: format!("{sbx_status}: {err}"),
                remediation: Some("Mandatory OS sandbox unavailable on daemon host".into()),
            });
            (false, String::new())
        }
    };

    let line_val = |prefix: &str| -> Option<String> {
        probe_output
            .lines()
            .find_map(|l| l.trim().strip_prefix(prefix).map(|v| v.trim().to_string()))
    };

    if let Some(ver) = line_val("GIT_VER=") {
        let git_ok = ver.contains("git version");
        checks.push(WorkspaceDiagnosticCheck {
            id: "git_binary".into(),
            label: "Git CLI".into(),
            status: if git_ok { "pass".into() } else { "fail".into() },
            detail: ver,
            remediation: if git_ok {
                None
            } else {
                Some("Install Git CLI on the daemon host".into())
            },
        });
    } else {
        checks.push(WorkspaceDiagnosticCheck {
            id: "git_binary".into(),
            label: "Git CLI".into(),
            status: "fail".into(),
            detail: "probe did not return git version".into(),
            remediation: Some("Install Git CLI on the daemon host".into()),
        });
    }

    let tmp_ok = line_val("TMP_OK=").as_deref() == Some("1");
    checks.push(WorkspaceDiagnosticCheck {
        id: "tmpdir".into(),
        label: "Isolated Temp Directory".into(),
        status: if tmp_ok { "pass".into() } else { "fail".into() },
        detail: if tmp_ok { "writable".into() } else { "not writable".into() },
        remediation: None,
    });

    let repo_found = line_val("GIT_REPO=").as_deref() == Some("1") || target.git_initialized;
    if let Some(b) = line_val("GIT_BRANCH=").filter(|s| !s.is_empty()) {
        observed_branch = Some(b);
    }
    if observed_sha.is_none() {
        observed_sha = line_val("GIT_HEAD=").filter(|s| s != "none" && !s.is_empty());
    }
    let dirty_count = line_val("GIT_DIRTY=").unwrap_or_else(|| "0".into());
    let repo_status = match target.workspace_kind {
        WorkspaceKind::DocumentDir => "pass",
        WorkspaceKind::LegacyShared => {
            if repo_found { "pass" } else { "warn" }
        }
        WorkspaceKind::ManagedGitRepo | WorkspaceKind::AuthorizedProjectCopy => {
            if repo_found { "pass" } else { "fail" }
        }
    };
    checks.push(WorkspaceDiagnosticCheck {
        id: "repo_state".into(),
        label: "Repository State".into(),
        status: repo_status.into(),
        detail: format!(
            "kind={}, git_repo={}, branch={}, head={}, dirty_entries={}",
            target.workspace_kind.as_str(),
            repo_found,
            observed_branch.as_deref().unwrap_or("-"),
            observed_sha.as_deref().unwrap_or("-"),
            dirty_count
        ),
        remediation: if repo_status == "fail" {
            Some("Provision session workspace to initialize managed Git repository".into())
        } else if repo_status == "warn" {
            Some("Legacy shared directory has no managed Git repository; consider migrating".into())
        } else {
            None
        },
    });

    let available_tools: Vec<&str> = ["cargo", "rustc", "node", "npm", "python3"]
        .into_iter()
        .filter(|tool| line_val(&format!("TOOL_{tool}=")).as_deref() == Some("1"))
        .collect();
    checks.push(WorkspaceDiagnosticCheck {
        id: "toolchain".into(),
        label: "Build & Test Toolchains".into(),
        status: if available_tools.is_empty() { "warn".into() } else { "pass".into() },
        detail: if available_tools.is_empty() {
            "none detected in PATH".into()
        } else {
            available_tools.join(", ")
        },
        remediation: None,
    });

    checks.push(WorkspaceDiagnosticCheck {
        id: "remote_git_authz".into(),
        label: "Remote Git Relay".into(),
        status: if !target.allow_remote_git || target.has_gitea_cred {
            "pass".into()
        } else {
            "warn".into()
        },
        detail: if target.allow_remote_git && !target.has_gitea_cred {
            "remote git enabled without configured department credential".into()
        } else if target.allow_remote_git {
            "configured and gated via host Git relay".into()
        } else {
            "local-only (remote push disabled)".into()
        },
        remediation: None,
    });

    if target.probe_write && target.mode == AgentMode::Execute {
        if let Ok(ephemeral) = tempfile::tempdir() {
            let mut write_ok = false;
            if let Ok(req) = ensure_git_repo_initialized(
                ephemeral.path(),
                target.author_name.as_deref().unwrap_or("Diagnostic Bot"),
                target.author_email.as_deref().unwrap_or("diag@local"),
                "main",
                "probe",
            ) {
                let _ = req;
                let w_req = ShellExecRequest {
                    call_id: format!("diagw_{}", uuid::Uuid::new_v4().simple()),
                    command: "echo ok > probe.txt && git add probe.txt && git commit -m probe_write && git log -n 1 --oneline".into(),
                    workspace_cwd: ephemeral.path().to_path_buf(),
                    data_dir: state.data_dir.clone(),
                    timeout: Duration::from_secs(15),
                    extra_read_dirs: Vec::new(),
                    require_sandbox,
                    read_only: false,
                    sandbox_exec_override: None,
                };
                if let Ok(res) =
                    run_sandboxed_shell(w_req, None, None, CancellationToken::new()).await
                {
                    write_ok = res.exit_code == 0;
                }
            }
            checks.push(WorkspaceDiagnosticCheck {
                id: "ephemeral_write_probe".into(),
                label: "Sandboxed Git Commit Probe".into(),
                status: if write_ok { "pass".into() } else { "fail".into() },
                detail: if write_ok {
                    "ephemeral copy commit succeeded without touching real workspace".into()
                } else {
                    "ephemeral copy commit failed".into()
                },
                remediation: None,
            });
        }
    }

    let overall_status = if checks.iter().any(|c| c.status == "fail") {
        "fail"
    } else if checks.iter().any(|c| c.status == "warn") {
        "warn"
    } else {
        "pass"
    }
    .to_string();

    let mode_label = match target.mode {
        AgentMode::Plan => "plan",
        AgentMode::Execute => "execute",
    }
    .to_string();

    let mut report_lines = vec![
        format!("EnterpriseAgent Workspace Diagnostics ({})", target.label),
        format!(
            "overall={} kind={} mode={} sandbox={} git_initialized={} branch={} sha={}",
            overall_status,
            target.workspace_kind.as_str(),
            mode_label,
            sandbox_enforced,
            repo_found,
            observed_branch.as_deref().unwrap_or("-"),
            observed_sha.as_deref().unwrap_or("-")
        ),
    ];
    for c in &checks {
        report_lines.push(format!("[{}] {}: {}", c.status.to_uppercase(), c.id, c.detail));
    }
    let copyable_report = sanitize_diagnostic_text(&report_lines.join("\n"));

    WorkspaceDiagnosticReport {
        checked_at_ms,
        workspace_kind: target.workspace_kind,
        mode: mode_label,
        sandbox_enforced,
        git_initialized: repo_found,
        branch: observed_branch,
        baseline_sha: observed_sha,
        author_name: target.author_name,
        author_email: target.author_email,
        overall_status,
        checks,
        copyable_report,
    }
}

fn sanitize_diagnostic_text(raw: &str) -> String {
    let mut out = raw.to_string();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let hs = home.to_string_lossy();
        if !hs.is_empty() {
            out = out.replace(hs.as_ref(), "$HOST_HOME");
        }
    }
    out
}

fn is_secret_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        ".env.example" | ".env.sample" | ".env.template" | ".npmrc.example"
    ) {
        return false;
    }
    lower == ".env"
        || lower.starts_with(".env.")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.ends_with(".p12")
        || lower.ends_with(".pfx")
        || lower.starts_with("id_rsa")
        || lower.starts_with("id_ed25519")
        || lower == ".npmrc"
        || lower == ".pypirc"
        || lower == ".netrc"
}

fn scan_directory_stats(
    root: &Path,
    rel: &Path,
    file_count: &mut usize,
    total_bytes: &mut u64,
    samples: &mut Vec<String>,
) -> anyhow::Result<()> {
    if !root.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(root.join(rel))? {
        let e = entry?;
        let name = e.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git" || name_str.starts_with(".ea_") || is_secret_filename(&name_str) {
            continue;
        }
        let ft = e.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let child_rel = rel.join(&name);
        if ft.is_dir() {
            scan_directory_stats(root, &child_rel, file_count, total_bytes, samples)?;
        } else if ft.is_file() {
            *file_count += 1;
            *total_bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            if samples.len() < 12 {
                samples.push(child_rel.to_string_lossy().to_string());
            }
        }
    }
    Ok(())
}

fn copy_directory_non_secret(src: &Path, dst: &Path, rel: &Path) -> anyhow::Result<usize> {
    if !src.exists() {
        return Ok(0);
    }
    let mut copied = 0usize;
    std::fs::create_dir_all(dst.join(rel))?;
    for entry in std::fs::read_dir(src.join(rel))? {
        let e = entry?;
        let name = e.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".git" || name_str.starts_with(".ea_") || is_secret_filename(&name_str) {
            continue;
        }
        let ft = e.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let child_rel = rel.join(&name);
        if ft.is_dir() {
            copied += copy_directory_non_secret(src, dst, &child_rel)?;
        } else if ft.is_file() {
            std::fs::copy(src.join(&child_rel), dst.join(&child_rel))?;
            copied += 1;
        }
    }
    Ok(copied)
}

fn count_active_agent_sessions(state: &GatewayState, agent_id: &str) -> usize {
    let mut count = 0usize;
    for entry in state.sessions.iter() {
        let meta = entry.meta.lock();
        if meta.agent_id.as_deref() == Some(agent_id) && entry.is_turn_active() {
            count += 1;
        }
    }
    count
}

async fn migration_preview(
    State(s): State<Arc<GatewayState>>,
    AxumPath(agent_id): AxumPath<String>,
    h: HeaderMap,
) -> ApiResult<LegacyWorkspaceMigrationPreview> {
    let (_caller, agent) = require_bot_manager(&s, &h, &agent_id)?;
    let (legacy_dir, _) = s
        .resolve_team_bot_shared_workspace(&agent)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    let has_git_dir = legacy_dir.join(".git").exists();
    let mut file_count = 0usize;
    let mut total_bytes = 0u64;
    let mut sample_files = Vec::new();
    let dir_clone = legacy_dir.clone();
    let (fc, tb, sf) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        scan_directory_stats(&dir_clone, Path::new(""), &mut file_count, &mut total_bytes, &mut sample_files)?;
        Ok((file_count, total_bytes, sample_files))
    })
    .await
    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let active_session_count = count_active_agent_sessions(&s, &agent_id);
    let can_migrate = active_session_count == 0;
    let blocked_reason = (!can_migrate).then(|| {
        format!("{active_session_count} active session(s) running; drain before switching workspace")
    });
    let label = legacy_dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| agent_id.clone());

    Ok(Json(LegacyWorkspaceMigrationPreview {
        agent_id,
        legacy_path_label: label,
        file_count: fc,
        total_bytes: tb,
        sample_files: sf,
        has_git_dir,
        active_session_count,
        can_migrate,
        blocked_reason,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MigrateReq {
    #[serde(default)]
    target_kind: Option<WorkspaceKind>,
    #[serde(default)]
    confirm_switch: bool,
    #[serde(default)]
    force_drain: bool,
    #[serde(default)]
    rollback: bool,
}

async fn migrate_legacy(
    State(s): State<Arc<GatewayState>>,
    AxumPath(agent_id): AxumPath<String>,
    h: HeaderMap,
    Json(req): Json<MigrateReq>,
) -> ApiResult<LegacyWorkspaceMigrationResult> {
    let (caller, agent) = require_bot_manager(&s, &h, &agent_id)?;
    let mut cfg = s
        .resolve_bot_workspace_config(&agent_id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if req.rollback {
        cfg.workspace_kind = WorkspaceKind::LegacyShared;
        s.upsert_bot_workspace_config(&caller.id, &cfg)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        return Ok(Json(LegacyWorkspaceMigrationResult {
            agent_id,
            target_workspace_kind: WorkspaceKind::LegacyShared,
            copied_files: 0,
            backup_id: "rollback".into(),
            switched: true,
            legacy_preserved: true,
        }));
    }

    let target = req.target_kind.unwrap_or(WorkspaceKind::ManagedGitRepo);
    if target == WorkspaceKind::LegacyShared {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "Target workspace_kind must be an isolated workspace kind",
        ));
    }

    let active_sessions = count_active_agent_sessions(&s, &agent_id);
    if active_sessions > 0 && !req.force_drain && req.confirm_switch {
        return Err(api_err(
            StatusCode::CONFLICT,
            format!("Cannot switch while {active_sessions} active session(s) are running"),
        ));
    }

    let (legacy_dir, _) = s
        .resolve_team_bot_shared_workspace(&agent)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    let lock = s.workspace_mutex(&legacy_dir);
    let _guard = lock.lock().await;

    let backup_id = format!("mig_{}_{}", now_ms(), &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let agent_hash = blake3::hash(agent_id.as_bytes()).to_hex().to_string();
    let backup_dir = s
        .data_dir
        .join("workspaces")
        .join("backups")
        .join(&agent_hash)
        .join(&backup_id);
    let staged_dir = s
        .data_dir
        .join("workspaces")
        .join("department_migrated")
        .join(&agent_hash)
        .join(&backup_id);

    let legacy_clone = legacy_dir.clone();
    let backup_clone = backup_dir.clone();
    let staged_clone = staged_dir.clone();
    let author_name = cfg.author_name.clone();
    let author_email = cfg.author_email.clone();
    let init_git = target == WorkspaceKind::ManagedGitRepo;

    let copied_files = tokio::task::spawn_blocking(move || -> anyhow::Result<usize> {
        let count = copy_directory_non_secret(&legacy_clone, &backup_clone, Path::new(""))?;
        let _ = copy_directory_non_secret(&legacy_clone, &staged_clone, Path::new(""))?;
        if init_git {
            let _ = ensure_git_repo_initialized(
                &staged_clone,
                &author_name,
                &author_email,
                "main",
                "Migrated from legacy shared workspace",
            )?;
        }
        Ok(count)
    })
    .await
    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut switched = false;
    if req.confirm_switch {
        cfg.workspace_kind = target;
        s.upsert_bot_workspace_config(&caller.id, &cfg)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        switched = true;
    }

    let _ = s.audit_store.record(
        &format!("bot:{agent_id}"),
        &caller.id,
        "workspace_migration",
        target.as_str(),
        if switched { "switched" } else { "staged_backup" },
        &format!("backup={backup_id}, copied_files={copied_files}, legacy_preserved=true"),
    );

    Ok(Json(LegacyWorkspaceMigrationResult {
        agent_id,
        target_workspace_kind: target,
        copied_files,
        backup_id,
        switched,
        legacy_preserved: legacy_dir.exists(),
    }))
}

fn load_approval_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<GitRemoteApprovalView> {
    Ok(GitRemoteApprovalView {
        id: r.get(0)?,
        session_id: r.get(1)?,
        agent_id: r.get(2)?,
        department_id: r.get(3)?,
        requester_id: r.get(4)?,
        job_code: r.get(5)?,
        repo: r.get(6)?,
        target_ref: r.get(7)?,
        baseline_sha: r.get(8)?,
        commit_sha: r.get(9)?,
        diff_summary: r.get(10)?,
        status: r.get(11)?,
        expires_at_ms: r.get(12)?,
        decided_by: r.get(13)?,
        decided_at_ms: r.get(14)?,
        consumed_at_ms: r.get(15)?,
        reason: r.get(16)?,
        created_at_ms: r.get(17)?,
    })
}

async fn list_git_remote_approvals(
    State(s): State<Arc<GatewayState>>,
    AxumPath(session_id): AxumPath<String>,
    h: HeaderMap,
) -> ApiResult<Vec<GitRemoteApprovalView>> {
    let caller = signed(&s, &h)?;
    let meta = s
        .session_store
        .get(&session_id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "Session not found"))?;
    if !s.can_read_session(&caller, &meta) || !WorkspaceResolver(&s).check(&meta) {
        return Err(api_err(StatusCode::FORBIDDEN, "Session access denied"));
    }
    let conn = s.departments.database();
    let mut stmt = conn
        .prepare(
            "SELECT id, session_id, agent_id, department_id, requester_id, job_code, repo, target_ref, baseline_sha, commit_sha, diff_summary, status, expires_at_ms, decided_by, decided_at_ms, consumed_at_ms, reason, created_at_ms
             FROM git_remote_approvals WHERE session_id=?1 ORDER BY created_at_ms DESC",
        )
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let rows = stmt
        .query_map([&session_id], load_approval_row)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(rows))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateGitApprovalReq {
    repo: String,
    target_ref: String,
    #[serde(default)]
    baseline_sha: String,
    commit_sha: String,
    #[serde(default)]
    diff_summary: String,
    #[serde(default)]
    expires_in_secs: Option<i64>,
}

async fn create_git_remote_approval(
    State(s): State<Arc<GatewayState>>,
    AxumPath(session_id): AxumPath<String>,
    h: HeaderMap,
    Json(req): Json<CreateGitApprovalReq>,
) -> ApiResult<GitRemoteApprovalView> {
    let caller = signed(&s, &h)?;
    let meta = s
        .session_store
        .get(&session_id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "Session not found"))?;
    if !s.can_read_session(&caller, &meta) || !WorkspaceResolver(&s).check(&meta) {
        return Err(api_err(StatusCode::FORBIDDEN, "Session access denied"));
    }
    if req.repo.trim().is_empty() || req.target_ref.trim().is_empty() || req.commit_sha.trim().is_empty() {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "repo, target_ref, and commit_sha are required",
        ));
    }

    let agent_id = meta.agent_id.clone().unwrap_or_default();
    let dept_id = meta.department_id.clone().unwrap_or_default();
    let job_code = s
        .departments
        .job_code_of(&agent_id)
        .ok()
        .flatten()
        .unwrap_or_else(|| "general".into());
    let now = now_ms();
    let ttl_secs = req.expires_in_secs.unwrap_or(900).clamp(1, 3600);
    let expires_at_ms = now + ttl_secs * 1000;
    let id = format!("grapr_{}", uuid::Uuid::new_v4().simple());
    let target_ref = normalize_branch_ref(&req.target_ref);

    let view = GitRemoteApprovalView {
        id: id.clone(),
        session_id: session_id.clone(),
        agent_id,
        department_id: dept_id,
        requester_id: caller.id.clone(),
        job_code,
        repo: req.repo.trim().to_string(),
        target_ref,
        baseline_sha: if req.baseline_sha.trim().is_empty() {
            meta.baseline_sha.clone().unwrap_or_default()
        } else {
            req.baseline_sha.trim().to_string()
        },
        commit_sha: req.commit_sha.trim().to_string(),
        diff_summary: req.diff_summary.chars().take(2000).collect(),
        status: "pending".into(),
        expires_at_ms,
        decided_by: None,
        decided_at_ms: None,
        consumed_at_ms: None,
        reason: None,
        created_at_ms: now,
    };

    s.departments
        .database()
        .execute(
            "INSERT INTO git_remote_approvals
             (id, session_id, agent_id, department_id, requester_id, job_code, repo, target_ref, baseline_sha, commit_sha, diff_summary, status, expires_at_ms, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                view.id,
                view.session_id,
                view.agent_id,
                view.department_id,
                view.requester_id,
                view.job_code,
                view.repo,
                view.target_ref,
                view.baseline_sha,
                view.commit_sha,
                view.diff_summary,
                view.status,
                view.expires_at_ms,
                view.created_at_ms,
            ],
        )
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    Ok(Json(view))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecideGitApprovalReq {
    action: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    allow_protected_branch: bool,
    #[serde(default)]
    override_expires_at_ms: Option<i64>,
}

async fn decide_git_remote_approval(
    State(s): State<Arc<GatewayState>>,
    AxumPath((session_id, approval_id)): AxumPath<(String, String)>,
    h: HeaderMap,
    Json(req): Json<DecideGitApprovalReq>,
) -> ApiResult<GitRemoteApprovalView> {
    let caller = signed(&s, &h)?;
    let row = s
        .departments
        .database()
        .query_row(
            "SELECT id, session_id, agent_id, department_id, requester_id, job_code, repo, target_ref, baseline_sha, commit_sha, diff_summary, status, expires_at_ms, decided_by, decided_at_ms, consumed_at_ms, reason, created_at_ms
             FROM git_remote_approvals WHERE id=?1 AND session_id=?2",
            params![approval_id, session_id],
            load_approval_row,
        )
        .optional()
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "Remote Git approval not found"))?;

    let is_admin = caller.system_role == SystemRole::SystemAdmin
        || (!row.department_id.is_empty()
            && s.departments.is_department_admin(&row.department_id, &caller));
    let can_approve = is_admin
        || s.agent_store
            .get(&row.agent_id)
            .ok()
            .flatten()
            .is_some_and(|a| a.can_approve(&caller.id));
    if !can_approve {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "Remote Git approval requires approver or administrator permission",
        ));
    }

    let next_status = match req.action.as_str() {
        "approve" => {
            if is_protected_branch_ref(&row.target_ref) {
                if !is_admin
                    || !req.allow_protected_branch
                    || req.reason.as_deref().map(str::trim).unwrap_or("").is_empty()
                {
                    return Err(api_err(
                        StatusCode::FORBIDDEN,
                        "Protected branch pushes require department/system admin explicit override with reason",
                    ));
                }
            }
            "approved"
        }
        "reject" => "rejected",
        "revoke" => "revoked",
        _ => return Err(api_err(StatusCode::BAD_REQUEST, "Unsupported decision action")),
    };

    let now = now_ms();
    let new_expires = req.override_expires_at_ms.unwrap_or(row.expires_at_ms);
    s.departments
        .database()
        .execute(
            "UPDATE git_remote_approvals
             SET status=?1, decided_by=?2, decided_at_ms=?3, reason=?4, expires_at_ms=?5
             WHERE id=?6",
            params![
                next_status,
                caller.id,
                now,
                req.reason.clone().or(row.reason.clone()),
                new_expires,
                row.id,
            ],
        )
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let updated = s
        .departments
        .database()
        .query_row(
            "SELECT id, session_id, agent_id, department_id, requester_id, job_code, repo, target_ref, baseline_sha, commit_sha, diff_summary, status, expires_at_ms, decided_by, decided_at_ms, consumed_at_ms, reason, created_at_ms
             FROM git_remote_approvals WHERE id=?1",
            [&row.id],
            load_approval_row,
        )
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let _ = s.audit_store.record(
        &session_id,
        &caller.id,
        "git_remote_approval",
        &json!({"repo": updated.repo, "ref": updated.target_ref, "sha": updated.commit_sha}).to_string(),
        next_status,
        updated.reason.as_deref().unwrap_or(""),
    );

    Ok(Json(updated))
}
