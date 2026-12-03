use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::egress::EgressProxyBridge;
use crate::{SandboxError, ShellExecRequest, ShellExecResult};

const HEAD_CAP: usize = 64 * 1024;
const TAIL_CAP: usize = 64 * 1024;

/// Runs a shell command inside a macOS Seatbelt (`/usr/bin/sandbox-exec`) sandbox
/// with independent process group (`killpg`), clean env, closed stdin, and egress proxy routing.
pub async fn run_sandboxed_shell(
    req: ShellExecRequest,
    egress: Option<&EgressProxyBridge>,
    output_tx: Option<mpsc::UnboundedSender<(String, String)>>,
    cancel: CancellationToken,
) -> Result<ShellExecResult, SandboxError> {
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
    let sbpl = build_seatbelt_sbpl(&ws_canon, &data_canon, &tmp_canon, &home_canon, proxy_port);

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

    // Put child into its own process group so timeouts/interrupts reap the whole tree.
    #[cfg(unix)]
    cmd.process_group(0);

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
    let ws = sbpl_escape(&workspace_canon.to_string_lossy());
    let data = sbpl_escape(&data_dir_canon.to_string_lossy());
    let tmp = sbpl_escape(&tmp_canon.to_string_lossy());
    let ssh = sbpl_escape(&home_canon.join(".ssh").to_string_lossy());
    let aws = sbpl_escape(&home_canon.join(".aws").to_string_lossy());
    let gnupg = sbpl_escape(&home_canon.join(".gnupg").to_string_lossy());
    let git_hooks = sbpl_escape(&workspace_canon.join(".git/hooks").to_string_lossy());
    let git_config = sbpl_escape(&workspace_canon.join(".git/config").to_string_lossy());
    let vscode = sbpl_escape(&workspace_canon.join(".vscode").to_string_lossy());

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
         (allow file-write* (subpath \"{ws}\") (subpath \"{tmp}\") (literal \"/dev/null\") (literal \"/dev/tty\") (literal \"/dev/dtracehelper\"))\n\
         (deny file-write* (subpath \"{git_hooks}\") (literal \"{git_config}\") (subpath \"{vscode}\"))\n\
         {net_rule}\n"
    )
}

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
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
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

#[cfg(not(unix))]
fn kill_process_group(_pid: Option<u32>) {}

#[derive(Default)]
struct DualRingOutput {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    total_bytes: usize,
}

impl DualRingOutput {
    fn push(&mut self, chunk: &[u8]) {
        self.total_bytes = self.total_bytes.saturating_add(chunk.len());
        if self.head.len() < HEAD_CAP {
            let take = (HEAD_CAP - self.head.len()).min(chunk.len());
            self.head.extend_from_slice(&chunk[..take]);
            for &b in &chunk[take..] {
                if self.tail.len() == TAIL_CAP {
                    self.tail.pop_front();
                }
                self.tail.push_back(b);
            }
        } else {
            for &b in chunk {
                if self.tail.len() == TAIL_CAP {
                    self.tail.pop_front();
                }
                self.tail.push_back(b);
            }
        }
    }

    fn render_stripped(&self) -> String {
        let mut combined = Vec::with_capacity(self.head.len() + self.tail.len() + 64);
        combined.extend_from_slice(&self.head);
        if self.total_bytes > HEAD_CAP + TAIL_CAP {
            let omitted = self.total_bytes - (HEAD_CAP + TAIL_CAP);
            let marker = format!("\n... [truncated {omitted} bytes] ...\n");
            combined.extend_from_slice(marker.as_bytes());
        }
        let (t1, t2) = self.tail.as_slices();
        combined.extend_from_slice(t1);
        combined.extend_from_slice(t2);
        let clean = strip_ansi_escapes::strip(&combined);
        String::from_utf8_lossy(&clean).to_string()
    }
}

async fn read_stream_bounded<R: AsyncRead + Unpin>(
    reader_opt: Option<R>,
    stream_name: &str,
    tx: Option<mpsc::UnboundedSender<(String, String)>>,
) -> DualRingOutput {
    let mut ring = DualRingOutput::default();
    let Some(mut reader) = reader_opt else {
        return ring;
    };
    let mut buf = [0u8; 4096];
    let mut pending_ui = String::new();
    let mut last_flush = Instant::now();

    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                let slice = &buf[..n];
                ring.push(slice);
                if let Some(sender) = &tx {
                    pending_ui.push_str(&String::from_utf8_lossy(slice));
                    if pending_ui.len() >= 1024 || last_flush.elapsed().as_millis() >= 50 {
                        let _ = sender.send((stream_name.to_string(), std::mem::take(&mut pending_ui)));
                        last_flush = Instant::now();
                    }
                }
            }
            Err(_) => break,
        }
    }
    if let Some(sender) = &tx
        && !pending_ui.is_empty()
    {
        let _ = sender.send((stream_name.to_string(), pending_ui));
    }
    ring
}

fn format_dual_output(
    exit_code: i32,
    timed_out: bool,
    cancelled: bool,
    stdout: &DualRingOutput,
    stderr: &DualRingOutput,
) -> String {
    let mut out = format!("exit_code={exit_code}");
    if timed_out {
        out.push_str(" (TIMED OUT)");
    }
    if cancelled {
        out.push_str(" (CANCELLED)");
    }
    let s_out = stdout.render_stripped();
    let s_err = stderr.render_stripped();
    if !s_out.trim().is_empty() {
        out.push_str("\n--- stdout ---\n");
        out.push_str(s_out.trim_end());
    }
    if !s_err.trim().is_empty() {
        out.push_str("\n--- stderr ---\n");
        out.push_str(s_err.trim_end());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
