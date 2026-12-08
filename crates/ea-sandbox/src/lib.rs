pub mod git_relay;
pub mod egress;
mod output;
pub mod seatbelt;
#[cfg(windows)]
mod windows;

pub use seatbelt::{run_sandboxed_shell, run_sandboxed_shell_with_git};

use std::path::PathBuf;
use std::time::Duration;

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
    #[error("sandbox spawn failed: {0}")]
    Spawn(String),
    #[error("egress proxy error: {0}")]
    Proxy(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}
