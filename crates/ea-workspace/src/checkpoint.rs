use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use ea_protocol::{CheckpointRecord, now_ms};
use uuid::Uuid;

use crate::WorkspaceError;

fn detached_git() -> Command {
    let mut cmd = Command::new("git");
    xai_tty_utils::detach_std_command(&mut cmd);
    cmd
}

/// Non-invasive Shadow Git checkpoint manager.
/// Keeps a bare Git object store in `<data_dir>/checkpoints/<session_id>/git`
/// and NEVER mutates the user's `<workspace>/.git/index` or working tree history.
#[derive(Debug, Clone)]
pub struct ShadowGitCheckpointManager {
    session_id: String,
    shadow_git_dir: PathBuf,
    shadow_index: PathBuf,
}

impl ShadowGitCheckpointManager {
    pub fn new(data_dir: &Path, session_id: &str) -> Result<Self, WorkspaceError> {
        let base = data_dir.join("checkpoints").join(session_id);
        let shadow_git_dir = base.join("git");
        let shadow_index = base.join("index");

        if !shadow_git_dir.exists() {
            std::fs::create_dir_all(&shadow_git_dir)?;
            let out = detached_git()
                .arg("init")
                .arg("--bare")
                .arg(&shadow_git_dir)
                .output()?;
            if !out.status.success() {
                return Err(WorkspaceError::Checkpoint(format!(
                    "git init --bare failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                )));
            }
        }

        Ok(Self {
            session_id: session_id.to_string(),
            shadow_git_dir,
            shadow_index,
        })
    }

    pub fn create_checkpoint(
        &self,
        workspace_cwd: &Path,
        label: &str,
        previous_tree: Option<&str>,
    ) -> Result<CheckpointRecord, WorkspaceError> {
        let work_tree = dunce::canonicalize(workspace_cwd)?;

        // Stage everything in workspace using the isolated shadow index & git dir.
        let add_out = self
            .git_cmd(&work_tree)
            .args(["add", "-A", "--", "."])
            .output()?;
        if !add_out.status.success() {
            return Err(WorkspaceError::Checkpoint(format!(
                "shadow git add failed: {}",
                String::from_utf8_lossy(&add_out.stderr)
            )));
        }

        let tree_out = self.git_cmd(&work_tree).arg("write-tree").output()?;
        if !tree_out.status.success() {
            return Err(WorkspaceError::Checkpoint(format!(
                "shadow write-tree failed: {}",
                String::from_utf8_lossy(&tree_out.stderr)
            )));
        }
        let tree_sha = String::from_utf8_lossy(&tree_out.stdout).trim().to_string();

        let files_changed = if let Some(prev) = previous_tree {
            self.diff_trees(&work_tree, prev, &tree_sha)?
        } else {
            Vec::new()
        };

        Ok(CheckpointRecord {
            checkpoint_id: tree_sha,
            session_id: self.session_id.clone(),
            label: label.to_string(),
            files_changed,
            created_at_ms: now_ms(),
        })
    }

    pub fn restore_checkpoint(
        &self,
        workspace_cwd: &Path,
        target_tree_sha: &str,
    ) -> Result<usize, WorkspaceError> {
        let work_tree = dunce::canonicalize(workspace_cwd)?;

        // Record currently tracked files in the shadow index before switching trees
        // so files created after the checkpoint are cleanly deleted.
        let _ = self
            .git_cmd(&work_tree)
            .args(["add", "-A", "--", "."])
            .output();
        let current_files = self.list_index_files(&work_tree)?;

        let read_out = self
            .git_cmd(&work_tree)
            .args(["read-tree", target_tree_sha])
            .output()?;
        if !read_out.status.success() {
            return Err(WorkspaceError::Checkpoint(format!(
                "shadow read-tree failed: {}",
                String::from_utf8_lossy(&read_out.stderr)
            )));
        }

        let target_files: HashSet<String> = self
            .list_index_files(&work_tree)?
            .into_iter()
            .collect();

        // Remove files added after target checkpoint.
        let mut touched = 0usize;
        for f in current_files {
            if !target_files.contains(&f) {
                let p = work_tree.join(&f);
                if p.is_file() {
                    let _ = std::fs::remove_file(&p);
                    touched += 1;
                }
            }
        }

        let co_out = self
            .git_cmd(&work_tree)
            .args(["checkout-index", "-f", "-a"])
            .output()?;
        if !co_out.status.success() {
            return Err(WorkspaceError::Checkpoint(format!(
                "shadow checkout-index failed: {}",
                String::from_utf8_lossy(&co_out.stderr)
            )));
        }

        Ok(touched + target_files.len())
    }

    fn git_cmd(&self, work_tree: &Path) -> Command {
        let mut cmd = detached_git();
        cmd.env("GIT_DIR", &self.shadow_git_dir)
            .env("GIT_WORK_TREE", work_tree)
            .env("GIT_INDEX_FILE", &self.shadow_index)
            .current_dir(work_tree);
        cmd
    }

    fn list_index_files(&self, work_tree: &Path) -> Result<Vec<String>, WorkspaceError> {
        let out = self.git_cmd(work_tree).args(["ls-files"]).output()?;
        if !out.status.success() {
            return Ok(Vec::new());
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(ToString::to_string)
            .collect())
    }

    fn diff_trees(
        &self,
        work_tree: &Path,
        old_tree: &str,
        new_tree: &str,
    ) -> Result<Vec<String>, WorkspaceError> {
        let out = self
            .git_cmd(work_tree)
            .args(["diff-tree", "-r", "--name-only", old_tree, new_tree])
            .output()?;
        if !out.status.success() {
            return Ok(Vec::new());
        }
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(ToString::to_string)
            .collect())
    }
}

/// Creates isolated temporary workspaces for parallel subagent execution.
pub struct WorktreeGuard {
    pub path: PathBuf,
    is_git_worktree: bool,
    parent_repo: PathBuf,
}

impl WorktreeGuard {
    /// Preserve the candidate, including new files, without touching the parent index.
    pub fn archive_patch(&self, destination: &Path) -> Result<bool, WorkspaceError> {
        if !self.is_git_worktree {
            return Ok(false);
        }
        let git = |args: &[&str]| -> Result<Vec<u8>, WorkspaceError> {
            let out = detached_git()
                .current_dir(&self.path)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .args(args)
                .output()?;
            if !out.status.success() {
                return Err(WorkspaceError::Checkpoint("candidate diff failed".into()));
            }
            Ok(out.stdout)
        };
        git(&["add", "--intent-to-add", "--", "."])?;
        let diff = git(&[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--binary",
            "HEAD",
            "--",
        ])?;
        if diff.is_empty() {
            return Ok(false);
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        use std::io::Write;
        let mut file = std::fs::File::create_new(destination)?;
        file.write_all(&diff)?;
        Ok(true)
    }

    pub fn create(workspace_cwd: &Path, data_dir: &Path) -> Result<Self, WorkspaceError> {
        let canonical = dunce::canonicalize(workspace_cwd)?;
        let id = Uuid::new_v4().to_string();
        let wt_path = data_dir.join("worktrees").join(&id);
        if let Some(parent) = wt_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        if canonical.join(".git").exists() {
            let created = xai_fast_worktree::WorktreeBuilder::new(&canonical, &wt_path)
                .working_tree_mode(xai_fast_worktree::WorkingTreeMode::CleanTracked)
                .create();
            if created.is_ok() {
                return Ok(Self {
                    path: wt_path,
                    is_git_worktree: true,
                    parent_repo: canonical,
                });
            }
            let _ = std::fs::remove_dir_all(&wt_path);
            let out = detached_git()
                .current_dir(&canonical)
                .args(["worktree", "add", "--detach"])
                .arg(&wt_path)
                .arg("HEAD")
                .output()?;
            if out.status.success() {
                return Ok(Self {
                    path: wt_path,
                    is_git_worktree: true,
                    parent_repo: canonical,
                });
            }
            let _ = std::fs::remove_dir_all(&wt_path);
            return Err(WorkspaceError::Checkpoint(
                "detached worktree creation failed".into(),
            ));
        }

        // Fallback for non-git workspaces: APFS CoW reflink clone (falls back to byte copy on other filesystems)
        clone_workspace_fast(&canonical, &wt_path)?;
        Ok(Self {
            path: wt_path,
            is_git_worktree: false,
            parent_repo: canonical,
        })
    }
}

impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        if self.is_git_worktree {
            if xai_fast_worktree::remove_worktree(&self.path).is_err() {
                let _ = detached_git()
                    .current_dir(&self.parent_repo)
                    .args(["worktree", "remove", "--force"])
                    .arg(&self.path)
                    .output();
            }
        } else {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

/// Creates a persistent isolated workspace checkout (`<data_dir>/agent_worktrees/<session_id>`)
/// for a Team Bot session so concurrent users never interfere with the main repository checkout.
pub fn create_persistent_session_worktree(
    source_repo_cwd: &Path,
    data_dir: &Path,
    session_id: &str,
) -> Result<PathBuf, WorkspaceError> {
    let canonical = dunce::canonicalize(source_repo_cwd)?;
    let wt_path = data_dir.join("agent_worktrees").join(session_id);
    if wt_path.is_dir() {
        return Ok(wt_path);
    }
    if let Some(parent) = wt_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    if canonical.join(".git").exists() {
        let created = xai_fast_worktree::WorktreeBuilder::new(&canonical, &wt_path)
            .working_tree_mode(xai_fast_worktree::WorkingTreeMode::CleanTracked)
            .create();
        if created.is_ok() {
            return Ok(wt_path);
        }
        let _ = std::fs::remove_dir_all(&wt_path);
        let out = detached_git()
            .current_dir(&canonical)
            .args(["worktree", "add", "--detach"])
            .arg(&wt_path)
            .arg("HEAD")
            .output()?;
        if out.status.success() {
            return Ok(wt_path);
        }
    }

    clone_workspace_fast(&canonical, &wt_path)?;
    Ok(wt_path)
}

/// Fast recursive workspace clone powered by `reflink-copy` (macOS APFS CoW `clonefile`,
/// falling back cleanly to regular file copies on non-CoW filesystems).
pub fn clone_workspace_fast(src: &Path, dst: &Path) -> Result<(), WorkspaceError> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let src_path = entry.path();
        let dst_path = dst.join(&file_name);
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            clone_workspace_fast(&src_path, &dst_path)?;
        } else if file_type.is_file() {
            reflink_copy::reflink_or_copy(&src_path, &dst_path)?;
        } else if file_type.is_symlink() {
            #[cfg(unix)]
            if let Ok(target) = std::fs::read_link(&src_path) {
                let _ = std::os::unix::fs::symlink(target, &dst_path);
            }
        }
    }
    Ok(())
}

/// Returns cumulative `git status --short` + `git diff HEAD` (or non-git indicator) for UI inspection.
pub fn diff_worktree_status(worktree_cwd: &Path) -> Result<String, WorkspaceError> {
    if !worktree_cwd.join(".git").exists() {
        return Ok("Workspace is an isolated non-git copy (use Shadow Git checkpoints to review per-turn changes).".to_string());
    }
    let status_out = detached_git()
        .current_dir(worktree_cwd)
        .args(["status", "--short"])
        .output()?;
    let diff_out = detached_git()
        .current_dir(worktree_cwd)
        .args(["diff", "HEAD"])
        .output()?;
    let status_txt = String::from_utf8_lossy(&status_out.stdout);
    let diff_txt = String::from_utf8_lossy(&diff_out.stdout);

    let mut combined = String::new();
    if !status_txt.trim().is_empty() {
        combined.push_str("# Modified / Untracked Files\n");
        combined.push_str(status_txt.trim());
        combined.push_str("\n\n");
    }
    if !diff_txt.trim().is_empty() {
        combined.push_str(&diff_txt.chars().take(32_000).collect::<String>());
    }
    if combined.trim().is_empty() {
        Ok("Clean worktree (no uncommitted modifications relative to HEAD).".to_string())
    } else {
        Ok(combined)
    }
}

use serde::{Deserialize, Serialize};

/// Outcome of dry-run conflict checking or 3-way applying an isolated worktree patch
/// back into the original source repository checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeApplyOutcome {
    pub applied: bool,
    pub dry_run: bool,
    pub conflict: bool,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub conflicting_files: Vec<String>,
    pub message: String,
}

/// Safely previews (`dry_run = true`) or applies cumulative uncommitted worktree changes
/// (`HEAD..working-tree`) back to `source_repo_cwd` using `git apply --check --3way` / `--3way`.
pub fn apply_worktree_to_source_repo(
    worktree_cwd: &Path,
    source_repo_cwd: &Path,
    dry_run: bool,
) -> Result<WorktreeApplyOutcome, WorkspaceError> {
    if !worktree_cwd.join(".git").exists() || !source_repo_cwd.join(".git").exists() {
        return Err(WorkspaceError::Checkpoint(
            "Both worktree and source repository must be valid Git checkouts.".to_string(),
        ));
    }

    // Track untracked files with intent-to-add so they are included in `git diff HEAD`.
    let _ = detached_git()
        .current_dir(worktree_cwd)
        .args(["add", "-N", "."])
        .output();

    let names_out = detached_git()
        .current_dir(worktree_cwd)
        .args([
            "diff",
            "HEAD",
            "--name-only",
            "--",
            ".",
        ])
        .output()?;
    if !names_out.status.success() {
        let stderr = String::from_utf8_lossy(&names_out.stderr).trim().to_string();
        return Err(WorkspaceError::Checkpoint(format!(
            "Failed to inspect worktree changes: {stderr}"
        )));
    }
    let changed_files: Vec<String> = String::from_utf8_lossy(&names_out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToString::to_string)
        .collect();

    if changed_files.is_empty() {
        return Ok(WorktreeApplyOutcome {
            applied: false,
            dry_run,
            conflict: false,
            changed_files,
            conflicting_files: Vec::new(),
            message: "Worktree has no uncommitted changes to apply.".to_string(),
        });
    }

    let diff_out = detached_git()
        .current_dir(worktree_cwd)
        .args([
            "diff",
            "HEAD",
            "--binary",
            "--full-index",
            "--",
            ".",
        ])
        .output()?;
    if !diff_out.status.success() {
        let stderr = String::from_utf8_lossy(&diff_out.stderr).trim().to_string();
        return Err(WorkspaceError::Checkpoint(format!(
            "Failed to export worktree patch: {stderr}"
        )));
    }
    if diff_out.stdout.is_empty() {
        return Ok(WorktreeApplyOutcome {
            applied: false,
            dry_run,
            conflict: false,
            changed_files: Vec::new(),
            conflicting_files: Vec::new(),
            message: "Worktree diff is empty.".to_string(),
        });
    }

    let patch_path = std::env::temp_dir().join(format!("ea_wt_apply_{}.patch", Uuid::new_v4()));
    std::fs::write(&patch_path, &diff_out.stdout)?;

    // Strict `--check` without `--3way` fails before touching `source_repo_cwd` on any conflict
    // instead of writing `<<<<<<< ours` conflict markers into the user's checkout.
    let check_out = detached_git()
        .current_dir(source_repo_cwd)
        .args(["apply", "--check"])
        .arg(&patch_path)
        .output();

    let check_out = match check_out {
        Ok(o) => o,
        Err(e) => {
            let _ = std::fs::remove_file(&patch_path);
            return Err(e.into());
        }
    };

    if !check_out.status.success() {
        let _ = std::fs::remove_file(&patch_path);
        let msg = format!(
            "{}\n{}",
            String::from_utf8_lossy(&check_out.stderr),
            String::from_utf8_lossy(&check_out.stdout)
        )
        .trim()
        .to_string();
        let conflicting_files = parse_conflicting_files_from_git_apply(&msg, &changed_files);
        return Ok(WorktreeApplyOutcome {
            applied: false,
            dry_run,
            conflict: true,
            changed_files,
            conflicting_files,
            message: if msg.is_empty() {
                "3-way patch dry-run check detected conflicts.".to_string()
            } else {
                msg
            },
        });
    }

    if dry_run {
        let _ = std::fs::remove_file(&patch_path);
        return Ok(WorktreeApplyOutcome {
            applied: false,
            dry_run: true,
            conflict: false,
            changed_files,
            conflicting_files: Vec::new(),
            message: "Dry-run conflict check passed cleanly.".to_string(),
        });
    }

    let apply_out = detached_git()
        .current_dir(source_repo_cwd)
        .args(["apply"])
        .arg(&patch_path)
        .output();
    let _ = std::fs::remove_file(&patch_path);
    let apply_out = apply_out?;

    if !apply_out.status.success() {
        let msg = format!(
            "{}\n{}",
            String::from_utf8_lossy(&apply_out.stderr),
            String::from_utf8_lossy(&apply_out.stdout)
        )
        .trim()
        .to_string();
        let conflicting_files = parse_conflicting_files_from_git_apply(&msg, &changed_files);
        return Ok(WorktreeApplyOutcome {
            applied: false,
            dry_run: false,
            conflict: true,
            changed_files,
            conflicting_files,
            message: if msg.is_empty() {
                "Failed to apply worktree patch cleanly.".to_string()
            } else {
                msg
            },
        });
    }

    Ok(WorktreeApplyOutcome {
        applied: true,
        dry_run: false,
        conflict: false,
        changed_files,
        conflicting_files: Vec::new(),
        message: "Applied worktree patch cleanly to source repository.".to_string(),
    })
}

fn parse_conflicting_files_from_git_apply(stderr: &str, changed_files: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for line in stderr.lines() {
        let trimmed = line.trim();
        let rest = trimmed
            .strip_prefix("error: patch failed:")
            .or_else(|| trimmed.strip_prefix("error:"))
            .map(str::trim);
        if let Some(after) = rest {
            let candidate = after.split(':').next().unwrap_or("").trim();
            if !candidate.is_empty()
                && !candidate.contains(' ')
                && !found.contains(&candidate.to_string())
            {
                found.push(candidate.to_string());
                continue;
            }
        }
        for f in changed_files {
            if trimmed.contains(f.as_str()) && !found.contains(f) {
                found.push(f.clone());
            }
        }
    }
    if found.is_empty() {
        changed_files.to_vec()
    } else {
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shadow_checkpoint_restores_without_touching_user_git_index() {
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();

        // Initialize a real user git repo with an initial commit
        assert!(Command::new("git").current_dir(ws.path()).arg("init").output().unwrap().status.success());
        Command::new("git").current_dir(ws.path()).args(["config", "user.email", "test@ea.local"]).output().unwrap();
        Command::new("git").current_dir(ws.path()).args(["config", "user.name", "EA"]).output().unwrap();

        let f1 = ws.path().join("hello.txt");
        std::fs::write(&f1, "v1\n").unwrap();
        Command::new("git").current_dir(ws.path()).args(["add", "hello.txt"]).output().unwrap();
        Command::new("git").current_dir(ws.path()).args(["commit", "-m", "init"]).output().unwrap();

        let user_index_before = std::fs::read(ws.path().join(".git/index")).unwrap();

        let mgr = ShadowGitCheckpointManager::new(data.path(), "sess-1").unwrap();
        let cp1 = mgr.create_checkpoint(ws.path(), "initial", None).unwrap();

        // Mutate file & add extra file
        std::fs::write(&f1, "v2-mutated\n").unwrap();
        let f2 = ws.path().join("extra.txt");
        std::fs::write(&f2, "unwanted\n").unwrap();
        let cp2 = mgr
            .create_checkpoint(ws.path(), "after edit", Some(&cp1.checkpoint_id))
            .unwrap();
        assert!(cp2.files_changed.contains(&"extra.txt".to_string()));

        // Restore back to cp1
        mgr.restore_checkpoint(ws.path(), &cp1.checkpoint_id).unwrap();
        assert_eq!(std::fs::read_to_string(&f1).unwrap(), "v1\n");
        assert!(!f2.exists());

        // User's own .git/index must be untouched
        let user_index_after = std::fs::read(ws.path().join(".git/index")).unwrap();
        assert_eq!(user_index_before, user_index_after);
    }

    #[test]
    fn clone_workspace_fast_preserves_files_and_subdirs() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("sub")).unwrap();
        std::fs::write(src.path().join("a.txt"), "alpha").unwrap();
        std::fs::write(src.path().join("sub").join("b.txt"), "beta").unwrap();

        let target = dst.path().join("clone");
        clone_workspace_fast(src.path(), &target).unwrap();
        assert_eq!(std::fs::read_to_string(target.join("a.txt")).unwrap(), "alpha");
        assert_eq!(std::fs::read_to_string(target.join("sub/b.txt")).unwrap(), "beta");
    }
}
