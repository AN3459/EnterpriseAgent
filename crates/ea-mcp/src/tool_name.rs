//! Strict MCP `<server>__<tool>` naming normalization & validation.
//! Adapted from `grok-build`'s `xai-grok-mcp/src/tool_name.rs`.

/// Canonical delimiter separating server slug and raw tool identifier.
pub const MCP_TOOL_NAME_DELIMITER: &str = "__";

/// Safety cap on qualified MCP catalog keys (`<server>__<tool>`).
pub const MCP_QUALIFIED_NAME_MAX_CHARS: usize = 256;

/// Sanitize an arbitrary segment to `[A-Za-z0-9_-]+` (collapsing consecutive invalid chars).
pub fn sanitize_segment(raw: &str, ensure_alpha_start: bool, fallback: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '-' {
            out.push(c);
        } else if c == '_' {
            // Avoid introducing accidental `__` inside a segment so `<server>__<tool>` stays unambiguous.
            if !out.ends_with('_') {
                out.push('_');
            }
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    let mut base = if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed
    };
    if ensure_alpha_start
        && let Some(first) = base.chars().next()
        && !(first.is_ascii_alphabetic() || first == '_')
    {
        base.insert(0, '_');
    }
    base
}

/// Qualify `<server>__<tool>` deterministically, truncating if needed to stay within `256` chars.
pub fn format_mcp_tool_name(server_name: &str, raw_tool_name: &str) -> String {
    let server_seg = sanitize_segment(server_name, true, "server");
    let tool_seg = sanitize_segment(raw_tool_name, false, "tool");
    let mut qualified = format!("{server_seg}{MCP_TOOL_NAME_DELIMITER}{tool_seg}");
    if qualified.len() > MCP_QUALIFIED_NAME_MAX_CHARS {
        qualified.truncate(MCP_QUALIFIED_NAME_MAX_CHARS);
    }
    qualified
}

/// Parse `<server>__<tool>` (also accepting legacy `mcp__<server>__<tool>`) into `(server, tool)`.
pub fn parse_mcp_tool_name(name: &str) -> Option<(&str, &str)> {
    let trimmed = name.strip_prefix("mcp__").unwrap_or(name);
    let idx = trimmed.find(MCP_TOOL_NAME_DELIMITER)?;
    let server = &trimmed[..idx];
    let tool = &trimmed[idx + MCP_TOOL_NAME_DELIMITER.len()..];
    if server.is_empty() || tool.is_empty() {
        return None;
    }
    Some((server, tool))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_strict_server_double_underscore_tool() {
        assert_eq!(format_mcp_tool_name("github", "search_issues"), "github__search_issues");
        assert_eq!(format_mcp_tool_name("My Server!", "echo.tool"), "My_Server__echo_tool");
        assert_eq!(format_mcp_tool_name("123svc", "2fa-enable"), "_123svc__2fa-enable");
    }

    #[test]
    fn parses_strict_and_legacy_names() {
        assert_eq!(parse_mcp_tool_name("github__list_prs"), Some(("github", "list_prs")));
        assert_eq!(parse_mcp_tool_name("mcp__github__list_prs"), Some(("github", "list_prs")));
        assert_eq!(parse_mcp_tool_name("invalid_name"), None);
    }
}
