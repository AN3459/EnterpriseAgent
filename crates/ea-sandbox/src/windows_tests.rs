use super::*;
use std::fs;

struct Workspace {
    _root: tempfile::TempDir,
    req: ShellExecRequest,
    attachment: PathBuf,
    secret: PathBuf,
}

impl Workspace {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("daemon-data");
        let workspace = data.join("workspaces/alice/session");
        let attachments = data.join("sessions/session/attachments");
        let sibling = data.join("sessions/sibling");
        for dir in [&workspace, &attachments, &sibling] {
            fs::create_dir_all(dir).unwrap();
        }
        let attachment = attachments.join("note.txt");
        fs::write(&attachment, "attachment body").unwrap();
        let secret = sibling.join("private.txt");
        fs::write(&secret, "other session").unwrap();
        let req = ShellExecRequest {
            call_id: "windows-test".into(),
            command: String::new(),
            workspace_cwd: workspace,
            data_dir: data,
            timeout: Duration::from_secs(15),
            extra_read_dirs: vec![attachments, sibling],
        };
        Self {
            _root: root,
            req,
            attachment,
            secret,
        }
    }
}

fn native_available() -> bool {
    let available = supports_process_container(None);
    assert!(
        available || std::env::var_os("EA_REQUIRE_WINDOWS_SHELL_SANDBOX").is_none(),
        "{UNSUPPORTED}"
    );
    available
}

#[test]
fn windows_shell_identifies_a_missing_workspace_without_exposing_the_path() {
    let mut fixture = Workspace::new();
    fixture.req.workspace_cwd = fixture.req.workspace_cwd.join("missing-private-directory");
    let scratch = tempfile::tempdir().unwrap();
    let error = build_request(&fixture.req, scratch.path())
        .unwrap_err()
        .to_string();
    assert!(error.contains("Windows session workspace could not be opened on the daemon host"));
    assert!(!error.contains("missing-private-directory"));
}

fn ps_literal(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "''"))
}

#[test]
fn windows_policy_uses_only_workspace_and_session_grants() {
    let fixture = Workspace::new();
    let scratch = tempfile::tempdir().unwrap();
    let request = build_request(&fixture.req, scratch.path()).unwrap();
    let filesystem = request.filesystem.unwrap();
    let workspace = dunce::canonicalize(&fixture.req.workspace_cwd).unwrap();
    let attachment_dir = dunce::canonicalize(fixture.attachment.parent().unwrap()).unwrap();
    let data = dunce::canonicalize(&fixture.req.data_dir).unwrap();
    assert_eq!(
        filesystem.readwrite_paths[0],
        path_string(&workspace).unwrap()
    );
    assert!(
        filesystem
            .readonly_paths
            .contains(&path_string(&attachment_dir).unwrap())
    );
    assert!(
        filesystem
            .denied_paths
            .contains(&path_string(&data).unwrap())
    );
    assert!(
        !filesystem
            .readonly_paths
            .iter()
            .any(|path| path.contains("sibling"))
    );
    let net = request.network.unwrap();
    assert_eq!(net.egress.unwrap().default, Some(NetworkAction::Deny));
    assert_eq!(
        net.ingress.unwrap().host_loopback,
        Some(NetworkAction::Deny)
    );
    assert_eq!(request.inherit_default_environment, Some(false));

    let mut unsafe_request = fixture.req;
    unsafe_request.workspace_cwd = unsafe_request.data_dir.clone();
    assert!(build_request(&unsafe_request, scratch.path()).is_err());
}

#[test]
fn windows_git_policy_only_targets_paths_with_directory_parents() {
    let fixture = Workspace::new();
    let scratch = tempfile::tempdir().unwrap();
    let git_dir = dunce::canonicalize(&fixture.req.workspace_cwd)
        .unwrap()
        .join(".git");
    let hooks = git_dir.join("hooks");
    let config = git_dir.join("config");
    let policy = || {
        build_request(&fixture.req, scratch.path())
            .unwrap()
            .filesystem
            .unwrap()
    };

    let plain = policy();
    assert!(plain.denied_paths.contains(&path_string(&git_dir).unwrap()));
    assert!(!plain.denied_paths.contains(&path_string(&hooks).unwrap()));
    assert!(!plain.denied_paths.contains(&path_string(&config).unwrap()));

    fs::write(&git_dir, "gitdir: checkout-metadata").unwrap();
    let worktree = policy();
    assert!(
        worktree
            .readonly_paths
            .contains(&path_string(&git_dir).unwrap())
    );
    assert!(
        !worktree
            .denied_paths
            .contains(&path_string(&hooks).unwrap())
    );
    assert!(
        !worktree
            .denied_paths
            .contains(&path_string(&config).unwrap())
    );

    fs::remove_file(&git_dir).unwrap();
    fs::create_dir(&git_dir).unwrap();
    fs::write(&config, "[core]\nrepositoryformatversion = 0\n").unwrap();
    let repository = policy();
    assert!(
        repository
            .denied_paths
            .contains(&path_string(&hooks).unwrap())
    );
    assert!(
        repository
            .readonly_paths
            .contains(&path_string(&config).unwrap())
    );
}

#[test]
fn windows_spawn_error_keeps_the_native_code_and_redacts_paths() {
    let mut setup_error = v1::Error::new(v1::ErrorCode::BackendError, r"Details: C:\private\path");
    setup_error.operation = Some("CreateProcessSecurityEnvironment".into());
    setup_error.native_code = Some("0x80070003".into());
    let message = spawn_error(setup_error).to_string();
    assert!(message.contains("CreateProcessSecurityEnvironment [0x80070003]"));
    assert!(!message.contains("private"));

    let launch_error = v1::Error::new(
        v1::ErrorCode::BackendError,
        r"CreateProcessW(PROC_THREAD_ATTRIBUTE_SECURITY_ENVIRONMENT) failed: WIN32_ERROR(267) (working directory: C:\private\path)",
    );
    let message = spawn_error(launch_error).to_string();
    assert!(message.contains("CreateProcessW [0x0000010B]"));
    assert!(!message.contains("private"));
}

#[tokio::test]
async fn windows_shell_starts_with_a_read_only_worktree_git_file() {
    if !native_available() {
        return;
    }
    let mut fixture = Workspace::new();
    let git_file = fixture.req.workspace_cwd.join(".git");
    fs::write(&git_file, "gitdir: checkout-metadata").unwrap();
    fixture.req.command = format!(
        "[IO.File]::ReadAllText({0})\ntry {{ [IO.File]::WriteAllText({0}, 'modified'); exit 9 }} catch {{ Write-Output 'GIT_FILE_READ_ONLY' }}",
        ps_literal(&git_file)
    );
    let status = run(fixture.req, None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(status.exit_code, 0, "{}", status.llm_output);
    assert!(
        status.llm_output.contains("gitdir: checkout-metadata"),
        "{}",
        status.llm_output
    );
    assert!(
        status.llm_output.contains("GIT_FILE_READ_ONLY"),
        "{}",
        status.llm_output
    );
    assert_eq!(
        fs::read_to_string(git_file).unwrap(),
        "gitdir: checkout-metadata"
    );
}

#[tokio::test]
async fn windows_shell_enforces_workspace_attachment_and_network_boundaries() {
    let mut fixture = Workspace::new();
    let marker = fixture.req.workspace_cwd.join("output.txt");
    if !native_available() {
        fixture.req.command = format!("[IO.File]::WriteAllText({}, 'ran')", ps_literal(&marker));
        assert!(matches!(
            run(fixture.req, None, CancellationToken::new()).await,
            Err(SandboxError::Spawn(message)) if message == UNSUPPORTED
        ));
        assert!(!marker.exists());
        return;
    }

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    fixture.req.command = format!(
        r#"$ErrorActionPreference = 'Stop'
[IO.File]::WriteAllText({}, 'workspace output')
Write-Output ([IO.File]::ReadAllText({}))
try {{ [IO.File]::WriteAllText({}, 'modified'); Write-Output 'ATTACHMENT_WRITABLE' }} catch {{ Write-Output 'ATTACHMENT_READONLY' }}
try {{ Write-Output ([IO.File]::ReadAllText({})); Write-Output 'SIBLING_READABLE' }} catch {{ Write-Output 'SIBLING_BLOCKED' }}
try {{
  $client = [Net.Sockets.TcpClient]::new()
  if ($client.ConnectAsync('127.0.0.1', {port}).Wait(1800) -and $client.Connected) {{
    Write-Output 'LOOPBACK_REACHABLE'
  }} else {{
    Write-Output 'LOOPBACK_BLOCKED'
  }}
}} catch {{ Write-Output 'LOOPBACK_BLOCKED' }}"#,
        ps_literal(&marker),
        ps_literal(&fixture.attachment),
        ps_literal(&fixture.attachment),
        ps_literal(&fixture.secret),
    );
    let status = run(fixture.req, None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(status.sandbox_mode, MODE);
    assert_eq!(status.exit_code, 0, "{}", status.llm_output);
    for expected in [
        "attachment body",
        "ATTACHMENT_READONLY",
        "SIBLING_BLOCKED",
        "LOOPBACK_BLOCKED",
    ] {
        assert!(
            status.llm_output.contains(expected),
            "{}",
            status.llm_output
        );
    }
    assert!(!status.llm_output.contains("SIBLING_READABLE"));
    assert!(!status.llm_output.contains("LOOPBACK_REACHABLE"));
    assert_eq!(fs::read_to_string(&marker).unwrap(), "workspace output");
    assert_eq!(
        fs::read_to_string(fixture.attachment).unwrap(),
        "attachment body"
    );
}

#[tokio::test]
async fn windows_shell_reaps_children_on_cancel_and_timeout() {
    if !native_available() {
        return;
    }
    let mut fixture = Workspace::new();
    fixture.req.command = "Start-Sleep -Seconds 10".into();
    fixture.req.timeout = Duration::from_millis(250);
    let finished = run(fixture.req.clone(), None, CancellationToken::new())
        .await
        .unwrap();
    assert!(finished.timed_out && !finished.cancelled);

    let ready_marker = fixture.req.workspace_cwd.join("child-ready.txt");
    let late_marker = fixture.req.workspace_cwd.join("late.txt");
    let child_script = format!(
        "[IO.File]::WriteAllText({}, 'started'); Start-Sleep -Seconds 3; [IO.File]::WriteAllText({}, 'late')",
        ps_literal(&ready_marker),
        ps_literal(&late_marker)
    );
    let child_payload = encode_powershell(&child_script);
    fixture.req.command = format!(
        "$ErrorActionPreference = 'Stop'\n\
         $childShell = Join-Path $env:SystemRoot 'System32\\WindowsPowerShell\\v1.0\\powershell.exe'\n\
         Start-Process -NoNewWindow -FilePath $childShell -ArgumentList '-NoProfile', '-NonInteractive', '-EncodedCommand', '{child_payload}'\n\
         while (-not [IO.File]::Exists({})) {{ Start-Sleep -Milliseconds 50 }}\n\
         Write-Output ('ready' + (' ' * 1200))\n\
         Start-Sleep -Seconds 20",
        ps_literal(&ready_marker),
    );
    fixture.req.timeout = Duration::from_secs(20);
    let cancel = CancellationToken::new();
    let (sender, mut output) = tokio::sync::mpsc::unbounded_channel();
    let execution = tokio::spawn(run(fixture.req, Some(sender), cancel.clone()));
    let (_, ready) = tokio::time::timeout(Duration::from_secs(10), output.recv())
        .await
        .unwrap()
        .expect("PowerShell never started");
    assert!(ready.contains("ready"), "{ready}");
    cancel.cancel();
    let status = execution.await.unwrap().unwrap();
    assert!(status.cancelled && !status.timed_out);
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(!late_marker.exists());
}

#[tokio::test]
async fn windows_shell_returns_exit_code_and_unicode_output() {
    if !native_available() {
        return;
    }
    let mut fixture = Workspace::new();
    fixture.req.command = "Write-Output '工作区'; exit 7".into();
    let status = run(fixture.req, None, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(status.exit_code, 7, "{}", status.llm_output);
    assert!(
        status.llm_output.contains("工作区"),
        "{}",
        status.llm_output
    );
}
