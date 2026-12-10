pub mod checkpoint;
pub mod code_graph;
pub mod fs_tools;
pub mod fuzzy;
pub mod hunks;
pub mod patch;
pub mod watch;

use std::path::{Component, Path, PathBuf};

pub use xai_grok_paths::{AbsPathBuf, RelPathBuf, normalize_lexically};
pub use xai_grok_workspace_types as wire;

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
    let normalized = normalize_lexically(&joined);
    let resolved = canonicalize_with_nonexistent_tail(&normalized)?;

    if !path_contains(&root, &resolved) {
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

/// Resolves a read-only target inside `workspace_root` or any whitelisted external read root
/// (such as session attachments or spilled MCP outputs), never permitting write escape.
pub fn resolve_readable_path(
    workspace_root: &Path,
    extra_read_roots: &[PathBuf],
    raw_path: &str,
) -> Result<PathBuf, WorkspaceError> {
    match resolve_workspace_path(workspace_root, raw_path, false) {
        Ok(p) => Ok(p),
        Err(WorkspaceError::PathEscape(_)) => {
            let trimmed = raw_path.trim();
            let candidate = Path::new(trimmed);
            if !candidate.is_absolute() || extra_read_roots.is_empty() {
                return Err(WorkspaceError::PathEscape(trimmed.to_string()));
            }
            let normalized = normalize_lexically(candidate);
            let resolved = canonicalize_with_nonexistent_tail(&normalized)?;
            for extra in extra_read_roots {
                if extra.exists()
                    && let Ok(canon_extra) = dunce::canonicalize(extra)
                    && path_contains(&canon_extra, &resolved)
                {
                    return Ok(resolved);
                }
            }
            Err(WorkspaceError::PathEscape(trimmed.to_string()))
        }
        Err(e) => Err(e),
    }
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

fn path_contains(root: &Path, target: &Path) -> bool {
    match (
        AbsPathBuf::new(root.to_path_buf()),
        AbsPathBuf::new(target.to_path_buf()),
    ) {
        (Ok(root_abs), Ok(target_abs)) => root_abs.contains_path(&target_abs),
        _ => target.starts_with(root),
    }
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

#[cfg(test)]
mod readable_path_tests {
    use super::*;

    #[test]
    fn read_only_roots_allow_session_attachments_but_reject_db_and_sibling_paths() {
        let ws = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let attachments = data.path().join("sessions/sess_current/attachments");
        let other = data.path().join("sessions/sess_other/attachments");
        std::fs::create_dir_all(&attachments).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let attachment = attachments.join("notes.md");
        let sibling = other.join("secret.txt");
        let db = data.path().join("enterprise_agent.db");
        std::fs::write(&attachment, "attachment body\n").unwrap();
        std::fs::write(&sibling, "other session secret\n").unwrap();
        std::fs::write(&db, "SQLite format 3\0secret").unwrap();

        let roots = vec![attachments.clone()];
        let text = crate::fs_tools::read_file_lines_with_roots(
            ws.path(),
            &roots,
            attachment.to_string_lossy().as_ref(),
            None,
            None,
        )
        .unwrap();
        assert!(text.contains("attachment body"));

        for denied in [&sibling, &db] {
            let err = crate::fs_tools::read_file_lines_with_roots(
                ws.path(),
                &roots,
                denied.to_string_lossy().as_ref(),
                None,
                None,
            )
            .expect_err("path outside whitelisted attachment root must be rejected");
            assert!(matches!(err, WorkspaceError::PathEscape(_)));
        }

        // Absolute external read roots must never widen write permissions.
        let write_err = crate::fs_tools::edit_file_exact(
            ws.path(),
            attachment.to_string_lossy().as_ref(),
            "attachment body",
            "tampered",
        )
        .expect_err("edit_file must never accept extra read roots");
        assert!(matches!(write_err, WorkspaceError::PathEscape(_)));
        assert_eq!(std::fs::read_to_string(&attachment).unwrap(), "attachment body\n");
    }

    #[test]
    fn hermetic_git_with_safe_paths_and_detached_shadow_checkpoints() {
        xai_test_utils::require_git!();
        let ws = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        xai_test_utils::git::init_git_repo(ws.path());
        std::fs::write(ws.path().join("README.md"), "v1\n").unwrap();
        xai_test_utils::git::git_commit_all(ws.path(), "init");

        let resolved = resolve_workspace_path(ws.path(), "sub/../README.md", false).unwrap();
        let abs_root = AbsPathBuf::new(dunce::canonicalize(ws.path()).unwrap()).unwrap();
        let abs_file = AbsPathBuf::new(resolved).unwrap();
        assert!(abs_root.contains_path(&abs_file));

        let mgr = checkpoint::ShadowGitCheckpointManager::new(data.path(), "sess_hermetic").unwrap();
        let cp = mgr.create_checkpoint(ws.path(), "before edit", None).unwrap();
        assert!(!cp.checkpoint_id.is_empty());
    }
}
