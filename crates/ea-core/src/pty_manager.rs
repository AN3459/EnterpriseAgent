//! Persistent headless PTY session manager powered by vendored `ptyctl`
//! (`portable-pty` + `alacritty_terminal` VT100 screen buffer) with broadcast
//! output streaming for live WebSocket attachment.

#[cfg(not(windows))]
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
#[cfg(not(windows))]
use ptyctl::pty::PtyConfig;
use ptyctl::session::{PtySession,WaitCondition};
#[cfg(not(windows))]
use ptyctl::session::SessionConfig;
use ptyctl::term::ScreenOpts;
use tokio::sync::broadcast;
#[cfg(not(windows))]
use uuid::Uuid;

#[cfg(windows)]
pub(crate) const WINDOWS_PTY_UNAVAILABLE: &str =
    "Interactive PTY tools are unavailable on Windows. Use run_shell for non-interactive PowerShell commands.";

struct ManagedPty {
    session: PtySession,
    #[cfg(not(windows))]
    _scratch: Option<Arc<tempfile::TempDir>>,
}

impl std::ops::Deref for ManagedPty {
    type Target = PtySession;
    fn deref(&self) -> &PtySession {
        &self.session
    }
}

pub struct PtySessionManager {
    sessions: DashMap<String, Arc<ManagedPty>>,
}

impl Default for PtySessionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl PtySessionManager {
    pub fn new() -> Self {
        Self {
            sessions: DashMap::new(),
        }
    }

    pub fn list_ids(&self) -> Vec<String> {
        self.sessions.iter().map(|e| e.key().clone()).collect()
    }

    pub fn has_session(&self, pty_id: &str) -> bool {
        self.sessions.contains_key(pty_id)
    }

    #[cfg(windows)]
    pub async fn exec_or_open(
        &self,
        _pty_id: Option<&str>,
        _command: Option<&str>,
        _cwd: &Path,
        _cols: u16,
        _rows: u16,
        _sandbox: Option<&ea_sandbox::PtySandboxLaunch>,
        require_sandbox: bool,
    ) -> anyhow::Result<(String, String, bool)> {
        if require_sandbox {
            anyhow::bail!("Mandatory POSIX PTY sandbox is unavailable on Windows");
        }
        anyhow::bail!(WINDOWS_PTY_UNAVAILABLE)
    }

    #[cfg(not(windows))]
    #[allow(clippy::too_many_arguments)]
    pub async fn exec_or_open(
        &self,
        pty_id: Option<&str>,
        command: Option<&str>,
        cwd: &Path,
        cols: u16,
        rows: u16,
        sandbox: Option<&ea_sandbox::PtySandboxLaunch>,
        require_sandbox: bool,
    ) -> anyhow::Result<(String, String, bool)> {
        if let Some(id) = pty_id
            && let Some(existing) = self.sessions.get(id).map(|e| e.value().clone())
        {
            if let Some(cmd) = command.filter(|s| !s.trim().is_empty()) {
                let line = format!("{cmd}\n");
                let output=existing.subscribe();
                existing.send_bytes(line.as_bytes()).await?;
                await_screen_change(&existing,output).await?;
            }
            let snap = format_snapshot(id, &existing, 120).await;
            return Ok((id.to_string(), snap, false));
        }

        let id = pty_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("pty_{}", &Uuid::new_v4().to_string()[..8]));

        if require_sandbox && sandbox.is_none() {
            anyhow::bail!("Mandatory OS sandbox launch configuration is missing for PTY session");
        }

        let (argv, env) = if let Some(sbx) = sandbox {
            (sbx.argv.clone(), sbx.env.clone())
        } else {
            let argv = if let Some(cmd) = command.filter(|s| !s.trim().is_empty()) {
                vec!["/bin/zsh".to_string(), "-lc".to_string(), cmd.to_string()]
            } else {
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
                vec![shell]
            };
            (argv, HashMap::new())
        };

        let cfg = SessionConfig {
            pty: PtyConfig {
                command: argv,
                cols: cols.clamp(40, 240),
                rows: rows.clamp(12, 120),
                cwd: Some(cwd.to_path_buf()),
                clear_env: sandbox.is_some(),
                env,
            },
            timeout: None,
            linger: true,
        };
        let session = Arc::new(ManagedPty {
            session: PtySession::start(cfg).await?,
            _scratch: sandbox.map(|launch| launch.scratch.clone()),
        });
        self.sessions.insert(id.clone(), session.clone());
        tokio::time::sleep(Duration::from_millis(300)).await;
        let snap = format_snapshot(&id, &session, 120).await;
        Ok((id, snap, true))
    }

    pub async fn send_input(
        &self,
        pty_id: &str,
        input: &str,
        append_newline: bool,
        use_key_notation: bool,
    ) -> anyhow::Result<String> {
        let sess = self
            .sessions
            .get(pty_id)
            .map(|e| e.value().clone())
            .ok_or_else(|| anyhow::anyhow!("PTY session not found: {pty_id}"))?;
        let output=sess.subscribe();
        if use_key_notation {
            sess.send_keys(input).await?;
        } else if append_newline && !input.ends_with('\n') && !input.ends_with('\r') {
            sess.send_bytes(format!("{input}\n").as_bytes()).await?;
        } else {
            sess.send_bytes(input.as_bytes()).await?;
        }
        await_screen_change(&sess,output).await?;
        Ok(format_snapshot(pty_id, &sess, 120).await)
    }

    pub async fn send_raw_bytes(&self, pty_id: &str, bytes: &[u8]) -> anyhow::Result<()> {
        let sess = self
            .sessions
            .get(pty_id)
            .map(|e| e.value().clone())
            .ok_or_else(|| anyhow::anyhow!("PTY session not found: {pty_id}"))?;
        sess.send_bytes(bytes).await
    }

    pub async fn snapshot(&self, pty_id: &str, max_lines: usize) -> anyhow::Result<String> {
        let sess = self
            .sessions
            .get(pty_id)
            .map(|e| e.value().clone())
            .ok_or_else(|| anyhow::anyhow!("PTY session not found: {pty_id}"))?;
        Ok(format_snapshot(pty_id, &sess, max_lines).await)
    }

    pub fn subscribe(&self, pty_id: &str) -> Option<broadcast::Receiver<Vec<u8>>> {
        self.sessions.get(pty_id).map(|s| s.subscribe())
    }

    pub fn kill(&self, pty_id: &str) -> bool {
        self.sessions.remove(pty_id).is_some()
    }
}

/// Subscribe before writing. The PTY broadcasts before the renderer feeds the
/// grid, so a received frame alone is not a safe snapshot boundary.
async fn await_screen_change(
    session: &PtySession,
    mut output: broadcast::Receiver<Vec<u8>>,
) -> anyhow::Result<()> {
    // Silent keys and applications with echo disabled still need a bounded return.
    if tokio::time::timeout(Duration::from_secs(2), output.recv()).await.is_ok() {
        session.wait_for(WaitCondition::StableMs(80), Duration::from_secs(1)).await?;
    }
    Ok(())
}

async fn format_snapshot(pty_id: &str, sess: &PtySession, max_lines: usize) -> String {
    let status = sess.status().await;
    let screen = sess.screen(&ScreenOpts::default()).await;
    let lines: Vec<&str> = screen.lines.iter().map(String::as_str).collect();
    let keep = max_lines.max(20);
    let start = lines.len().saturating_sub(keep);
    let body = lines[start..].join("\n");
    format!(
        "[PTY {pty_id} | alive={} | pid={:?} | exit={:?} | size={}x{}]\n{}",
        status.alive, status.pid, status.exit_code, status.size.0, status.size.1, body
    )
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn sandbox_pty_keeps_only_its_own_scratch_and_environment() {
    let workspace = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let launch = ea_sandbox::prepare_pty_sandbox_launch(
        Some("cat > note <<'END'\nready\nEND\nprint -r -- \"${CARGO_MANIFEST_DIR-unset}\" >> note"),
        workspace.path(),
        data.path(),
        &[],
        None,
        true,
    )
    .await
    .unwrap();
    let scratch = launch.tmp_dir.clone();
    let manager = PtySessionManager::new();
    let (id, _, _) = manager
        .exec_or_open(None, None, workspace.path(), 80, 24, Some(&launch), true)
        .await
        .unwrap();
    drop(launch);
    assert!(scratch.exists());
    let note = workspace.path().join("note");
    for _ in 0..50 {
        if std::fs::read_to_string(&note).is_ok_and(|text| text.ends_with("unset\n")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert_eq!(std::fs::read_to_string(note).unwrap(), "ready\nunset\n");
    assert!(manager.kill(&id));
    assert!(!scratch.exists());
}
