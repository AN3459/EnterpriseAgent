pub mod git_relay;
pub mod egress;
mod output;
pub mod seatbelt;
#[cfg(windows)]
mod windows;

pub use seatbelt::{
    PtySandboxLaunch, prepare_pty_sandbox_launch, run_sandboxed_shell, run_sandboxed_shell_with_git,
};
pub use xai_grok_sandbox as grok_sandbox;

use std::path::PathBuf;
use std::time::Duration;

/// Normalized sandbox enforcement capability across supported platforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SandboxCapability {
    MacOsSeatbelt,
    WindowsRestricted,
    Unavailable,
}

impl SandboxCapability {
    pub fn from_status(status: &str) -> Self {
        match status.trim() {
            "macos-seatbelt" => Self::MacOsSeatbelt,
            "windows-mxc-processcontainer" | "windows-restricted" => Self::WindowsRestricted,
            _ => Self::Unavailable,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MacOsSeatbelt => "macos-seatbelt",
            Self::WindowsRestricted => "windows-mxc-processcontainer",
            Self::Unavailable => "unavailable",
        }
    }

    pub fn is_enforced(self) -> bool {
        matches!(self, Self::MacOsSeatbelt | Self::WindowsRestricted)
    }
}

/// Report the host's shell sandbox capability without launching a process.
pub fn shell_sandbox_capability() -> SandboxCapability {
    SandboxCapability::from_status(shell_sandbox_status())
}

/// Report the host's shell sandbox capability without launching a process.
pub fn shell_sandbox_status() -> &'static str {
    #[cfg(windows)]
    return windows::status();

    #[cfg(not(windows))]
    if cfg!(target_os = "macos")
        && std::path::Path::new(xai_grok_sandbox::command::detect::SANDBOX_EXEC).is_file()
    {
        "macos-seatbelt"
    } else {
        "unavailable"
    }
}

#[derive(Debug, Clone)]
pub struct ShellExecRequest {
    pub call_id: String,
    pub command: String,
    pub workspace_cwd: PathBuf,
    pub data_dir: PathBuf,
    pub timeout: Duration,
    /// Session-scoped read-only directories (e.g. session attachments / spilled MCP outputs)
    /// exempted from `<data_dir>` read denial without exposing sibling sessions or DB files.
    pub extra_read_dirs: Vec<PathBuf>,
    /// Refuse execution if mandatory OS sandboxing is unavailable (never fall back silently).
    pub require_sandbox: bool,
    /// Restrict the OS sandbox to read-only access inside the workspace (e.g. Plan / Viewer mode).
    pub read_only: bool,
    /// Optional binary path override for Seatbelt (`None` uses `/usr/bin/sandbox-exec`).
    pub sandbox_exec_override: Option<PathBuf>,
}

impl ShellExecRequest {
    pub fn simple(
        call_id: impl Into<String>,
        command: impl Into<String>,
        workspace_cwd: PathBuf,
        data_dir: PathBuf,
        timeout: Duration,
    ) -> Self {
        Self {
            call_id: call_id.into(),
            command: command.into(),
            workspace_cwd,
            data_dir,
            timeout,
            extra_read_dirs: Vec::new(),
            require_sandbox: false,
            read_only: false,
            sandbox_exec_override: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ShellExecResult {
    pub exit_code: i32,
    pub timed_out: bool,
    pub cancelled: bool,
    pub llm_output: String,
    pub sandbox_mode: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("mandatory sandbox unavailable: {0}")]
    Unavailable(String),
    #[error("sandbox spawn failed: {0}")]
    Spawn(String),
    #[error("egress proxy error: {0}")]
    Proxy(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}
