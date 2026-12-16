//! Stage D (§8.3) Integration Tests:
//! Default dev Bot managed Git repo lifecycle & restart persistence,
//! QA independent project copy + safe dotfiles + multi-file conflict/publish,
//! Legacy shared workspace safety + explicit backup/drain/migration/rollback,
//! Plan/Viewer read-only Git inspection, Seatbelt sentinel denials & fail-closed,
//! and SHA-bound remote Git push approval / expiry / SHA-change / revocation / protected branch.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::{Router, response::IntoResponse};
use ea_gateway::{
    GatewayState, build_router, workspace_provisioner::verify_and_consume_git_push_approval,
};
use ea_protocol::{
    AgentMode, BotAccessRole, BotWorkspaceConfig, DepartmentProjectView,
    LegacyWorkspaceMigrationPreview, LegacyWorkspaceMigrationResult, ProjectChangeSetPreview,
    ProjectPublishResult, ProviderConfig, SessionMeta, WorkspaceDiagnosticReport, WorkspaceKind,
};
use ea_sandbox::git_relay::{GitRelay, GitRelayConfig};
use ea_sandbox::{SandboxError, ShellExecRequest, run_sandboxed_shell};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

async fn start_gateway(state: Arc<GatewayState>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
    format!("http://{addr}")
}

fn signed_client(state: &GatewayState, principal_id: &str) -> Client {
    let auth = state
        .agent_store
        .create_auth_session(principal_id, false, "session_token")
        .unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-ea-session-token", auth.session_token.parse().unwrap());
    Client::builder()
        .no_proxy()
        .default_headers(headers)
        .build()
        .unwrap()
}

async fn setup_eng_dept(
    sys: &Client,
    base: &str,
    workspace_kind: Option<WorkspaceKind>,
    job_code: &str,
) -> (String, String, String) {
    let dept: Value = sys
        .post(format!("{base}/api/departments"))
        .json(&json!({ "name": "Engineering", "owner_principal_id": "usr_alice" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let dept_id = dept["id"].as_str().unwrap().to_string();

    let mut placement = json!({
        "department_id": dept_id,
        "expected_revision": 1,
        "job_code": job_code,
        "workspace_policy": workspace_kind
            .unwrap_or(WorkspaceKind::ManagedGitRepo)
            .to_workspace_policy()
    });
    if let Some(kind) = workspace_kind {
        placement["workspace_kind"] = json!(kind);
    }

    let dev_bot: Value = sys
        .post(format!("{base}/api/agents"))
        .json(&json!({
            "kind": "team_bot",
            "name": "Dev Engineer",
            "handle": format!("dev_{}", &uuid::Uuid::new_v4().simple().to_string()[..6]),
            "role": "Software Engineer",
            "instructions": "Develop and test cleanly.",
            "published": true,
            "visibility": "organization",
            "default_mode": "execute",
            "default_security": "full_auto",
            "placement": placement
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let dev_id = dev_bot["id"].as_str().unwrap().to_string();

    let qa_bot: Value = sys
        .post(format!("{base}/api/agents"))
        .json(&json!({
            "kind": "team_bot",
            "name": "QA Verifier",
            "handle": format!("qa_{}", &uuid::Uuid::new_v4().simple().to_string()[..6]),
            "role": "QA Engineer",
            "instructions": "Independently verify patches.",
            "published": true,
            "visibility": "organization",
            "default_mode": "execute",
            "default_security": "full_auto",
            "placement": {
                "department_id": dept_id,
                "expected_revision": 2,
                "job_code": "qa",
                "workspace_policy": "isolated"
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let qa_id = qa_bot["id"].as_str().unwrap().to_string();

    sys.put(format!("{base}/api/departments/{dept_id}/leader"))
        .json(&json!({ "expected_revision": 3, "agent_id": dev_id, "reason": "Stage D setup" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    sys.put(format!("{base}/api/departments/{dept_id}/members/usr_bob"))
        .json(&json!({
            "expected_revision": 4,
            "role": "member",
            "active": true,
            "is_primary": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    sys.patch(format!("{base}/api/departments/{dept_id}"))
        .json(&json!({ "expected_revision": 5, "status": "active" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    for bot_id in [&dev_id, &qa_id] {
        sys.post(format!("{base}/api/agents/{bot_id}/publish"))
            .json(&json!({ "published": true, "promote_to_team": true }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }

    (dept_id, dev_id, qa_id)
}

#[tokio::test]
async fn default_dev_bot_git_lifecycle_and_restart_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let base = start_gateway(state.clone()).await;

    let sys = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let (_dept_id, dev_id, _qa_id) = setup_eng_dept(&sys, &base, None, "dev").await;

    let ws_cfg: BotWorkspaceConfig = sys
        .get(format!("{base}/api/agents/{dev_id}/workspace-config"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ws_cfg.workspace_kind, WorkspaceKind::ManagedGitRepo);

    let sess: SessionMeta = bob
        .post(format!("{base}/api/agents/{dev_id}/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sess.workspace_kind, Some(WorkspaceKind::ManagedGitRepo));
    assert_eq!(sess.git_initialized, Some(true));
    assert_eq!(sess.task_branch.as_deref(), Some("main"));
    assert!(sess.baseline_sha.as_ref().is_some_and(|s| !s.is_empty()));
    assert!(sess.cwd.join(".git").is_dir());

    // Run real sandboxed git lifecycle inside the provisioned dev repo
    let mut req = ShellExecRequest::simple(
        "dev_git_lifecycle",
        "git status --short && \
         printf '#!/bin/sh\\necho BUILD_TEST_OK\\n' > run_check.sh && \
         chmod +x run_check.sh && \
         git diff --no-index /dev/null run_check.sh || true && \
         sh ./run_check.sh && \
         git add run_check.sh && \
         git commit -m 'feat: add check script' && \
         git log -n 2 --oneline && \
         echo 'uncommitted wip' > wip.txt",
        sess.cwd.clone(),
        dir.path().to_path_buf(),
        Duration::from_secs(20),
    );
    req.require_sandbox = cfg!(target_os = "macos") || cfg!(target_os = "windows");
    let res = run_sandboxed_shell(req, None, None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.exit_code, 0, "git lifecycle failed: {}", res.llm_output);
    assert!(res.llm_output.contains("BUILD_TEST_OK"));
    assert!(res.llm_output.contains("feat: add check script"));
    assert!(sess.cwd.join("wip.txt").exists());

    // Consolidated workspace diagnostic endpoint must pass cleanly without mutating real repo
    let diag: WorkspaceDiagnosticReport = bob
        .post(format!("{base}/api/sessions/{}/workspace/diagnose", sess.session_id))
        .json(&json!({ "probe_write": true }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(diag.overall_status, "pass", "diag: {diag:?}");
    assert!(diag.git_initialized);
    if cfg!(target_os = "macos") {
        assert!(diag.sandbox_enforced);
    }

    // Drop gateway & re-open from same data_dir to verify restart persistence
    drop(state);
    let restarted = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    let loaded = restarted
        .session_store
        .get(&sess.session_id)
        .unwrap()
        .expect("session survives restart");
    assert_eq!(loaded.workspace_kind, Some(WorkspaceKind::ManagedGitRepo));
    assert_eq!(loaded.git_initialized, Some(true));
    assert_eq!(loaded.baseline_sha, sess.baseline_sha);
    assert_eq!(
        std::fs::read_to_string(loaded.cwd.join("wip.txt")).unwrap().trim(),
        "uncommitted wip"
    );
    let log_out = std::process::Command::new("git")
        .args(["log", "-n", "1", "--pretty=%s"])
        .current_dir(&loaded.cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&log_out.stdout).trim(),
        "feat: add check script"
    );
}

#[tokio::test]
async fn qa_bot_independent_project_copy_and_multifile_publish_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let proj_parent = tempfile::tempdir().unwrap();
    let proj_root = proj_parent.path().join("core-app");
    std::fs::create_dir_all(proj_root.join("src")).unwrap();
    std::fs::write(proj_root.join("README.md"), "# Core App\n").unwrap();
    std::fs::write(proj_root.join("src/app.txt"), "v1\n").unwrap();
    std::fs::write(proj_root.join(".gitignore"), "*.log\n").unwrap();
    std::fs::write(proj_root.join(".env"), "TOP_SECRET_KEY=never_copy\n").unwrap();
    let proj_root_canon = dunce::canonicalize(&proj_root).unwrap();

    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    {
        let mut cfg = state.config.write();
        cfg.provider = ProviderConfig::mock_default();
        cfg.workspace_roots = vec![proj_root_canon.clone()];
    }
    let base = start_gateway(state.clone()).await;

    let sys = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let (dept_id, dev_id, qa_id) = setup_eng_dept(&sys, &base, None, "dev").await;

    let roots: Vec<Value> = sys
        .get(format!("{base}/api/project-roots"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(roots.len(), 1);
    let resource_id = roots[0]["resource_id"].as_str().unwrap().to_string();

    let created: Value = sys
        .post(format!("{base}/api/departments/{dept_id}/projects"))
        .json(&json!({
            "resource_id": resource_id,
            "name": "Core App",
            "write_policy": "publish_via_copy",
            "agents": [&dev_id],
            "members": [
                { "principal_id": "usr_alice", "role": "owner" },
                { "principal_id": "usr_bob", "role": "editor" }
            ]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let project_id = created["project_id"].as_str().unwrap().to_string();

    // Admin updates allowed bots to include QA bot cleanly via PATCH /api/projects/{id}
    sys.patch(format!("{base}/api/projects/{project_id}"))
        .json(&json!({ "allowed_bots": [&dev_id, &qa_id] }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let listed: Vec<DepartmentProjectView> = bob
        .get(format!("{base}/api/departments/{dept_id}/projects"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "Core App");

    // Dev & QA each open an independent AuthorizedProjectCopy session
    let dev_sess: SessionMeta = bob
        .post(format!("{base}/api/agents/{dev_id}/sessions"))
        .json(&json!({ "project_id": project_id }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let qa_sess: SessionMeta = sys
        .post(format!("{base}/api/agents/{qa_id}/sessions"))
        .json(&json!({ "project_id": project_id }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_ne!(dev_sess.cwd, proj_root_canon);
    assert_ne!(qa_sess.cwd, proj_root_canon);
    assert_ne!(dev_sess.cwd, qa_sess.cwd);
    assert_eq!(
        dev_sess.workspace_kind,
        Some(WorkspaceKind::AuthorizedProjectCopy)
    );
    assert_eq!(
        qa_sess.workspace_kind,
        Some(WorkspaceKind::AuthorizedProjectCopy)
    );
    // Standalone .git dir (NOT a gitdir worktree pointer) & safe dotfiles included, .env excluded
    assert!(dev_sess.cwd.join(".git").is_dir());
    assert!(dev_sess.cwd.join(".gitignore").is_file());
    assert!(!dev_sess.cwd.join(".env").exists());
    assert!(!qa_sess.cwd.join(".env").exists());

    // Multi-file mutations in dev copy (add + modify + delete) keep root & QA untouched
    std::fs::write(dev_sess.cwd.join("src/new_mod.rs"), "pub fn ok() {}\n").unwrap();
    std::fs::write(dev_sess.cwd.join("src/app.txt"), "v2-dev\n").unwrap();
    std::fs::remove_file(dev_sess.cwd.join("README.md")).unwrap();

    assert!(proj_root_canon.join("README.md").exists());
    assert!(!proj_root_canon.join("src/new_mod.rs").exists());
    assert_eq!(
        std::fs::read_to_string(qa_sess.cwd.join("src/app.txt")).unwrap(),
        "v1\n"
    );

    let preview: ProjectChangeSetPreview = bob
        .get(format!("{base}/api/sessions/{}/project-changes", dev_sess.session_id))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(preview.can_publish);
    assert!(!preview.has_conflicts);
    assert_eq!(preview.changes.len(), 3);

    // Induce external conflict in root: transactional pre-flight must reject 409 with ZERO partial writes
    std::fs::write(proj_root_canon.join("src/app.txt"), "v2-external\n").unwrap();
    let conflict_resp = bob
        .post(format!("{base}/api/sessions/{}/project-changes/publish", dev_sess.session_id))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);
    assert!(proj_root_canon.join("README.md").exists(), "root must not be partially mutated");
    assert!(!proj_root_canon.join("src/new_mod.rs").exists(), "root must not be partially mutated");

    // Resolve external change back to baseline, then publish all 3 changes atomically
    std::fs::write(proj_root_canon.join("src/app.txt"), "v1\n").unwrap();
    let pub_res: ProjectPublishResult = bob
        .post(format!("{base}/api/sessions/{}/project-changes/publish", dev_sess.session_id))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pub_res.published_count, 3);
    assert!(pub_res.baseline_updated);
    assert!(!proj_root_canon.join("README.md").exists());
    assert_eq!(
        std::fs::read_to_string(proj_root_canon.join("src/app.txt")).unwrap(),
        "v2-dev\n"
    );
    assert_eq!(
        std::fs::read_to_string(proj_root_canon.join("src/new_mod.rs")).unwrap(),
        "pub fn ok() {}\n"
    );
}

#[tokio::test]
async fn legacy_shared_workspace_never_auto_git_init_and_explicit_migration() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let base = start_gateway(state.clone()).await;

    let sys = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let (_dept_id, shared_bot_id, _) =
        setup_eng_dept(&sys, &base, Some(WorkspaceKind::LegacyShared), "dev").await;

    // Seed an existing legacy file BEFORE session open
    let shared_profile = state.agent_store.get(&shared_bot_id).unwrap().unwrap();
    let (legacy_dir, _) = state
        .resolve_team_bot_shared_workspace(&shared_profile)
        .unwrap();
    std::fs::write(legacy_dir.join("legacy_notes.txt"), "important history").unwrap();

    // Opening a session must NOT auto-run git init or commit inside LegacyShared
    let sess: SessionMeta = bob
        .post(format!("{base}/api/agents/{shared_bot_id}/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sess.workspace_kind, Some(WorkspaceKind::LegacyShared));
    assert_eq!(sess.git_initialized, Some(false));
    assert!(!legacy_dir.join(".git").exists());

    // Preview migration cleanly reports files & active sessions
    let preview: LegacyWorkspaceMigrationPreview = sys
        .get(format!("{base}/api/agents/{shared_bot_id}/workspace/migration-preview"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(preview.file_count, 1);
    assert!(!preview.has_git_dir);
    assert!(preview.can_migrate);

    // Confirm migration to ManagedGitRepo
    let migrated: LegacyWorkspaceMigrationResult = sys
        .post(format!("{base}/api/agents/{shared_bot_id}/workspace/migrate"))
        .json(&json!({
            "target_kind": "managed_git_repo",
            "confirm_switch": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(migrated.copied_files, 1);
    assert!(migrated.switched);
    assert!(migrated.legacy_preserved);
    assert!(legacy_dir.join("legacy_notes.txt").exists());
    assert!(!legacy_dir.join(".git").exists());

    // New session now receives isolated ManagedGitRepo
    let next_sess: SessionMeta = bob
        .post(format!("{base}/api/agents/{shared_bot_id}/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(next_sess.workspace_kind, Some(WorkspaceKind::ManagedGitRepo));
    assert_ne!(next_sess.cwd, legacy_dir);
    assert!(next_sess.cwd.join(".git").is_dir());

    // Rollback switches config back to LegacyShared without destroying either copy
    let rolled_back: LegacyWorkspaceMigrationResult = sys
        .post(format!("{base}/api/agents/{shared_bot_id}/workspace/migrate"))
        .json(&json!({ "rollback": true }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rolled_back.target_workspace_kind, WorkspaceKind::LegacyShared);
    assert!(rolled_back.legacy_preserved);
}

#[tokio::test]
async fn plan_and_viewer_mode_readonly_git_only() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let base = start_gateway(state.clone()).await;

    let sys = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let (_dept_id, dev_id, _) = setup_eng_dept(&sys, &base, None, "dev").await;

    // Demote Bob to Viewer role via department grant / agent access grants and open Plan session
    let mut dev_profile = state.agent_store.get(&dev_id).unwrap().unwrap();
    dev_profile.access_grants.push(ea_protocol::BotAccessGrant {
        subject_kind: ea_protocol::GrantSubjectKind::User,
        subject_id: "usr_bob".into(),
        role: BotAccessRole::Viewer,
    });
    state.agent_store.upsert(&dev_profile).unwrap();

    let viewer_sess: SessionMeta = bob
        .post(format!("{base}/api/agents/{dev_id}/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(viewer_sess.mode, AgentMode::Plan);
    assert_eq!(viewer_sess.git_initialized, Some(true));

    assert!(ea_core::tools::shell_pty::is_read_only_git_query("git status --short"));
    assert!(ea_core::tools::shell_pty::is_read_only_git_query("git log -n 1 --oneline"));
    assert!(!ea_core::tools::shell_pty::is_read_only_git_query("git commit -m hack"));
    assert!(!ea_core::tools::shell_pty::is_read_only_git_query("git status && touch pwn"));
}

#[tokio::test]
async fn sandbox_sentinel_denials_and_fail_closed() {
    let data = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let sibling = data.path().join("sessions/sess_sibling/attachments");
    std::fs::create_dir_all(&sibling).unwrap();
    std::fs::write(sibling.join("secret.txt"), "SIBLING_SECRET").unwrap();
    std::fs::write(data.path().join("enterprise_agent.db"), "SQLITE_SECRET").unwrap();
    std::fs::create_dir_all(ws.path().join(".git/hooks")).unwrap();
    std::fs::write(ws.path().join(".git/config"), "[core]\n").unwrap();

    // 1. Fail closed when mandatory sandbox executable does not exist
    let mut fail_req = ShellExecRequest::simple(
        "fail_closed",
        "echo unreachable",
        ws.path().to_path_buf(),
        data.path().to_path_buf(),
        Duration::from_secs(5),
    );
    fail_req.require_sandbox = true;
    fail_req.sandbox_exec_override = Some(PathBuf::from("/nonexistent/sandbox-exec-binary"));
    let err = run_sandboxed_shell(fail_req, None, None, CancellationToken::new())
        .await
        .expect_err("must refuse execution without sandbox");
    assert!(matches!(err, SandboxError::Unavailable(_)));

    if !cfg!(target_os = "macos") {
        return;
    }

    // 2. macOS Seatbelt denies DB, sibling attachments, host gitconfig, and .git/config writes
    let run_probe = |cmd: String| {
        let mut req = ShellExecRequest::simple(
            "sentinel",
            cmd,
            ws.path().to_path_buf(),
            data.path().to_path_buf(),
            Duration::from_secs(10),
        );
        req.require_sandbox = true;
        run_sandboxed_shell(req, None, None, CancellationToken::new())
    };

    let db_res = run_probe(format!("cat '{}'", data.path().join("enterprise_agent.db").display()))
        .await
        .unwrap();
    assert_ne!(db_res.exit_code, 0);
    assert!(!db_res.llm_output.contains("SQLITE_SECRET"));

    let sib_res = run_probe(format!("cat '{}'", sibling.join("secret.txt").display()))
        .await
        .unwrap();
    assert_ne!(sib_res.exit_code, 0);
    assert!(!sib_res.llm_output.contains("SIBLING_SECRET"));

    let cfg_write = run_probe("echo hacked >> .git/config".into()).await.unwrap();
    assert_ne!(cfg_write.exit_code, 0);
    assert!(!std::fs::read_to_string(ws.path().join(".git/config")).unwrap().contains("hacked"));

    let hook_write = run_probe("echo pwn > .git/hooks/post-checkout".into()).await.unwrap();
    assert_ne!(hook_write.exit_code, 0);
    assert!(!ws.path().join(".git/hooks/post-checkout").exists());

    // 3. $HOME files outside the workspace cannot be read, while workspace read/write & git work
    struct SentinelCleanup(PathBuf);
    impl Drop for SentinelCleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && home.is_dir()
    {
        let sentinel = home.join(format!(".ea_sbx_read_sentinel_{}", uuid::Uuid::new_v4().simple()));
        std::fs::write(&sentinel, "HOME_READ_SENTINEL_SECRET").unwrap();
        let _guard = SentinelCleanup(sentinel.clone());
        let home_read = run_probe(format!("cat '{}'", sentinel.display())).await.unwrap();
        assert_ne!(home_read.exit_code, 0);
        assert!(!home_read.llm_output.contains("HOME_READ_SENTINEL_SECRET"));
    }
    let ws_ok = run_probe("echo ws_ok > ws_probe.txt && cat ws_probe.txt && git --version".into())
        .await
        .unwrap();
    assert_eq!(ws_ok.exit_code, 0, "workspace & git should succeed: {}", ws_ok.llm_output);
    assert!(ws_ok.llm_output.contains("ws_ok"));
}

#[tokio::test]
async fn remote_git_push_approval_binding_expiry_sha_change_and_protected_branch() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let base = start_gateway(state.clone()).await;

    let sys = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let (_dept_id, dev_id, _) = setup_eng_dept(&sys, &base, None, "dev").await;

    let sess: SessionMeta = bob
        .post(format!("{base}/api/agents/{dev_id}/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let sha_a = "a".repeat(40);
    let sha_b = "b".repeat(40);

    // 1. Protected branch (`main`) approval is denied unless admin explicitly overrides with reason
    let prot_req: Value = bob
        .post(format!("{base}/api/sessions/{}/git-remote-approvals", sess.session_id))
        .json(&json!({
            "repo": "team/demo",
            "target_ref": "main",
            "baseline_sha": sess.baseline_sha.clone().unwrap_or_default(),
            "commit_sha": sha_a,
            "diff_summary": "1 file changed"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let prot_id = prot_req["id"].as_str().unwrap().to_string();
    assert_eq!(
        sys.post(format!(
            "{base}/api/sessions/{}/git-remote-approvals/{prot_id}/decision",
            sess.session_id
        ))
        .json(&json!({ "action": "approve" }))
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::FORBIDDEN
    );

    // 2. Feature branch SHA-bound ticket flow through GitRelay
    let feat_req: Value = bob
        .post(format!("{base}/api/sessions/{}/git-remote-approvals", sess.session_id))
        .json(&json!({
            "repo": "team/demo",
            "target_ref": "ea/task-1",
            "baseline_sha": sess.baseline_sha.clone().unwrap_or_default(),
            "commit_sha": sha_a,
            "diff_summary": "+12/-2 in src/lib.rs",
            "expires_in_secs": 300
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let feat_id = feat_req["id"].as_str().unwrap().to_string();

    sys.post(format!(
        "{base}/api/sessions/{}/git-remote-approvals/{feat_id}/decision",
        sess.session_id
    ))
    .json(&json!({ "action": "approve", "reason": "Reviewed feat diff" }))
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap();

    // Incomplete requests must never consume a SHA-bound ticket.
    for (branch, sha) in [(Some("refs/heads/ea/task-1"), None), (None, Some(sha_a.as_str()))] {
        assert!(verify_and_consume_git_push_approval(
            &state, &sess.session_id, "team/demo", branch, sha,
        ).is_err());
    }

    // Start mock upstream & GitRelay wired to server-side ticket check
    async fn mock_ok() -> impl IntoResponse {
        "upstream_push_ok"
    }
    let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_url = format!("http://{}/gitea", upstream_listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(upstream_listener, Router::new().fallback(mock_ok))
            .await
            .unwrap()
    });

    let hook = state.build_git_push_authz_hook(sess.session_id.clone());
    let relay = GitRelay::open(GitRelayConfig {
        base_url: upstream_url,
        username: "dev-bot".into(),
        token: "secret-tok".into(),
        approve_push: Some(Arc::new(move |req| {
            let (tx, rx) = oneshot::channel();
            let allowed = hook(
                &req.repo,
                req.target_ref.as_deref(),
                req.new_sha.as_deref(),
            )
            .unwrap_or(false);
            let _ = tx.send(allowed);
            rx
        })),
        allowed_repos: vec!["team/demo".into()],
        protected_refs: vec![],
        expires_at_ms: None,
        max_pushes: None,
    })
    .await
    .unwrap();

    let http = Client::builder().no_proxy().build().unwrap();
    let pkt_for = |sha: &str, branch: &str| {
        let cmd = format!("{} {sha} {branch}\0report-status\n", "0".repeat(40));
        format!("{:04x}{cmd}0000PACK", cmd.len() + 4)
    };

    // Wrong SHA (sha_b instead of approved sha_a) must be denied and must NOT consume ticket
    assert_eq!(
        http.post(format!("{}team/demo.git/git-receive-pack", relay.local))
            .body(pkt_for(&sha_b, "refs/heads/ea/task-1"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // Exact approved SHA + ref succeeds once
    assert_eq!(
        http.post(format!("{}team/demo.git/git-receive-pack", relay.local))
            .body(pkt_for(&sha_a, "refs/heads/ea/task-1"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Replaying exact same SHA after single-use consumption is denied
    assert_eq!(
        http.post(format!("{}team/demo.git/git-receive-pack", relay.local))
            .body(pkt_for(&sha_a, "refs/heads/ea/task-1"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // Revoked ticket is denied
    let rev_req: Value = bob
        .post(format!("{base}/api/sessions/{}/git-remote-approvals", sess.session_id))
        .json(&json!({
            "repo": "team/demo",
            "target_ref": "ea/task-2",
            "commit_sha": sha_a,
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let rev_id = rev_req["id"].as_str().unwrap().to_string();
    sys.post(format!(
        "{base}/api/sessions/{}/git-remote-approvals/{rev_id}/decision",
        sess.session_id
    ))
    .json(&json!({ "action": "approve" }))
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap();
    sys.post(format!(
        "{base}/api/sessions/{}/git-remote-approvals/{rev_id}/decision",
        sess.session_id
    ))
    .json(&json!({ "action": "revoke", "reason": "No longer needed" }))
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap();
    assert!(
        verify_and_consume_git_push_approval(
            &state,
            &sess.session_id,
            "team/demo",
            Some("refs/heads/ea/task-2"),
            Some(&sha_a),
        )
        .is_err()
    );

    // Expired ticket is denied
    let exp_req: Value = bob
        .post(format!("{base}/api/sessions/{}/git-remote-approvals", sess.session_id))
        .json(&json!({
            "repo": "team/demo",
            "target_ref": "ea/task-3",
            "commit_sha": sha_a,
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let exp_id = exp_req["id"].as_str().unwrap().to_string();
    sys.post(format!(
        "{base}/api/sessions/{}/git-remote-approvals/{exp_id}/decision",
        sess.session_id
    ))
    .json(&json!({ "action": "approve", "override_expires_at_ms": 1 }))
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap();
    assert!(
        verify_and_consume_git_push_approval(
            &state,
            &sess.session_id,
            "team/demo",
            Some("refs/heads/ea/task-3"),
            Some(&sha_a),
        )
        .is_err()
    );

    server.abort();
}

#[tokio::test]
async fn department_git_relay_resolves_from_service_identity_without_legacy_mcp_hub() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let base = start_gateway(state.clone()).await;

    let sys = signed_client(&state, "usr_alice");
    let (dept_id, dev_id, _) = setup_eng_dept(&sys, &base, None, "dev").await;

    // Confirm legacy mcp_hub has zero per-bot credentials for dev_id
    assert!(state.mcp_hub.gitea_git_credentials(&dev_id).is_none());
    assert!(state.resolve_git_relay_creds(&dev_id).is_none());

    // Register a department-owned BuiltinGitea server (NOT a legacy agent server)
    ea_mcp::store::McpStore::open(&dir.path().join("enterprise_agent.db"))
        .unwrap()
        .save(&ea_protocol::McpServerRecord {
            id: "dept_srv_gitea".into(),
            owner_agent_id: None,
            owner_department_id: Some(dept_id.clone()),
            preset_id: Some("gitea".into()),
            account_identity: Some("dept-git-bot".into()),
            name: "Dept Gitea".into(),
            enabled: true,
            spec: ea_protocol::McpTransportSpec::BuiltinGitea {
                base_url: "https://gitea.dept.example/forge".into(),
                access_token: String::new(),
                account_login: "dept-git-bot".into(),
                default_owner: "team".into(),
                account_email: "git-bot@dept.example".into(),
                require_write_approval: true,
            },
            created_at_ms: ea_protocol::now_ms(),
        })
        .unwrap();

    let ident: Value = sys
        .post(format!("{base}/api/departments/{dept_id}/identities"))
        .json(&json!({
            "provider": "gitea",
            "external_ref": "dept-git-bot",
            "display_label": "Platform Gitea Identity",
            "default_mailbox": false
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let identity_id = ident["identity_id"].as_str().unwrap();

    let conn: Value = sys
        .post(format!("{base}/api/departments/{dept_id}/connectors"))
        .json(&json!({
            "identity_id": identity_id,
            "mcp_server_id": "dept_srv_gitea",
            "ceiling": [
                { "action": "git_push", "resource": "team/demo", "may_write": true }
            ]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let connector_id = conn["connector_id"].as_str().unwrap();

    let grant: Value = sys
        .post(format!(
            "{base}/api/departments/{dept_id}/connectors/{connector_id}/grants"
        ))
        .json(&json!({
            "agent_id": dev_id,
            "action": "git_push",
            "resource": "team/demo",
            "expires_at_ms": ea_protocol::now_ms() + 60_000,
            "leader_only": false
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let grant_id = grant["grant_id"].as_str().unwrap();

    assert!(state.resolve_git_relay_creds(&dev_id).is_none());
    let auth = state
        .agent_store
        .create_auth_session("usr_alice", false, "session_token")
        .unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-ea-session-token", auth.session_token.parse().unwrap());
    state
        .rotate_department_git(
            &headers,
            &dept_id,
            connector_id,
            1,
            "dept-git-bot",
            "dept_gitea_tok_xyz".into(),
            ea_protocol::now_ms() + 60_000,
        )
        .unwrap();

    // Still absent from legacy mcp_hub, yet resolved cleanly via department service identity!
    assert!(state.mcp_hub.gitea_git_credentials(&dev_id).is_none());
    let creds = state
        .resolve_git_relay_creds(&dev_id)
        .expect("department service identity must resolve git relay creds");
    assert_eq!(creds.base_url, "https://gitea.dept.example/forge");
    assert_eq!(creds.account_login, "dept-git-bot");
    assert_eq!(creds.access_token, "dept_gitea_tok_xyz");
    assert!(creds.require_write_approval);
    assert_eq!(creds.allowed_repos, vec!["team/demo".to_string()]);

    // Workspace diagnostic check also sees Gitea credentials enabled
    sys.put(format!("{base}/api/agents/{dev_id}/workspace-config"))
        .json(&json!({
            "workspace_kind": "managed_git_repo",
            "allow_remote_git": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let diag: WorkspaceDiagnosticReport = sys
        .post(format!("{base}/api/agents/{dev_id}/workspace/diagnose"))
        .json(&json!({ "probe_write": false }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        diag.checks
            .iter()
            .any(|c| c.id == "remote_git_authz" && c.status == "pass")
    );

    // Revoking the department grant immediately disables Git relay credentials
    let rev = sys
        .delete(format!(
            "{base}/api/departments/{dept_id}/connectors/{connector_id}/grants/{grant_id}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(rev.status(), StatusCode::NO_CONTENT);
    assert!(state.resolve_git_relay_creds(&dev_id).is_none());
}

#[tokio::test]
async fn pinned_baseline_ref_enforces_exact_source_commit_on_project_checkout() {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = tempfile::tempdir().unwrap();
    let run_git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(repo_dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    run_git(&["init", "-b", "main"]);
    run_git(&["config", "user.name", "Tester"]);
    run_git(&["config", "user.email", "tester@example.com"]);
    std::fs::write(repo_dir.path().join("README.md"), "v1\n").unwrap();
    run_git(&["add", "README.md"]);
    run_git(&["commit", "-m", "v1"]);
    let sha1 = run_git(&["rev-parse", "HEAD"]);

    let proj_root_canon = dunce::canonicalize(repo_dir.path()).unwrap();
    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    {
        let mut cfg = state.config.write();
        cfg.provider = ProviderConfig::mock_default();
        cfg.workspace_roots = vec![proj_root_canon.clone()];
    }
    let base = start_gateway(state.clone()).await;

    let sys = signed_client(&state, "usr_alice");

    let (dept_id, bot_id, _) = setup_eng_dept(&sys, &base, None, "dev").await;

    let roots: Vec<Value> = sys
        .get(format!("{base}/api/project-roots"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(roots.len(), 1);
    let resource_id = roots[0]["resource_id"].as_str().unwrap().to_string();

    let created: Value = sys
        .post(format!("{base}/api/departments/{dept_id}/projects"))
        .json(&json!({
            "resource_id": resource_id,
            "name": "Core App",
            "write_policy": "publish_via_copy",
            "agents": [&bot_id],
            "members": [
                { "principal_id": "usr_alice", "role": "owner" },
                { "principal_id": "usr_bob", "role": "editor" }
            ]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let project_id = created["project_id"].as_str().unwrap().to_string();

    // Configure pinned_baseline_ref = sha1 on the bot -> session creation succeeds at sha1
    sys.put(format!("{base}/api/agents/{bot_id}/workspace-config"))
        .json(&json!({
            "workspace_kind": "authorized_project_copy",
            "default_project_id": project_id,
            "pinned_baseline_ref": sha1
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let ok_resp = sys
        .post(format!("{base}/api/agents/{bot_id}/sessions"))
        .json(&json!({ "project_id": project_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);

    // Advance source repo HEAD to sha2 -> subsequent checkout must fail with pinned_baseline_ref mismatch
    std::fs::write(repo_dir.path().join("README.md"), "v2\n").unwrap();
    run_git(&["add", "README.md"]);
    run_git(&["commit", "-m", "v2"]);

    let fail_resp = sys
        .post(format!("{base}/api/agents/{bot_id}/sessions"))
        .json(&json!({ "project_id": project_id }))
        .send()
        .await
        .unwrap();
    assert_ne!(fail_resp.status(), StatusCode::OK);
    let err_body = fail_resp.text().await.unwrap();
    assert!(
        err_body.contains("pinned_baseline_ref mismatch"),
        "expected pinned_baseline_ref mismatch error, got: {err_body}"
    );
}
