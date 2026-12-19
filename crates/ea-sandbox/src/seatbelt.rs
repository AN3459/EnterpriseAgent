use std::collections::HashMap;
#[cfg(not(windows))]
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
#[cfg(not(windows))]
use std::process::Stdio;

#[cfg(not(windows))]
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::egress::EgressProxyBridge;
#[cfg(not(windows))]
use crate::git_relay::GitRelay;
use crate::git_relay::GitRelayConfig;
use crate::{SandboxError, ShellExecRequest, ShellExecResult};

#[cfg(not(windows))]
use crate::output::{format_dual_output, read_stream_bounded};

#[derive(Debug, Clone)]
pub struct PtySandboxLaunch {
    pub argv: Vec<String>,
    pub env: HashMap<String, String>,
    pub tmp_dir: PathBuf,
    #[cfg(not(windows))]
    pub scratch: std::sync::Arc<tempfile::TempDir>,
    pub sandbox_mode: String,
}

#[cfg(windows)]
pub async fn prepare_pty_sandbox_launch(
    _command: Option<&str>,
    _workspace_cwd: &Path,
    _data_dir: &Path,
    _extra_read_dirs: &[PathBuf],
    _egress: Option<&EgressProxyBridge>,
    require_sandbox: bool,
) -> Result<PtySandboxLaunch, SandboxError> {
    if require_sandbox {
        return Err(SandboxError::Unavailable(
            "Mandatory POSIX PTY sandbox is unavailable on this platform".into(),
        ));
    }
    let tmp_dir = std::env::temp_dir();
    Ok(PtySandboxLaunch {
        argv: Vec::new(),
        env: HashMap::new(),
        tmp_dir,
        sandbox_mode: "windows".into(),
    })
}

#[cfg(not(windows))]
pub async fn prepare_pty_sandbox_launch(
    command: Option<&str>,
    workspace_cwd: &Path,
    data_dir: &Path,
    extra_read_dirs: &[PathBuf],
    egress: Option<&EgressProxyBridge>,
    require_sandbox: bool,
) -> Result<PtySandboxLaunch, SandboxError> {
    let ws_canon = canon_or_self(workspace_cwd);
    let data_canon = canon_or_self(data_dir);
    let call_id = format!("pty_{}", uuid::Uuid::new_v4().simple());
    let tmp = tempfile::Builder::new().prefix("ea-pty-sbx-").tempdir()?;
    let tmp_canon = tmp.path().canonicalize()?;
    let sandbox_home = tmp_canon.join("home");
    std::fs::create_dir_all(&sandbox_home)?;
    let host_home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/Users"));
    let host_home_canon = canon_or_self(&host_home);

    let proxy_cred = if let Some(bridge) = egress {
        Some((bridge.address(), bridge.mint_call_credential(&call_id)?))
    } else {
        None
    };
    let proxy_port = proxy_cred.as_ref().map(|(addr, _)| addr.port());
    let sbpl = build_seatbelt_sbpl_with_options(
        &ws_canon,
        &data_canon,
        &tmp_canon,
        &host_home_canon,
        proxy_port,
        extra_read_dirs,
        false,
    );

    let sandbox_exec = PathBuf::from(xai_grok_sandbox::command::detect::SANDBOX_EXEC);
    let use_seatbelt = cfg!(target_os = "macos") && sandbox_exec.is_file();
    if require_sandbox && !use_seatbelt {
        return Err(SandboxError::Unavailable(
            "Mandatory OS sandbox is unavailable for PTY session".into(),
        ));
    }

    let inner = if let Some(cmd) = command.filter(|s| !s.trim().is_empty()) {
        vec!["/bin/zsh".to_string(), "-c".to_string(), cmd.to_string()]
    } else {
        vec!["/bin/zsh".to_string()]
    };
    let argv = if use_seatbelt {
        let mut out = vec![sandbox_exec.to_string_lossy().into_owned(), "-p".to_string(), sbpl];
        out.extend(inner);
        out
    } else {
        inner
    };

    let env = build_scrubbed_env_map(
        &tmp_canon,
        &sandbox_home,
        proxy_cred.as_ref().map(|(a, c)| (*a, c.proxy_url(*a))),
        None,
    );

    Ok(PtySandboxLaunch {
        argv,
        env,
        tmp_dir: tmp_canon,
        scratch: std::sync::Arc::new(tmp),
        sandbox_mode: if use_seatbelt {
            "macos-seatbelt".into()
        } else {
            "unsandboxed".into()
        },
    })
}

/// Runs a shell command with the host's sandbox and bounded output capture.
pub async fn run_sandboxed_shell(
    req: ShellExecRequest,
    egress: Option<&EgressProxyBridge>,
    output_tx: Option<mpsc::UnboundedSender<(String, String)>>,
    cancel: CancellationToken,
) -> Result<ShellExecResult, SandboxError> {
    run_sandboxed_shell_with_git(req, egress, output_tx, cancel, None).await
}

pub async fn run_sandboxed_shell_with_git(
    req: ShellExecRequest,
    egress: Option<&EgressProxyBridge>,
    output_tx: Option<mpsc::UnboundedSender<(String, String)>>,
    cancel: CancellationToken,
    git: Option<GitRelayConfig>,
) -> Result<ShellExecResult, SandboxError> {
    #[cfg(windows)]
    {
        let _ = (egress, git);
        crate::windows::run(req, output_tx, cancel).await
    }
    #[cfg(not(windows))]
    {
        run_unix_shell(req, egress, output_tx, cancel, git).await
    }
}

#[cfg(not(windows))]
async fn run_unix_shell(
    req: ShellExecRequest,
    egress: Option<&EgressProxyBridge>,
    output_tx: Option<mpsc::UnboundedSender<(String, String)>>,
    cancel: CancellationToken,
    git: Option<GitRelayConfig>,
) -> Result<ShellExecResult, SandboxError> {
    let git_relay = match git {
        Some(config) => Some(GitRelay::open(config).await.map_err(|_| SandboxError::Proxy("Could not start Team Bot Git relay".into()))?),
        None => None,
    };
    let ws_canon = canon_or_self(&req.workspace_cwd);
    let data_canon = canon_or_self(&req.data_dir);
    // Model-supplied call IDs can collide across concurrent sessions.
    let tmp = tempfile::Builder::new().prefix("ea-sbx-").tempdir()?;
    let tmp_canon = tmp.path().canonicalize()?;
    let sandbox_home = tmp_canon.join("home");
    std::fs::create_dir_all(&sandbox_home)?;
    let home_dir = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/Users"));
    let home_canon = canon_or_self(&home_dir);

    let proxy_cred = if let Some(bridge) = egress {
        Some((bridge.address(), bridge.mint_call_credential(&req.call_id)?))
    } else {
        None
    };

    let proxy_port = proxy_cred.as_ref().map(|(addr, _)| addr.port());
    let mut sbpl = build_seatbelt_sbpl_with_options(
        &ws_canon,
        &data_canon,
        &tmp_canon,
        &home_canon,
        proxy_port,
        &req.extra_read_dirs,
        req.read_only,
    );

    if let Some(relay) = &git_relay {
        sbpl.push_str(&format!("(allow network-outbound (remote tcp \"localhost:{}\"))\n", relay.port));
    }

    let sandbox_bin = req
        .sandbox_exec_override
        .clone()
        .unwrap_or_else(|| PathBuf::from("/usr/bin/sandbox-exec"));
    let use_seatbelt = cfg!(target_os = "macos") && sandbox_bin.is_file();
    if req.require_sandbox && !use_seatbelt {
        return Err(SandboxError::Unavailable(format!(
            "Mandatory OS sandbox executable `{}` is unavailable; refusing unsandboxed execution",
            sandbox_bin.display()
        )));
    }
    let mut cmd = if use_seatbelt {
        let mut c = Command::new(&sandbox_bin);
        c.arg("-p").arg(&sbpl).arg("/bin/zsh").arg("-c").arg(&req.command);
        c
    } else {
        let mut c = Command::new("/bin/zsh");
        c.arg("-c").arg(&req.command);
        c
    };

    configure_child_env(
        &mut cmd,
        &ws_canon,
        &tmp_canon,
        &sandbox_home,
        proxy_cred.as_ref().map(|(a, c)| (*a, c.proxy_url(*a))),
        git_relay.as_ref().map(|r| (r.local.as_str(), r.remote.as_str())),
    );

    // Detach from the controlling TTY and put child into its own session/process group so
    // timeouts/interrupts reap the whole tree and interactive prompts cannot block on /dev/tty.
    xai_tty_utils::detach_command(&mut cmd);

    let mut child = cmd
        .spawn()
        .map_err(|e| SandboxError::Spawn(format!("failed to spawn shell: {e}")))?;

    let child_pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let out_tx_1 = output_tx.clone();
    let out_task = tokio::spawn(async move { read_stream_bounded(stdout, "stdout", out_tx_1).await });
    let err_task = tokio::spawn(async move { read_stream_bounded(stderr, "stderr", output_tx).await });

    let deadline = tokio::time::sleep(req.timeout);
    tokio::pin!(deadline);

    let mut timed_out = false;
    let mut cancelled = false;

    let status = tokio::select! {
        res = child.wait() => {
            Some(res.map_err(|e| SandboxError::Spawn(format!("wait failed: {e}")))?)
        }
        _ = &mut deadline => {
            timed_out = true;
            kill_process_group(child_pid);
            let _ = child.wait().await;
            None
        }
        _ = cancel.cancelled() => {
            cancelled = true;
            kill_process_group(child_pid);
            let _ = child.wait().await;
            None
        }
    };

    if let (Some(bridge), Some((_, cred))) = (egress, proxy_cred) {
        bridge.revoke_credential(&cred);
    }

    let out_buf = out_task.await.unwrap_or_default();
    let err_buf = err_task.await.unwrap_or_default();

    let exit_code = status.and_then(|s| s.code()).unwrap_or(if timed_out { 124 } else { 130 });
    let llm_output = format_dual_output(exit_code, timed_out, cancelled, &out_buf, &err_buf);

    Ok(ShellExecResult {
        exit_code,
        timed_out,
        cancelled,
        llm_output,
        sandbox_mode: if use_seatbelt {
            "macos-seatbelt".to_string()
        } else {
            "unsandboxed".to_string()
        },
    })
}

/// Builds a strict macOS Seatbelt SBPL profile with canonicalized paths.
pub fn build_seatbelt_sbpl(
    workspace_canon: &Path,
    data_dir_canon: &Path,
    tmp_canon: &Path,
    home_canon: &Path,
    egress_proxy_port: Option<u16>,
) -> String {
    build_seatbelt_sbpl_with_reads(
        workspace_canon,
        data_dir_canon,
        tmp_canon,
        home_canon,
        egress_proxy_port,
        &[],
    )
}

/// Builds a strict macOS Seatbelt SBPL profile allowing read-only access to the workspace and
/// explicitly whitelisted session subdirectories (never exposing `<data_dir>` root or SQLite DB).
pub fn build_seatbelt_sbpl_with_reads(
    workspace_canon: &Path,
    data_dir_canon: &Path,
    tmp_canon: &Path,
    home_canon: &Path,
    egress_proxy_port: Option<u16>,
    extra_read_dirs: &[PathBuf],
) -> String {
    build_seatbelt_sbpl_with_options(
        workspace_canon,
        data_dir_canon,
        tmp_canon,
        home_canon,
        egress_proxy_port,
        extra_read_dirs,
        false,
    )
}

/// Builds a strict macOS Seatbelt SBPL profile with optional workspace read-only enforcement.
pub fn build_seatbelt_sbpl_with_options(
    workspace_canon: &Path,
    data_dir_canon: &Path,
    tmp_canon: &Path,
    home_canon: &Path,
    egress_proxy_port: Option<u16>,
    extra_read_dirs: &[PathBuf],
    read_only: bool,
) -> String {
    // Accept raw temp paths from tests/callers as well as pre-canonicalized paths from
    // `run_sandboxed_shell`; macOS resolves `/var` to `/private/var`, which would otherwise
    // break precise session-subpath exemptions.
    let workspace_canon = canon_or_self(workspace_canon);
    let data_dir_canon = canon_or_self(data_dir_canon);
    let workspace_canon = workspace_canon.as_path();
    let data_dir_canon = data_dir_canon.as_path();
    let ws = sbpl_escape(&workspace_canon.to_string_lossy());
    let data = sbpl_escape(&data_dir_canon.to_string_lossy());
    let tmp = sbpl_escape(&tmp_canon.to_string_lossy());
    let ssh = sbpl_escape(&home_canon.join(".ssh").to_string_lossy());
    let aws = sbpl_escape(&home_canon.join(".aws").to_string_lossy());
    let gnupg = sbpl_escape(&home_canon.join(".gnupg").to_string_lossy());
    let host_gitconfig = sbpl_escape(&home_canon.join(".gitconfig").to_string_lossy());
    let host_git_config_dir = sbpl_escape(&home_canon.join(".config/git").to_string_lossy());
    let host_netrc = sbpl_escape(&home_canon.join(".netrc").to_string_lossy());
    let host_keychains = sbpl_escape(&home_canon.join("Library/Keychains").to_string_lossy());
    let db = sbpl_escape(&data_dir_canon.join("enterprise_agent.db").to_string_lossy());
    let runtime = sbpl_escape(&data_dir_canon.join("mcp-runtime").to_string_lossy());
    let mcp_credentials = sbpl_escape(&data_dir_canon.join("mcp_credentials.json").to_string_lossy());
    let git_hooks = sbpl_escape(&workspace_canon.join(".git/hooks").to_string_lossy());
    let git_config = sbpl_escape(&workspace_canon.join(".git/config").to_string_lossy());
    let vscode = sbpl_escape(&workspace_canon.join(".vscode").to_string_lossy());
    // Also protect custom git hooks / worktree metadata discovered by `xai-grok-sandbox` (`GitConfigEnv`).
    let mut extra_write_denies = String::new();
    let git_env = xai_grok_sandbox::command::GitConfigEnv::from_host();
    let _ = git_env;
    if let Ok(git_file) = std::fs::read_to_string(workspace_canon.join(".git"))
        && let Some(rest) = git_file.trim().strip_prefix("gitdir:")
    {
        let raw_dir = PathBuf::from(rest.trim());
        let resolved = if raw_dir.is_absolute() {
            raw_dir
        } else {
            workspace_canon.join(raw_dir)
        };
        let canon_gitdir = canon_or_self(&resolved);
        let esc_hooks = sbpl_escape(&canon_gitdir.join("hooks").to_string_lossy());
        let esc_cfg = sbpl_escape(&canon_gitdir.join("config").to_string_lossy());
        extra_write_denies.push_str(&format!(
            " (subpath \"{esc_hooks}\") (literal \"{esc_cfg}\")"
        ));
    }

    let mut read_exemptions = format!(
        "         (allow file-read* (subpath \"{tmp}\"))\n         (allow file-read* (subpath \"{ws}\"))\n"
    );
    for toolchain_rel in [".cargo", ".rustup"] {
        let toolchain_dir = home_canon.join(toolchain_rel);
        if toolchain_dir.exists() {
            let escaped = sbpl_escape(&canon_or_self(&toolchain_dir).to_string_lossy());
            read_exemptions.push_str(&format!(
                "         (allow file-read* (subpath \"{escaped}\"))\n"
            ));
        }
    }
    let home_deny_rule = if home_canon != Path::new("/") {
        let home_esc = sbpl_escape(&home_canon.to_string_lossy());
        format!("         (deny file-read* (subpath \"{home_esc}\") (subpath \"{data}\"))\n")
    } else {
        format!("         (deny file-read* (subpath \"{data}\"))\n")
    };
    let mut seen_exemptions = std::collections::HashSet::new();
    seen_exemptions.insert(workspace_canon.to_path_buf());
    let sessions_root = data_dir_canon.join("sessions");
    for dir in extra_read_dirs {
        let canon = canon_or_self(dir);
        // Defense in depth: only `<data_dir>/sessions/<session_id>/{attachments,mcp}[/...]` may be
        // exempted. Never expose the SQLite DB, the data root, the sessions root, a whole session
        // directory, or another unrelated path even if a caller passes one by mistake.
        let Ok(relative) = canon.strip_prefix(&sessions_root) else {
            continue;
        };
        let mut components = relative.components();
        let Some(Component::Normal(_session_id)) = components.next() else {
            continue;
        };
        let allowed_scope = matches!(
            components.next(),
            Some(Component::Normal(scope)) if scope == "attachments" || scope == "mcp"
        );
        if !allowed_scope || canon == data_dir_canon || canon == sessions_root {
            continue;
        }
        if seen_exemptions.insert(canon.clone()) {
            let escaped = sbpl_escape(&canon.to_string_lossy());
            read_exemptions.push_str(&format!(
                "         (allow file-read* (subpath \"{escaped}\"))\n"
            ));
        }
    }

    let write_allow_rule = if read_only {
        format!(
            "         (allow file-write* (subpath \"{tmp}\") (literal \"/dev/null\") (literal \"/dev/tty\") (literal \"/dev/dtracehelper\"))"
        )
    } else {
        format!(
            "         (allow file-write* (subpath \"{ws}\") (subpath \"{tmp}\") (literal \"/dev/null\") (literal \"/dev/tty\") (literal \"/dev/dtracehelper\"))"
        )
    };

    let net_rule = match egress_proxy_port {
        // macOS Seatbelt `(remote tcp ...)` only accepts `*` or `localhost` (which covers loopback 127.0.0.1 / ::1);
        // passing a literal IP like "127.0.0.1:{port}" causes `sandbox-exec: host must be * or localhost` (exit 65).
        Some(port) => format!(
            "(allow network-outbound (remote tcp \"localhost:{port}\"))\n\
             (allow network-outbound (literal \"/private/var/run/mDNSResponder\"))"
        ),
        None => "(deny network*)".to_string(),
    };

    format!(
        "(version 1)\n\
         (deny default)\n\
         (allow process* signal sysctl-read mach-lookup ipc-posix-shm* pseudo-tty)\n\
         (allow file-read*)\n\
{home_deny_rule}\
{read_exemptions}\
{write_allow_rule}\n\
         (deny file-write* (subpath \"{git_hooks}\") (literal \"{git_config}\") (subpath \"{vscode}\"){extra_write_denies})\n\
         (deny file-read* (subpath \"{ssh}\") (subpath \"{aws}\") (subpath \"{gnupg}\") (literal \"{host_gitconfig}\") (subpath \"{host_git_config_dir}\") (literal \"{host_netrc}\") (subpath \"{host_keychains}\"))\n\
         (deny file-read* file-write* (literal \"{db}\") (literal \"{db}-wal\") (literal \"{db}-shm\") (literal \"{mcp_credentials}\") (subpath \"{runtime}\"))\n\
         {net_rule}\n"
    )
}

#[cfg(not(windows))]
fn build_scrubbed_env_map(
    tmp_canon: &Path,
    sandbox_home: &Path,
    proxy: Option<(SocketAddr, String)>,
    git_relay: Option<(&str, &str)>,
) -> HashMap<String, String> {
    // Commands run without a login profile. macOS path_helper would otherwise
    // put /usr/bin shims ahead of the configured Python and Git toolchains.
    let inherited_path = std::env::var("PATH")
        .unwrap_or_else(|_| "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".to_string());
    let lang = std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".to_string());

    let mut env: HashMap<String, String> = HashMap::new();
    env.insert("PATH".into(), inherited_path);
    env.insert("HOME".into(), sandbox_home.to_string_lossy().into_owned());
    env.insert("TMPDIR".into(), tmp_canon.to_string_lossy().into_owned());
    // zsh uses TMPPREFIX for heredocs and process substitution even with
    // TMPDIR set. Its default /tmp/zsh is outside this command's sandbox.
    env.insert("TMPPREFIX".into(), tmp_canon.join("zsh").to_string_lossy().into_owned());
    env.insert("LANG".into(), lang);
    env.insert("TERM".into(), "xterm-256color".into());
    env.insert("CI".into(), "1".into());
    env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    env.insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
    env.insert("GIT_CONFIG_GLOBAL".into(), "/dev/null".into());
    env.insert("GIT_TEMPLATE_DIR".into(), String::new());
    env.insert("GIT_ASKPASS".into(), String::new());
    env.insert("SSH_ASKPASS".into(), String::new());
    env.insert("GCM_INTERACTIVE".into(), "never".into());
    env.insert(
        "MPLCONFIGDIR".into(),
        tmp_canon.join("mpl").to_string_lossy().into_owned(),
    );
    env.insert("PYTHONIOENCODING".into(), "utf-8".into());
    if let Some(path) = std::env::var_os("EA_OFFICE_PYTHON").map(PathBuf::from)
        && path.is_absolute()
        && path.is_file()
    {
        env.insert("EA_OFFICE_PYTHON".into(), path.to_string_lossy().into_owned());
    }

    if let Some((_addr, proxy_url)) = proxy {
        env.insert("HTTP_PROXY".into(), proxy_url.clone());
        env.insert("HTTPS_PROXY".into(), proxy_url.clone());
        env.insert("ALL_PROXY".into(), proxy_url.clone());
        env.insert("http_proxy".into(), proxy_url.clone());
        env.insert("https_proxy".into(), proxy_url);
        env.insert("NO_PROXY".into(), String::new());
    }

    if let Some((local, remote)) = git_relay {
        env.insert("GIT_CONFIG_COUNT".into(), "2".into());
        env.insert("GIT_CONFIG_KEY_0".into(), format!("url.{local}.insteadOf"));
        env.insert("GIT_CONFIG_VALUE_0".into(), remote.to_string());
        env.insert("GIT_CONFIG_KEY_1".into(), format!("http.{local}.proxy"));
        env.insert("GIT_CONFIG_VALUE_1".into(), String::new());
        env.insert("NO_PROXY".into(), "127.0.0.1".into());
        env.insert("no_proxy".into(), "127.0.0.1".into());
    }

    // Defense-in-depth env filter powered by `xai-grok-sandbox::command::env::EnvGlobs`
    // ensuring no secret-shaped variables or agent sockets ever survive.
    if let Ok(secret_globs) = xai_grok_sandbox::command::env::EnvGlobs::new(vec![
        "*_API_KEY".to_string(),
        "*_SECRET*".to_string(),
        "*_TOKEN".to_string(),
        "EA_BROKER_HEADER_*".to_string(),
        "AWS_*".to_string(),
        "SSH_*".to_string(),
        "GPG_AGENT_INFO".to_string(),
    ]) {
        env.retain(|k, _| !secret_globs.is_match(std::ffi::OsStr::new(k)) || k == "SSH_ASKPASS");
    }

    env
}

#[cfg(not(windows))]
fn configure_child_env(
    cmd: &mut Command,
    ws_canon: &Path,
    tmp_canon: &Path,
    sandbox_home: &Path,
    proxy: Option<(SocketAddr, String)>,
    git_relay: Option<(&str, &str)>,
) {
    let env = build_scrubbed_env_map(tmp_canon, sandbox_home, proxy, git_relay);
    cmd.current_dir(ws_canon)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear();
    for (k, v) in env {
        cmd.env(k, v);
    }
}

fn canon_or_self(path: &Path) -> PathBuf {
    if let Ok(c) = dunce::canonicalize(path) {
        return c;
    }
    // Canonicalize the deepest existing ancestor so non-existent session subdirs still resolve `/var` -> `/private/var`.
    let mut tail = Vec::new();
    let mut cur = path;
    while !cur.exists() {
        let Some(name) = cur.file_name() else {
            return path.to_path_buf();
        };
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            return path.to_path_buf();
        };
        cur = parent;
    }
    let mut base = dunce::canonicalize(cur).unwrap_or_else(|_| cur.to_path_buf());
    for part in tail.into_iter().rev() {
        base.push(part);
    }
    base
}

fn sbpl_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(unix)]
fn kill_process_group(pid: Option<u32>) {
    if let Some(p) = pid
        && let Ok(pgid) = i32::try_from(p)
        && pgid > 0
    {
        unsafe {
            let _ = libc::killpg(pgid, libc::SIGKILL);
        }
    }
}

#[cfg(all(not(unix), not(windows)))]
fn kill_process_group(_pid: Option<u32>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seatbelt_filters_exemptions_to_session_attachment_and_mcp_subpaths() {
        let ws = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let session = data.path().join("sessions/sess_current");
        let attachments = session.join("attachments");
        let mcp = session.join("mcp");
        let other = data.path().join("sessions/sess_other/attachments");
        std::fs::create_dir_all(&attachments).unwrap();
        std::fs::create_dir_all(&mcp).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(data.path().join("enterprise_agent.db"), b"secret sqlite").unwrap();

        let sbpl = build_seatbelt_sbpl_with_reads(
            ws.path(),
            data.path(),
            ws.path(),
            ws.path(),
            None,
            &[
                attachments.clone(),
                mcp.clone(),
                data.path().to_path_buf(),
                data.path().join("sessions").to_path_buf(),
                session.clone(),
                data.path().join("enterprise_agent.db"),
            ],
        );

        assert!(sbpl.contains(&format!(
            "(allow file-read* (subpath \"{}\"))",
            sbpl_escape(&canon_or_self(&attachments).to_string_lossy())
        )));
        assert!(sbpl.contains(&format!(
            "(allow file-read* (subpath \"{}\"))",
            sbpl_escape(&canon_or_self(&mcp).to_string_lossy())
        )));
        let escaped_data = sbpl_escape(&canon_or_self(data.path()).to_string_lossy());
        let escaped_sessions =
            sbpl_escape(&canon_or_self(&data.path().join("sessions")).to_string_lossy());
        let escaped_session = sbpl_escape(&canon_or_self(&session).to_string_lossy());
        let escaped_other = sbpl_escape(&canon_or_self(&other).to_string_lossy());
        assert!(
            !sbpl.contains(&format!("(allow file-read* (subpath \"{escaped_data}\"))")),
            "data_dir root must never be re-allowed"
        );
        assert!(
            !sbpl.contains(&format!("(allow file-read* (subpath \"{escaped_sessions}\"))")),
            "sessions root must never be re-allowed"
        );
        assert!(
            !sbpl.contains(&format!("(allow file-read* (subpath \"{escaped_session}\"))")),
            "whole session directory must never be re-allowed"
        );
        assert!(
            !sbpl.contains(&format!("(allow file-read* (subpath \"{escaped_other}\"))")),
            "another session's attachments must never be re-allowed"
        );
        assert!(sbpl.contains("(deny file-read*"));
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn heredocs_use_private_scratch_even_with_reused_call_ids() {
        let ws = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let run = |file: &str| {
            let mut req = ShellExecRequest::simple(
                "same",
                format!("cat > {file} <<'PY'\nprint(123)\nPY\nprint -r -- \"$TMPDIR\" > {file}.tmp"),
                ws.path().to_owned(),
                data.path().to_owned(),
                std::time::Duration::from_secs(10),
            );
            req.require_sandbox = true;
            run_sandboxed_shell(req, None, None, CancellationToken::new())
        };
        let (a, b) = tokio::join!(run("a"), run("b"));
        let mut dirs = Vec::new();
        for (file, result) in [("a", a), ("b", b)] {
            let result = result.unwrap();
            assert_eq!(result.exit_code, 0, "{}", result.llm_output);
            assert_eq!(std::fs::read_to_string(ws.path().join(file)).unwrap(), "print(123)\n");
            let dir = std::fs::read_to_string(ws.path().join(format!("{file}.tmp"))).unwrap();
            assert!(!Path::new(dir.trim()).exists());
            dirs.push(dir);
        }
        assert_ne!(dirs[0], dirs[1]);
    }

    #[tokio::test]
    async fn macos_seatbelt_allows_workspace_and_blocks_protected_paths() {
        if !cfg!(target_os = "macos") {
            return;
        }
        let ws = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(ws.path().join(".git/hooks")).unwrap();

        // 1. Writing inside workspace succeeds
        let mut ok_req = ShellExecRequest::simple(
            "t1",
            "echo hello > ok.txt && cat ok.txt",
            ws.path().to_path_buf(),
            data.path().to_path_buf(),
            std::time::Duration::from_secs(10),
        );
        ok_req.require_sandbox = true;
        let ok_res = run_sandboxed_shell(ok_req, None, None, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(ok_res.exit_code, 0, "stdout/stderr: {}", ok_res.llm_output);
        assert!(ws.path().join("ok.txt").exists());

        // 2. Writing to .git/hooks/pwn fails
        let hook_req = ShellExecRequest::simple(
            "t2",
            "echo pwn > .git/hooks/pre-commit",
            ws.path().to_path_buf(),
            data.path().to_path_buf(),
            std::time::Duration::from_secs(10),
        );
        let hook_res = run_sandboxed_shell(hook_req, None, None, CancellationToken::new())
            .await
            .unwrap();
        assert_ne!(hook_res.exit_code, 0);
        assert!(!ws.path().join(".git/hooks/pre-commit").exists());

        // 3. Writing outside workspace fails
        let out_target = outside.path().join("escape.txt");
        let esc_req = ShellExecRequest::simple(
            "t3",
            format!("echo escape > '{}'", out_target.display()),
            ws.path().to_path_buf(),
            data.path().to_path_buf(),
            std::time::Duration::from_secs(10),
        );
        let esc_res = run_sandboxed_shell(esc_req, None, None, CancellationToken::new())
            .await
            .unwrap();
        assert_ne!(esc_res.exit_code, 0);
        assert!(!out_target.exists());

        // 4. Child environment is scrubbed of sensitive keys & host HOME
        let env_req = ShellExecRequest::simple(
            "t4",
            "printenv DEEPSEEK_API_KEY || echo SCRUBBED; echo HOME_IS=$HOME; printenv GIT_CONFIG_GLOBAL",
            ws.path().to_path_buf(),
            data.path().to_path_buf(),
            std::time::Duration::from_secs(10),
        );
        let env_res = run_sandboxed_shell(env_req, None, None, CancellationToken::new())
            .await
            .unwrap();
        assert!(env_res.llm_output.contains("SCRUBBED"));
        assert!(env_res.llm_output.contains("GIT_CONFIG_GLOBAL=/dev/null") || env_res.llm_output.contains("/dev/null"));
        assert!(env_res.llm_output.contains("ea-sbx-"), "expected sandbox HOME: {}", env_res.llm_output);

        // 5. Read-only mode blocks workspace file writes while allowing read-only inspection
        let mut ro_req = ShellExecRequest::simple(
            "t5_ro",
            "cat ok.txt && echo mut > ro_blocked.txt",
            ws.path().to_path_buf(),
            data.path().to_path_buf(),
            std::time::Duration::from_secs(10),
        );
        ro_req.require_sandbox = true;
        ro_req.read_only = true;
        let ro_res = run_sandboxed_shell(ro_req, None, None, CancellationToken::new())
            .await
            .unwrap();
        assert_ne!(ro_res.exit_code, 0);
        assert!(ro_res.llm_output.contains("hello"));
        assert!(!ws.path().join("ro_blocked.txt").exists());
    }

    #[tokio::test]
    async fn mandatory_sandbox_fails_closed_when_sandbox_exec_missing() {
        let ws = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let mut req = ShellExecRequest::simple(
            "t_fail_closed",
            "echo should_not_run",
            ws.path().to_path_buf(),
            data.path().to_path_buf(),
            std::time::Duration::from_secs(5),
        );
        req.require_sandbox = true;
        req.sandbox_exec_override = Some(PathBuf::from("/nonexistent/sandbox-exec-missing"));
        let err = run_sandboxed_shell(req, None, None, CancellationToken::new())
            .await
            .expect_err("must fail closed when mandatory sandbox binary is unavailable");
        assert!(matches!(err, SandboxError::Unavailable(_)));
    }

    #[tokio::test]
    async fn macos_seatbelt_with_egress_proxy_allows_loopback_and_avoids_exit_65() {
        let ws = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();

        let sbpl = build_seatbelt_sbpl(ws.path(), data.path(), ws.path(), ws.path(), Some(12345));
        assert!(sbpl.contains("(remote tcp \"localhost:12345\")"));
        assert!(
            !sbpl.contains("127.0.0.1:"),
            "Seatbelt SBPL rejects literal 127.0.0.1 host with exit 65"
        );

        if !cfg!(target_os = "macos") {
            return;
        }

        let policy = std::sync::Arc::new(ea_policy::SentinelPolicy::new(
            ea_protocol::SecurityPreset::AutoSafe,
            vec![],
            None,
        ));
        let bridge = EgressProxyBridge::start(policy, false).await.unwrap();

        let req = ShellExecRequest::simple(
            "t_proxy_tcp",
            "echo SANDBOX_PROXY_READY && python3 -c \"import os,socket,urllib.parse; p=urllib.parse.urlparse(os.environ['HTTP_PROXY']); s=socket.create_connection((p.hostname,p.port),2); s.close(); print('PROXY_TCP_OK')\"",
            ws.path().to_path_buf(),
            data.path().to_path_buf(),
            std::time::Duration::from_secs(10),
        );
        let res = run_sandboxed_shell(req, Some(&bridge), None, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(res.exit_code, 0, "output: {}", res.llm_output);
        assert!(res.llm_output.contains("SANDBOX_PROXY_READY"));
        assert!(res.llm_output.contains("PROXY_TCP_OK"));
        assert!(!res.llm_output.contains("host must be"));
    }
}
