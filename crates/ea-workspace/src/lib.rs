pub mod checkpoint;
pub mod fs_tools;
pub mod patch;

use std::path::{Component, Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    #[error("path escapes workspace root: {0}")]
    PathEscape(String),
    #[error("refusing write to protected git/editor metadata: {0}")]
    ProtectedPath(String),
    #[error("invalid path: {0}")]
    InvalidPath(String),
    #[error("patch error: {0}")]
    Patch(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("checkpoint error: {0}")]
    Checkpoint(String),
}

/// Resolves `raw_path` strictly inside `workspace_root`, handling non-existent
/// target files by canonicalizing the deepest existing ancestor.
pub fn resolve_workspace_path(
    workspace_root: &Path,
    raw_path: &str,
    for_write: bool,
) -> Result<PathBuf, WorkspaceError> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(WorkspaceError::InvalidPath("empty path".to_string()));
    }

    let root = dunce::canonicalize(workspace_root)?;
    let candidate = Path::new(trimmed);
    let joined = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        root.join(candidate)
    };

    // Normalize `.` and `..` lexically first to find deepest existing ancestor.
    let normalized = lexical_normalize(&joined);
    let resolved = canonicalize_with_nonexistent_tail(&normalized)?;

    if !resolved.starts_with(&root) {
        return Err(WorkspaceError::PathEscape(trimmed.to_string()));
    }

    if for_write {
        let rel = resolved.strip_prefix(&root).unwrap_or(Path::new(""));
        if is_protected_write_rel(rel) {
            return Err(WorkspaceError::ProtectedPath(rel.display().to_string()));
        }
    }

    Ok(resolved)
}

pub fn relative_display(workspace_root: &Path, full_path: &Path) -> String {
    let root = dunce::canonicalize(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    full_path
        .strip_prefix(&root)
        .unwrap_or(full_path)
        .to_string_lossy()
        .to_string()
}

fn is_protected_write_rel(rel: &Path) -> bool {
    let mut comps = rel.components();
    if let Some(Component::Normal(first)) = comps.next() {
        if first == ".git" {
            return true;
        }
        if first == ".vscode" {
            return matches!(comps.next(), Some(Component::Normal(c)) if c == "settings.json" || c == "tasks.json");
        }
    }
    false
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn canonicalize_with_nonexistent_tail(path: &Path) -> Result<PathBuf, WorkspaceError> {
    if path.exists() {
        return Ok(dunce::canonicalize(path)?);
    }
    let mut tail = Vec::new();
    let mut cur = path;
    while !cur.exists() {
        let Some(name) = cur.file_name() else {
            return Err(WorkspaceError::InvalidPath(path.display().to_string()));
        };
        tail.push(name.to_os_string());
        cur = cur
            .parent()
            .ok_or_else(|| WorkspaceError::InvalidPath(path.display().to_string()))?;
    }
    let mut base = dunce::canonicalize(cur)?;
    for part in tail.into_iter().rev() {
        base.push(part);
    }
    Ok(base)
}
