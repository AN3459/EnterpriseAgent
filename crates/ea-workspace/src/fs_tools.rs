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

/// Decodes arbitrary enterprise text bytes (UTF-8 fast path, UTF-16 BOM, or GB18030/GBK/Shift-JIS fallback)
/// via `encoding_rs` without producing mojibake on legacy CJK CSV/log/config files.
pub fn decode_text_bytes(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return std::borrow::Cow::Borrowed(s.strip_prefix('\u{feff}').unwrap_or(s));
    }
    if let Some((enc, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let (decoded, _, _) = enc.decode(&bytes[bom_len..]);
        return decoded;
    }
    // Try GB18030 (superset of GBK/GB2312, common in enterprise Chinese Windows CSV/reports)
    // and Shift_JIS before falling back to lossy UTF-8.
    let (gb_text, _, gb_had_errors) = encoding_rs::GB18030.decode(bytes);
    if !gb_had_errors {
        return gb_text;
    }
    let (sjis_text, _, sjis_had_errors) = encoding_rs::SHIFT_JIS.decode(bytes);
    if !sjis_had_errors {
        return sjis_text;
    }
    String::from_utf8_lossy(bytes)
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
    let content = decode_text_bytes(&bytes);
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

#[cfg(test)]
mod encoding_tests {
    use super::*;

    #[test]
    fn decode_text_bytes_handles_utf8_gbk_and_utf16_bom() {
        assert_eq!(decode_text_bytes("hello 世界".as_bytes()), "hello 世界");

        let (gbk_bytes, _, _) = encoding_rs::GBK.encode("部门,预算\n研发部,500万");
        assert_eq!(decode_text_bytes(&gbk_bytes), "部门,预算\n研发部,500万");

        let mut utf16le = vec![0xFF, 0xFE];
        for ch in "OK".encode_utf16() {
            utf16le.extend_from_slice(&ch.to_le_bytes());
        }
        assert_eq!(decode_text_bytes(&utf16le), "OK");
    }
}
