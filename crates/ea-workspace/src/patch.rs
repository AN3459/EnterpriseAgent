use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::fs_tools::unified_diff;
use crate::{WorkspaceError, relative_display, resolve_workspace_path};

#[derive(Debug, Clone)]
pub struct FileDiffResult {
    pub path: String,
    pub unified_diff: String,
}

#[derive(Debug)]
enum PatchOp {
    Add {
        path: String,
        lines: Vec<String>,
    },
    Delete {
        path: String,
    },
    Update {
        path: String,
        move_to: Option<String>,
        hunks: Vec<Hunk>,
    },
}

#[derive(Debug)]
struct Hunk {
    old_lines: Vec<String>,
    new_lines: Vec<String>,
}

/// Returns canonical workspace paths for files that `patch_text` intends to update or delete
/// without mutating anything on disk, enabling pre-write optimistic lock verification.
pub fn patch_modified_paths(
    workspace_root: &Path,
    patch_text: &str,
) -> Result<Vec<PathBuf>, WorkspaceError> {
    let ops = parse_patch(patch_text)?;
    let mut paths = Vec::new();
    for op in ops {
        match op {
            PatchOp::Update { path, .. } | PatchOp::Delete { path } => {
                let full = resolve_workspace_path(workspace_root, &path, true)?;
                if !paths.contains(&full) {
                    paths.push(full);
                }
            }
            PatchOp::Add { .. } => {}
        }
    }
    Ok(paths)
}

/// Applies a Codex-format `*** Begin Patch` ... `*** End Patch` transactionally.
/// All hunks across all files are validated and computed in memory before any write occurs.
pub fn apply_patch(
    workspace_root: &Path,
    patch_text: &str,
) -> Result<Vec<FileDiffResult>, WorkspaceError> {
    let ops = parse_patch(patch_text)?;
    if ops.is_empty() {
        return Err(WorkspaceError::Patch("patch contains no file operations".to_string()));
    }

    // Stage virtual file state in memory so multi-file updates or failure rollback stay atomic.
    let mut staged: HashMap<PathBuf, Option<String>> = HashMap::new();
    let mut originals: HashMap<PathBuf, String> = HashMap::new();
    let mut ordered_targets: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();

    for op in ops {
        match op {
            PatchOp::Add { path, lines } => {
                let full = resolve_workspace_path(workspace_root, &path, true)?;
                if full.exists() && !matches!(staged.get(&full), Some(None)) {
                    return Err(WorkspaceError::Patch(format!(
                        "cannot add existing file: {path}"
                    )));
                }
                let content = if lines.is_empty() {
                    String::new()
                } else {
                    format!("{}\n", lines.join("\n"))
                };
                originals.entry(full.clone()).or_default();
                staged.insert(full.clone(), Some(content));
                ordered_targets.push((full, None));
            }
            PatchOp::Delete { path } => {
                let full = resolve_workspace_path(workspace_root, &path, true)?;
                let current = load_staged_or_disk(&full, &staged)?;
                originals.entry(full.clone()).or_insert(current);
                staged.insert(full.clone(), None);
                ordered_targets.push((full, None));
            }
            PatchOp::Update {
                path,
                move_to,
                hunks,
            } => {
                let src_full = resolve_workspace_path(workspace_root, &path, true)?;
                let current = load_staged_or_disk(&src_full, &staged)?;
                originals.entry(src_full.clone()).or_insert_with(|| current.clone());
                let updated = apply_hunks_3pass(&path, &current, &hunks)?;
                if let Some(dest) = move_to {
                    let dest_full = resolve_workspace_path(workspace_root, &dest, true)?;
                    staged.insert(src_full.clone(), None);
                    originals.entry(dest_full.clone()).or_default();
                    staged.insert(dest_full.clone(), Some(updated));
                    ordered_targets.push((dest_full, Some(src_full)));
                } else {
                    staged.insert(src_full.clone(), Some(updated));
                    ordered_targets.push((src_full, None));
                }
            }
        }
    }

    // Commit phase (all validations passed).
    let mut diffs = Vec::new();
    for (full, content_opt) in &staged {
        match content_opt {
            Some(content) => {
                if let Some(parent) = full.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(full, content)?;
            }
            None => {
                if full.exists() {
                    std::fs::remove_file(full)?;
                }
            }
        }
    }

    let mut seen = std::collections::HashSet::new();
    for (target, _old) in ordered_targets {
        if !seen.insert(target.clone()) {
            continue;
        }
        let rel = relative_display(workspace_root, &target);
        let old_txt = originals.get(&target).map(String::as_str).unwrap_or("");
        let new_txt = staged
            .get(&target)
            .and_then(|o| o.as_deref())
            .unwrap_or("");
        diffs.push(FileDiffResult {
            path: rel.clone(),
            unified_diff: unified_diff(&rel, old_txt, new_txt),
        });
    }

    Ok(diffs)
}

fn load_staged_or_disk(
    full: &Path,
    staged: &HashMap<PathBuf, Option<String>>,
) -> Result<String, WorkspaceError> {
    if let Some(opt) = staged.get(full) {
        return opt
            .clone()
            .ok_or_else(|| WorkspaceError::Patch(format!("file was deleted earlier in patch: {}", full.display())));
    }
    if !full.exists() {
        return Err(WorkspaceError::Patch(format!(
            "target file does not exist: {}",
            full.display()
        )));
    }
    Ok(std::fs::read_to_string(full)?)
}

fn parse_patch(text: &str) -> Result<Vec<PatchOp>, WorkspaceError> {
    let lines: Vec<&str> = text.lines().collect();
    let begin_idx = lines
        .iter()
        .position(|l| l.trim() == "*** Begin Patch" || l.trim() == "*** Begin Patch ***")
        .ok_or_else(|| WorkspaceError::Patch("missing '*** Begin Patch'".to_string()))?;
    let end_idx = lines
        .iter()
        .rposition(|l| l.trim() == "*** End Patch" || l.trim() == "*** End Patch ***")
        .ok_or_else(|| WorkspaceError::Patch("missing '*** End Patch'".to_string()))?;

    if end_idx <= begin_idx {
        return Err(WorkspaceError::Patch("malformed patch markers".to_string()));
    }

    let mut ops = Vec::new();
    let mut i = begin_idx + 1;
    while i < end_idx {
        let line = lines[i];
        if let Some(path) = line.strip_prefix("*** Add File:") {
            let path = path.trim().to_string();
            i += 1;
            let mut add_lines = Vec::new();
            while i < end_idx && !lines[i].starts_with("*** ") {
                let raw = lines[i];
                let stripped = raw.strip_prefix('+').ok_or_else(|| {
                    WorkspaceError::Patch(format!("Add File lines must start with '+': {raw}"))
                })?;
                add_lines.push(stripped.to_string());
                i += 1;
            }
            ops.push(PatchOp::Add {
                path,
                lines: add_lines,
            });
        } else if let Some(path) = line.strip_prefix("*** Delete File:") {
            ops.push(PatchOp::Delete {
                path: path.trim().to_string(),
            });
            i += 1;
        } else if let Some(path) = line.strip_prefix("*** Update File:") {
            let path = path.trim().to_string();
            i += 1;
            let mut move_to = None;
            if i < end_idx
                && let Some(dest) = lines[i].strip_prefix("*** Move to:")
            {
                move_to = Some(dest.trim().to_string());
                i += 1;
            }
            let mut hunks = Vec::new();
            let mut cur_old: Vec<String> = Vec::new();
            let mut cur_new: Vec<String> = Vec::new();
            let mut in_hunk = false;

            while i < end_idx && !lines[i].starts_with("*** Update File:")
                && !lines[i].starts_with("*** Add File:")
                && !lines[i].starts_with("*** Delete File:")
            {
                let l = lines[i];
                if l.trim() == "*** End of File" {
                    i += 1;
                    continue;
                }
                if l.starts_with("@@") {
                    if in_hunk && (!cur_old.is_empty() || !cur_new.is_empty()) {
                        hunks.push(Hunk {
                            old_lines: std::mem::take(&mut cur_old),
                            new_lines: std::mem::take(&mut cur_new),
                        });
                    }
                    in_hunk = true;
                    i += 1;
                    continue;
                }
                in_hunk = true;
                if let Some(rest) = l.strip_prefix(' ') {
                    cur_old.push(rest.to_string());
                    cur_new.push(rest.to_string());
                } else if let Some(rest) = l.strip_prefix('-') {
                    cur_old.push(rest.to_string());
                } else if let Some(rest) = l.strip_prefix('+') {
                    cur_new.push(rest.to_string());
                } else if l.is_empty() {
                    cur_old.push(String::new());
                    cur_new.push(String::new());
                } else {
                    return Err(WorkspaceError::Patch(format!(
                        "unexpected line inside hunk for {path}: {l}"
                    )));
                }
                i += 1;
            }
            if !cur_old.is_empty() || !cur_new.is_empty() {
                hunks.push(Hunk {
                    old_lines: cur_old,
                    new_lines: cur_new,
                });
            }
            ops.push(PatchOp::Update {
                path,
                move_to,
                hunks,
            });
        } else if line.trim().is_empty() {
            i += 1;
        } else {
            return Err(WorkspaceError::Patch(format!(
                "unexpected directive inside patch: {line}"
            )));
        }
    }

    Ok(ops)
}

fn apply_hunks_3pass(
    rel_path: &str,
    original: &str,
    hunks: &[Hunk],
) -> Result<String, WorkspaceError> {
    let had_trailing_newline = original.ends_with('\n');
    let mut lines: Vec<String> = original.lines().map(ToString::to_string).collect();
    let mut cursor = 0usize;

    for (h_idx, hunk) in hunks.iter().enumerate() {
        if hunk.old_lines.is_empty() {
            // Pure insertion at cursor/EOF
            let insert_at = cursor.min(lines.len());
            lines.splice(insert_at..insert_at, hunk.new_lines.iter().cloned());
            cursor = insert_at + hunk.new_lines.len();
            continue;
        }
        let pos = seek_sequence(&lines, &hunk.old_lines, cursor).ok_or_else(|| {
            let snippet = hunk.old_lines.first().map(String::as_str).unwrap_or("");
            WorkspaceError::Patch(format!(
                "hunk #{} failed to match in {rel_path} near `{snippet}`",
                h_idx + 1
            ))
        })?;
        let end = pos + hunk.old_lines.len();
        lines.splice(pos..end, hunk.new_lines.iter().cloned());
        cursor = pos + hunk.new_lines.len();
    }

    let mut out = lines.join("\n");
    if (had_trailing_newline || !lines.is_empty()) && !out.is_empty() {
        out.push('\n');
    }
    Ok(out)
}

/// 3-pass fuzzy line sequence matcher:
/// 1) exact equality, 2) trim_end equality, 3) full trim equality.
fn seek_sequence(haystack: &[String], needle: &[String], start: usize) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    for pass in 0..3 {
        if let Some(pos) = find_from(haystack, needle, start, pass) {
            return Some(pos);
        }
        // Fallback search from beginning if cursor overshot
        if start > 0
            && let Some(pos) = find_from(haystack, needle, 0, pass)
        {
            return Some(pos);
        }
    }
    None
}

fn find_from(haystack: &[String], needle: &[String], start: usize, pass: usize) -> Option<usize> {
    let last_start = haystack.len().checked_sub(needle.len())?;
    for i in start..=last_start {
        let matched = needle.iter().enumerate().all(|(j, pat)| {
            let line = &haystack[i + j];
            match pass {
                0 => line == pat,
                1 => line.trim_end() == pat.trim_end(),
                _ => line.trim() == pat.trim(),
            }
        });
        if matched {
            return Some(i);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_three_pass_patch_and_atomic_rollback() {
        let tmp = tempfile::tempdir().unwrap();
        let file_a = tmp.path().join("a.rs");
        std::fs::write(&file_a, "fn main() {\n    let x = 1;  \n    println!(\"{}\", x);\n}\n")
            .unwrap();

        // Update with trailing-whitespace mismatch + indented mismatch -> Pass 2/3 resolves cleanly!
        let good_patch = "*** Begin Patch\n*** Update File: a.rs\n@@\n fn main() {\n-  let x = 1;\n+    let x = 42;\n     println!(\"{}\", x);\n }\n*** End Patch";
        let res = apply_patch(tmp.path(), good_patch).unwrap();
        assert_eq!(res.len(), 1);
        assert!(std::fs::read_to_string(&file_a).unwrap().contains("let x = 42;"));

        // Atomic rollback test: file_b add succeeds in memory, but file_a hunk fails -> neither writes.
        let bad_patch = "*** Begin Patch\n*** Add File: b.rs\n+hello\n*** Update File: a.rs\n@@\n-nonexistent line\n+boom\n*** End Patch";
        assert!(apply_patch(tmp.path(), bad_patch).is_err());
        assert!(!tmp.path().join("b.rs").exists());
    }
}
