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
    let sanitized_call_id: String = req
        .call_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let raw_call_tmp = std::env::temp_dir().join(format!(
        "ea-sbx-{}-{}",
        std::process::id(),
        sanitized_call_id
    ));
    std::fs::create_dir_all(&raw_call_tmp)?;
    let tmp_canon = canon_or_self(&raw_call_tmp);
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
    let mut sbpl = build_seatbelt_sbpl_with_reads(
        &ws_canon,
        &data_canon,
        &tmp_canon,
        &home_canon,
        proxy_port,
        &req.extra_read_dirs,
    );

    if let Some(relay) = &git_relay {
        sbpl.push_str(&format!("(allow network-outbound (remote tcp \"localhost:{}\"))\n", relay.port));
    }

    let use_seatbelt = cfg!(target_os = "macos") && Path::new("/usr/bin/sandbox-exec").exists();
    let mut cmd = if use_seatbelt {
        let mut c = Command::new("/usr/bin/sandbox-exec");
        c.arg("-p").arg(&sbpl).arg("/bin/zsh").arg("-lc").arg(&req.command);
        c
    } else {
        let mut c = Command::new("/bin/zsh");
        c.arg("-lc").arg(&req.command);
        c
    };

    configure_child_env(
        &mut cmd,
        &ws_canon,
        &tmp_canon,
        &home_canon,
        proxy_cred.as_ref().map(|(a, c)| (*a, c.proxy_url(*a))),
    );

    if let Some(relay) = &git_relay {
        cmd.env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", format!("url.{}.insteadOf", relay.local))
            .env("GIT_CONFIG_VALUE_0", &relay.remote)
            .env("GIT_CONFIG_KEY_1", format!("http.{}.proxy", relay.local))
            .env("GIT_CONFIG_VALUE_1", "")
            .env("NO_PROXY", "127.0.0.1")
            .env("no_proxy", "127.0.0.1");
    }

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
    let _ = std::fs::remove_dir_all(&tmp_canon);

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

    let mut read_exemptions = format!("         (allow file-read* (subpath \"{ws}\"))\n");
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
         (deny file-read* (subpath \"{ssh}\") (subpath \"{aws}\") (subpath \"{gnupg}\") (subpath \"{data}\"))\n\
{read_exemptions}\
         (allow file-write* (subpath \"{ws}\") (subpath \"{tmp}\") (literal \"/dev/null\") (literal \"/dev/tty\") (literal \"/dev/dtracehelper\"))\n\
         (deny file-write* (subpath \"{git_hooks}\") (literal \"{git_config}\") (subpath \"{vscode}\"){extra_write_denies})\n\
         (deny file-read* file-write* (literal \"{db}\") (literal \"{db}-wal\") (literal \"{db}-shm\") (literal \"{mcp_credentials}\") (subpath \"{runtime}\"))\n\
         {net_rule}\n"
    )
}

#[cfg(not(windows))]
fn configure_child_env(
    cmd: &mut Command,
    ws_canon: &Path,
    tmp_canon: &Path,
    home_canon: &Path,
    proxy: Option<(SocketAddr, String)>,
) {
    let inherited_path = std::env::var("PATH")
        .unwrap_or_else(|_| "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".to_string());
    let lang = std::env::var("LANG").unwrap_or_else(|_| "en_US.UTF-8".to_string());

    cmd.current_dir(ws_canon)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .env("PATH", inherited_path)
        .env("HOME", home_canon)
        .env("TMPDIR", tmp_canon)
        .env("LANG", lang)
        .env("TERM", "xterm-256color")
        .env("CI", "1")
        .env("GIT_TERMINAL_PROMPT", "0");

    cmd.env("MPLCONFIGDIR", tmp_canon.join("mpl"))
        .env("PYTHONIOENCODING", "utf-8");
    if let Some(path) = std::env::var_os("EA_OFFICE_PYTHON").map(PathBuf::from)
        && path.is_absolute() && path.is_file()
    {
        cmd.env("EA_OFFICE_PYTHON", path);
    }

    // Defense-in-depth env filter powered by `xai-grok-sandbox::command::env::EnvGlobs`:
    // ensure no secret-shaped variables ever leak into child commands even if added later.
    if let Ok(secret_globs) = xai_grok_sandbox::command::env::EnvGlobs::new(vec![
        "*_API_KEY".to_string(),
        "*_SECRET*".to_string(),
        "EA_BROKER_HEADER_*".to_string(),
    ]) {
        for (k, _) in std::env::vars_os() {
            if secret_globs.is_match(&k) {
                cmd.env_remove(&k);
            }
        }
    }

    if let Some((_addr, proxy_url)) = proxy {
        cmd.env("HTTP_PROXY", &proxy_url)
            .env("HTTPS_PROXY", &proxy_url)
            .env("ALL_PROXY", &proxy_url)
            .env("http_proxy", &proxy_url)
            .env("https_proxy", &proxy_url)
            .env("NO_PROXY", "");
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
        let ok_req = ShellExecRequest {
            call_id: "t1".into(),
            command: "echo hello > ok.txt && cat ok.txt".into(),
            workspace_cwd: ws.path().to_path_buf(),
            data_dir: data.path().to_path_buf(),
            timeout: std::time::Duration::from_secs(10),
            extra_read_dirs: Vec::new(),
        };
        let ok_res = run_sandboxed_shell(ok_req, None, None, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(ok_res.exit_code, 0, "stdout/stderr: {}", ok_res.llm_output);
        assert!(ws.path().join("ok.txt").exists());

        // 2. Writing to .git/hooks/pwn fails
        let hook_req = ShellExecRequest {
            call_id: "t2".into(),
            command: "echo pwn > .git/hooks/pre-commit".into(),
            workspace_cwd: ws.path().to_path_buf(),
            data_dir: data.path().to_path_buf(),
            timeout: std::time::Duration::from_secs(10),
            extra_read_dirs: Vec::new(),
        };
        let hook_res = run_sandboxed_shell(hook_req, None, None, CancellationToken::new())
            .await
            .unwrap();
        assert_ne!(hook_res.exit_code, 0);
        assert!(!ws.path().join(".git/hooks/pre-commit").exists());

        // 3. Writing outside workspace fails
        let out_target = outside.path().join("escape.txt");
        let esc_req = ShellExecRequest {
            call_id: "t3".into(),
            command: format!("echo escape > '{}'", out_target.display()),
            workspace_cwd: ws.path().to_path_buf(),
            data_dir: data.path().to_path_buf(),
            timeout: std::time::Duration::from_secs(10),
            extra_read_dirs: Vec::new(),
        };
        let esc_res = run_sandboxed_shell(esc_req, None, None, CancellationToken::new())
            .await
            .unwrap();
        assert_ne!(esc_res.exit_code, 0);
        assert!(!out_target.exists());

        // 4. Child environment is scrubbed of sensitive keys
        let env_req = ShellExecRequest {
            call_id: "t4".into(),
            command: "printenv DEEPSEEK_API_KEY || echo SCRUBBED".into(),
            workspace_cwd: ws.path().to_path_buf(),
            data_dir: data.path().to_path_buf(),
            timeout: std::time::Duration::from_secs(10),
            extra_read_dirs: Vec::new(),
        };
        let env_res = run_sandboxed_shell(env_req, None, None, CancellationToken::new())
            .await
            .unwrap();
        assert!(env_res.llm_output.contains("SCRUBBED"));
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

        let req = ShellExecRequest {
            call_id: "t_proxy_tcp".into(),
            command: "echo SANDBOX_PROXY_READY && python3 -c \"import os,socket,urllib.parse; p=urllib.parse.urlparse(os.environ['HTTP_PROXY']); s=socket.create_connection((p.hostname,p.port),2); s.close(); print('PROXY_TCP_OK')\"".into(),
            workspace_cwd: ws.path().to_path_buf(),
            data_dir: data.path().to_path_buf(),
            timeout: std::time::Duration::from_secs(10),
            extra_read_dirs: Vec::new(),
        };
        let res = run_sandboxed_shell(req, Some(&bridge), None, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(res.exit_code, 0, "output: {}", res.llm_output);
        assert!(res.llm_output.contains("SANDBOX_PROXY_READY"));
        assert!(res.llm_output.contains("PROXY_TCP_OK"));
        assert!(!res.llm_output.contains("host must be"));
    }
}
