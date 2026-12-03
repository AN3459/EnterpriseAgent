use std::path::{Path, PathBuf};

use ignore::WalkBuilder;
use regex::RegexBuilder;
use similar::TextDiff;

use crate::{WorkspaceError, relative_display, resolve_readable_path, resolve_workspace_path};

pub fn read_file_lines(
    workspace_root: &Path,
    path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<String, WorkspaceError> {
    read_file_lines_with_roots(workspace_root, &[], path, start_line, end_line)
}

/// Reads bounded lines from a file inside `workspace_root` or an allowed external read root.
pub fn read_file_lines_with_roots(
    workspace_root: &Path,
    extra_read_roots: &[PathBuf],
    path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<String, WorkspaceError> {
    let full = resolve_readable_path(workspace_root, extra_read_roots, path)?;
    let bytes = std::fs::read(&full)?;
    let content = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return Ok(format!("[empty file: {}]", relative_display(workspace_root, &full)));
    }
    let start = start_line.unwrap_or(1).max(1);
    let default_end = (start + 249).min(lines.len());
    let end = end_line.unwrap_or(default_end).min(lines.len());
    if start > lines.len() {
        return Ok(format!(
            "[start_line {} exceeds file length {}]",
            start,
            lines.len()
        ));
    }

    let mut out = String::new();
    for idx in (start - 1)..end {
        out.push_str(&format!("{:>5}: {}\n", idx + 1, lines[idx]));
    }
    if end < lines.len() {
        out.push_str(&format!(
            "... ({} more lines, total {})",
            lines.len() - end,
            lines.len()
        ));
    }
    Ok(out)
}

pub fn list_dir_tree(
    workspace_root: &Path,
    path: &str,
    max_entries: usize,
) -> Result<String, WorkspaceError> {
    let full = resolve_workspace_path(workspace_root, path, false)?;
    let mut entries = Vec::new();
    let walker = WalkBuilder::new(&full)
        .max_depth(Some(3))
        .hidden(false)
        .filter_entry(|e| e.file_name() != ".git" && e.file_name() != "target" && e.file_name() != "node_modules")
        .build();

    for item in walker.flatten() {
        if item.path() == full {
            continue;
        }
        let rel = item
            .path()
            .strip_prefix(&full)
            .unwrap_or(item.path())
            .to_string_lossy()
            .to_string();
        let suffix = if item.file_type().is_some_and(|ft| ft.is_dir()) {
            "/"
        } else {
            ""
        };
        entries.push(format!("{rel}{suffix}"));
        if entries.len() >= max_entries {
            break;
        }
    }
    entries.sort();
    if entries.is_empty() {
        Ok("(empty directory)".to_string())
    } else {
        Ok(entries.join("\n"))
    }
}

pub fn search_files(
    workspace_root: &Path,
    pattern: &str,
    subpath: Option<&str>,
    max_matches: usize,
) -> Result<String, WorkspaceError> {
    let base = match subpath {
        Some(p) if !p.trim().is_empty() => resolve_workspace_path(workspace_root, p, false)?,
        _ => dunce::canonicalize(workspace_root)?,
    };
    let regex = RegexBuilder::new(pattern)
        .case_insensitive(false)
        .build()
        .map_err(|e| WorkspaceError::InvalidPath(format!("invalid regex: {e}")))?;

    let mut matches = Vec::new();
    let walker = WalkBuilder::new(&base)
        .hidden(false)
        .filter_entry(|e| e.file_name() != ".git" && e.file_name() != "target" && e.file_name() != "node_modules")
        .build();

    'outer: for entry in walker.flatten() {
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        if bytes.iter().take(512).any(|b| *b == 0) {
            continue; // skip binary files
        }
        let text = String::from_utf8_lossy(&bytes);
        let rel = relative_display(workspace_root, entry.path());
        for (line_idx, line) in text.lines().enumerate() {
            if regex.is_match(line) {
                matches.push(format!("{}:{}: {}", rel, line_idx + 1, line.trim_end()));
                if matches.len() >= max_matches {
                    break 'outer;
                }
            }
        }
    }

    if matches.is_empty() {
        Ok("No matches found.".to_string())
    } else {
        Ok(matches.join("\n"))
    }
}

pub fn edit_file_exact(
    workspace_root: &Path,
    path: &str,
    old_str: &str,
    new_str: &str,
) -> Result<(String, String), WorkspaceError> {
    if old_str.is_empty() {
        return Err(WorkspaceError::Patch("old_str cannot be empty".to_string()));
    }
    let full = resolve_workspace_path(workspace_root, path, true)?;
    let original = std::fs::read_to_string(&full)?;
    let count = original.matches(old_str).count();
    if count == 0 {
        return Err(WorkspaceError::Patch(format!(
            "old_str not found in {}. Read the file first to verify exact text.",
            relative_display(workspace_root, &full)
        )));
    }
    if count > 1 {
        return Err(WorkspaceError::Patch(format!(
            "old_str matched {count} times in {}; provide more surrounding lines to disambiguate.",
            relative_display(workspace_root, &full)
        )));
    }
    let updated = original.replacen(old_str, new_str, 1);
    std::fs::write(&full, &updated)?;
    let rel = relative_display(workspace_root, &full);
    let diff = unified_diff(&rel, &original, &updated);
    Ok((rel, diff))
}

pub fn unified_diff(rel_path: &str, old_text: &str, new_text: &str) -> String {
    TextDiff::from_lines(old_text, new_text)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{rel_path}"), &format!("b/{rel_path}"))
        .to_string()
}
