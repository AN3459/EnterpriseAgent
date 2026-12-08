//! Native Windows shell confinement. ProcessContainer is required with no
//! network capabilities and no automatic fallback to another backend.
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::STANDARD};
use mxc_sdk::v1::{
    self, ContainerRequest, Containment, FilesystemPolicy, MxcProcess, NetworkAction,
    NetworkEgressPolicy, NetworkIngressPolicy, NetworkPolicy, WaitResult,
};
use tokio_util::sync::CancellationToken;

use crate::output::{DualRingOutput, OutputCapture, OutputSender, format_dual_output};
use crate::{SandboxError, ShellExecRequest, ShellExecResult};

const MODE: &str = "windows-mxc-processcontainer";
const UNSUPPORTED: &str = "Windows Shell sandbox requires Windows 11 with native MXC ProcessContainer and denied-path support";

pub(crate) fn status() -> &'static str {
    if !supports_process_container(None) {
        "windows-mxc-unavailable"
    } else if powershell_executable().is_err() {
        "windows-powershell-unavailable"
    } else {
        MODE
    }
}

fn supports_process_container(request: Option<&ContainerRequest>) -> bool {
    v1::probe(request).is_ok_and(|probe| {
        probe.tier == Some("base-container") && probe.probes.base_container_supports_deny_paths
    })
}

pub(crate) async fn run(
    req: ShellExecRequest,
    output: Option<OutputSender>,
    cancel: CancellationToken,
) -> Result<ShellExecResult, SandboxError> {
    let cancel = cancel.child_token();
    let _cancel_on_drop = cancel.clone().drop_guard();
    tokio::task::spawn_blocking(move || run_blocking(req, output, &cancel))
        .await
        .map_err(|_| SandboxError::Spawn("Windows Shell sandbox worker stopped".into()))?
}

fn run_blocking(
    req: ShellExecRequest,
    output: Option<OutputSender>,
    cancel: &CancellationToken,
) -> Result<ShellExecResult, SandboxError> {
    if cancel.is_cancelled() {
        return Ok(result(
            130,
            false,
            true,
            Default::default(),
            Default::default(),
        ));
    }

    let scratch = tempfile::Builder::new()
        .prefix("ea-shell-")
        .tempdir()
        .map_err(|error| {
            SandboxError::Spawn(format!(
                "Could not create Windows Shell scratch directory ({error})"
            ))
        })?;
    let request = build_request(&req, scratch.path())?;
    if !supports_process_container(Some(&request)) {
        let message = if supports_process_container(None) {
            "Windows MXC rejected the shell policy for this workspace"
        } else {
            UNSUPPORTED
        };
        return Err(SandboxError::Spawn(message.into()));
    }
    if cancel.is_cancelled() {
        return Ok(result(
            130,
            false,
            true,
            Default::default(),
            Default::default(),
        ));
    }
    let mut child = v1::spawn(request, Default::default()).map_err(spawn_error)?;
    drop(child.take_stdin());
    let stdout = child.take_stdout();
    let stderr = child.take_stderr();
    std::thread::scope(|scope| {
        let output_stdout = output.clone();
        let stdout = scope.spawn(move || read_pipe(stdout, "stdout", output_stdout));
        let stderr = scope.spawn(move || read_pipe(stderr, "stderr", output));
        let status = wait_for_process(&mut child, req.timeout, cancel);

        // The SDK's ProcessContainer wait/drop terminates and reaps descendants
        // before returning. Drop before joining readers, which need pipe EOF.
        drop(child);
        let stdout = stdout.join().unwrap_or_default();
        let stderr = stderr.join().unwrap_or_default();
        let (exit_code, timed_out, cancelled) = status?;
        Ok(result(exit_code, timed_out, cancelled, stdout, stderr))
    })
}

fn spawn_error(error: v1::Error) -> SandboxError {
    // SDK error messages and details can contain workspace paths or policy data.
    // Report only known stages and a numeric OS status to the model.
    let operation = match error.operation.as_deref() {
        Some("CreateProcessSecurityEnvironment") => Some("CreateProcessSecurityEnvironment"),
        _ if error.message.contains("CreateProcessW") => Some("CreateProcessW"),
        _ if error.message.contains("job-object setup failed") => Some("Windows job object setup"),
        _ if error
            .message
            .contains("failed to attach the process security environment") =>
        {
            Some("Attach process security environment")
        }
        _ => None,
    };
    let native_code = error
        .native_code
        .as_deref()
        .and_then(parse_native_code)
        .or_else(|| {
            let (_, status) = error.message.split_once("WIN32_ERROR(")?;
            parse_native_code(status.split_once(')')?.0)
        });

    let mut summary = format!(
        "Could not start Windows ProcessContainer ({:?})",
        error.code
    );
    if let Some(operation) = operation {
        summary.push_str(&format!(" during {operation}"));
    }
    if let Some(code) = native_code {
        summary.push_str(&format!(" [0x{code:08X}]"));
        match code {
            2 | 3 | 267 | 0x80070002 | 0x80070003 | 0x8007010B => {
                summary.push_str(". Windows could not resolve a path required by the sandbox");
            }
            1260 | 0x800704EC => summary.push_str(". Windows policy blocked the sandbox launch"),
            _ => {}
        }
    }
    SandboxError::Spawn(summary)
}

fn parse_native_code(status: &str) -> Option<u32> {
    match status.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => status.parse().ok(),
    }
}

fn wait_for_process(
    child: &mut MxcProcess,
    timeout: Duration,
    cancel: &CancellationToken,
) -> Result<(i32, bool, bool), SandboxError> {
    let start = Instant::now();
    loop {
        if child
            .try_wait_detailed()
            .map_err(|err| {
                SandboxError::Spawn(format!("Windows Shell wait failed ({:?})", err.code))
            })?
            .is_some()
        {
            return match child.wait()? {
                WaitResult::Exited(code) => Ok((code, false, false)),
                WaitResult::TimedOut => Ok((124, true, false)),
            };
        }

        let elapsed = start.elapsed();
        if cancel.is_cancelled() || elapsed >= timeout {
            let cancelled = cancel.is_cancelled();
            child.kill()?;
            child.wait()?;
            return Ok(if cancelled {
                (130, false, true)
            } else {
                (124, true, false)
            });
        }
        std::thread::sleep(Duration::from_millis(20).min(timeout - elapsed));
    }
}

fn read_pipe(
    reader: Option<Box<dyn Read + Send>>,
    stream: &'static str,
    output: Option<OutputSender>,
) -> DualRingOutput {
    let mut capture = OutputCapture::new(stream, output);
    if let Some(mut reader) = reader {
        let mut buffer = [0; 4096];
        while let Ok(count) = reader.read(&mut buffer) {
            if count == 0 {
                break;
            }
            capture.push(&buffer[..count]);
        }
    }
    capture.finish()
}

fn result(
    exit_code: i32,
    timed_out: bool,
    cancelled: bool,
    stdout: DualRingOutput,
    stderr: DualRingOutput,
) -> ShellExecResult {
    ShellExecResult {
        exit_code,
        timed_out,
        cancelled,
        llm_output: format_dual_output(exit_code, timed_out, cancelled, &stdout, &stderr),
        sandbox_mode: MODE.into(),
    }
}

fn build_request(req: &ShellExecRequest, scratch: &Path) -> Result<ContainerRequest, SandboxError> {
    let workspace = resolve_directory(&req.workspace_cwd, "session workspace")?;
    let data_dir = resolve_directory(&req.data_dir, "daemon data directory")?;
    let scratch = resolve_directory(scratch, "shell scratch directory")?;
    if workspace.parent().is_none()
        || data_dir.starts_with(&workspace)
        || (workspace.starts_with(&data_dir) && !is_managed_workspace(&workspace, &data_dir))
    {
        return Err(SandboxError::Spawn(
            "Invalid Windows Shell workspace root".into(),
        ));
    }
    if scratch.starts_with(&workspace) {
        return Err(SandboxError::Spawn(
            "Windows Shell scratch directory overlaps the workspace".into(),
        ));
    }

    let (system_root, powershell) = powershell_executable()?;
    let system = system_root.join("System32");
    let git_dir = workspace.join(".git");

    let mut denied = vec![
        path_string(&data_dir)?,
        path_string(&workspace.join(".vscode"))?,
        path_string(&dunce::canonicalize(std::env::current_exe()?)?)?,
    ];
    if let Some(profile) = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_dir())
    {
        for name in [".ssh", ".aws", ".gnupg"] {
            denied.push(path_string(&profile.join(name))?);
        }
    }
    let powershell_home = powershell.parent().expect("PowerShell path has a parent");
    let mut readonly = vec![path_string(powershell_home)?];
    // PSEC can reject a deny rule when the target's parent is missing or
    // is a regular file. Keep Git metadata protected in either layout.
    if git_dir.is_dir() {
        denied.push(path_string(&git_dir.join("hooks"))?);
        let config = git_dir.join("config");
        if config.is_file() {
            readonly.push(path_string(&config)?);
        } else {
            denied.push(path_string(&config)?);
        }
    } else if git_dir.is_file() {
        readonly.push(path_string(&git_dir)?);
    } else {
        denied.push(path_string(&git_dir)?);
    }
    for path in &req.extra_read_dirs {
        if let Ok(root) = dunce::canonicalize(path)
            && root.is_dir()
            && is_session_read_root(&root, &data_dir)
        {
            readonly.push(path_string(&root)?);
        }
    }

    let mut search_paths = vec![system.clone(), system_root.clone()];
    if let Some(path) = std::env::var_os("PATH") {
        search_paths.extend(std::env::split_paths(&path).filter(|entry| entry.is_absolute()));
    }
    let search_path = std::env::join_paths(search_paths)
        .map_err(|_| SandboxError::Spawn("Windows tool PATH is invalid".into()))?;
    let search_path = search_path
        .into_string()
        .map_err(|_| SandboxError::Spawn("Windows tool PATH must be Unicode".into()))?;
    let workspace_path = path_string(&workspace)?;
    let scratch_path = path_string(&scratch)?;
    let environment = vec![
        ("SystemRoot".into(), path_string(&system_root)?),
        ("WINDIR".into(), path_string(&system_root)?),
        ("ComSpec".into(), path_string(&system.join("cmd.exe"))?),
        ("PATH".into(), search_path),
        ("PATHEXT".into(), ".COM;.EXE;.BAT;.CMD".into()),
        ("LOCALAPPDATA".into(), scratch_path.clone()),
        ("APPDATA".into(), scratch_path.clone()),
        ("USERPROFILE".into(), scratch_path.clone()),
        ("TEMP".into(), scratch_path.clone()),
        ("TMP".into(), scratch_path.clone()),
        ("CI".into(), "1".into()),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
    ];

    let command = powershell_command(&path_string(&powershell)?, &req.command);
    Ok(ContainerRequest {
        containment: Containment::ProcessContainer(Default::default()),
        filesystem: Some(FilesystemPolicy {
            readwrite_paths: vec![workspace_path.clone(), scratch_path],
            readonly_paths: readonly,
            denied_paths: denied,
            clear_policy_on_exit: Some(true),
        }),
        network: Some(NetworkPolicy {
            egress: Some(NetworkEgressPolicy {
                default: Some(NetworkAction::Deny),
                ..Default::default()
            }),
            ingress: Some(NetworkIngressPolicy {
                default: Some(NetworkAction::Deny),
                host_loopback: Some(NetworkAction::Deny),
            }),
            ..Default::default()
        }),
        // Windows PowerShell initializes Windows UI DLLs even with redirected
        // stdio. The default container UI isolation still blocks interaction
        // with external windows, the clipboard, and synthetic input.
        ui: Some(v1::UiPolicy {
            disable: false,
            ..Default::default()
        }),
        working_directory: Some(workspace_path),
        environment: Some(environment),
        inherit_default_environment: Some(false),
        timeout_ms: Some(req.timeout.as_millis().clamp(1, u128::from(u32::MAX - 1)) as u32),
        ..ContainerRequest::new(command)
    })
}

fn resolve_directory(path: &Path, label: &str) -> Result<PathBuf, SandboxError> {
    let directory = dunce::canonicalize(path).map_err(|error| {
        SandboxError::Spawn(format!(
            "Windows {label} could not be opened on the daemon host ({error})"
        ))
    })?;
    if !directory.is_dir() {
        return Err(SandboxError::Spawn(format!(
            "Windows {label} must be a directory on the daemon host"
        )));
    }
    Ok(directory)
}

fn powershell_executable() -> Result<(PathBuf, PathBuf), SandboxError> {
    let system_root = std::env::var_os("SystemRoot")
        .filter(|path| Path::new(path).is_absolute())
        .map(PathBuf::from)
        .ok_or_else(|| SandboxError::Spawn("Windows SystemRoot is unavailable".into()))?;
    let powershell = system_root
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    if !powershell.is_file() {
        return Err(SandboxError::Spawn(
            "Windows PowerShell is unavailable".into(),
        ));
    }
    Ok((system_root, powershell))
}

fn is_managed_workspace(path: &Path, data_dir: &Path) -> bool {
    ["workspaces", "agent_worktrees", "worktrees"]
        .iter()
        .any(|root| {
            path.strip_prefix(data_dir.join(root))
                .is_ok_and(|child| !child.as_os_str().is_empty())
        })
}

fn is_session_read_root(path: &Path, data_dir: &Path) -> bool {
    let Ok(child) = path.strip_prefix(data_dir.join("sessions")) else {
        return false;
    };
    let mut segments = child.components();
    matches!(segments.next(), Some(Component::Normal(_)))
        && matches!(segments.next(), Some(Component::Normal(scope)) if scope == "attachments" || scope == "mcp")
}

fn path_string(path: &Path) -> Result<String, SandboxError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| SandboxError::Spawn("Windows Shell paths must be Unicode".into()))
}

fn powershell_command(exe: &str, command: &str) -> String {
    let script = format!(
        "$ProgressPreference = 'SilentlyContinue'\n\
         [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n\
         $OutputEncoding = [Console]::OutputEncoding\n\
         & {{\n{command}\n}}\n\
         if (-not $?) {{ if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}; exit 1 }}\n"
    );
    let payload = encode_powershell(&script);
    format!(
        "\"{exe}\" -NoLogo -NoProfile -NonInteractive -OutputFormat Text -EncodedCommand {payload}"
    )
}

fn encode_powershell(script: &str) -> String {
    STANDARD.encode(
        script
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
#[path = "windows_tests.rs"]
mod tests;
