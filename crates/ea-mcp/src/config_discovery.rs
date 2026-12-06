//! Multi-source MCP configuration discovery & comment-preserving TOML writer.
//!
//! Discovery priority (lowest -> highest):
//! 1. `<data_dir>/config.toml` (`[mcp_servers.<name>]`)
//! 2. `$HOME/.claude.json` (`mcpServers`)
//! 3. `<workspace>/.cursor/mcp.json` (`mcpServers`)
//! 4. `<workspace>/.mcp.json` (`mcpServers`)
//! 5. `<workspace>/.grok/config.toml` (`[mcp_servers.<name>]`)
//! 6. `<workspace>/.ea/config.toml` (`[mcp_servers.<name>]`)

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use ea_protocol::McpTransportSpec;
use serde::Deserialize;
use toml_edit::{Array, DocumentMut, Item, Table, value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredMcpServer {
    pub name: String,
    pub enabled: bool,
    pub spec: McpTransportSpec,
    pub startup_timeout_sec: Option<u64>,
    pub tool_timeout_sec: Option<u64>,
    pub tool_timeouts: HashMap<String, u64>,
    pub oauth_enabled: bool,
    pub source: String,
}

#[derive(Debug, Deserialize)]
struct RawTomlRoot {
    #[serde(default)]
    mcp_servers: BTreeMap<String, RawServerEntry>,
}

#[derive(Debug, Deserialize)]
struct RawJsonRoot {
    #[serde(default, rename = "mcpServers")]
    mcp_servers: BTreeMap<String, RawServerEntry>,
}

#[derive(Debug, Deserialize)]
struct RawServerEntry {
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    startup_timeout_sec: Option<u64>,
    #[serde(default)]
    tool_timeout_sec: Option<u64>,
    #[serde(default)]
    tool_timeouts: HashMap<String, u64>,
    #[serde(default)]
    oauth_enabled: bool,
}

fn default_true() -> bool {
    true
}

/// Expands `${ENV}` and `${ENV:-fallback}` placeholders in config values.
pub fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find('}') {
            let expr = &after[..end];
            if let Some((var, default_val)) = expr.split_once(":-") {
                match std::env::var(var.trim()) {
                    Ok(v) if !v.is_empty() => out.push_str(&v),
                    _ => out.push_str(default_val),
                }
            } else if let Ok(v) = std::env::var(expr.trim()) {
                out.push_str(&v);
            }
            rest = &after[end + 1..];
        } else {
            out.push_str("${");
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn into_discovered(name: String, raw: RawServerEntry, source: &str) -> Option<DiscoveredMcpServer> {
    let enabled = raw.enabled && !raw.disabled;
    let spec = if let Some(cmd) = raw.command.filter(|s| !s.trim().is_empty()) {
        McpTransportSpec::Stdio {
            command: expand_env_vars(&cmd),
            args: raw.args.into_iter().map(|a| expand_env_vars(&a)).collect(),
            env: raw
                .env
                .into_iter()
                .map(|(k, v)| (k, expand_env_vars(&v)))
                .collect(),
        }
    } else if let Some(url) = raw.url.filter(|s| !s.trim().is_empty()) {
        McpTransportSpec::Http {
            url: expand_env_vars(&url),
            headers: raw
                .headers
                .into_iter()
                .map(|(k, v)| (k, expand_env_vars(&v)))
                .collect(),
        }
    } else {
        return None;
    };

    Some(DiscoveredMcpServer {
        name,
        enabled,
        spec,
        startup_timeout_sec: raw.startup_timeout_sec,
        tool_timeout_sec: raw.tool_timeout_sec,
        tool_timeouts: raw.tool_timeouts,
        oauth_enabled: raw.oauth_enabled,
        source: source.to_string(),
    })
}

fn load_toml_file(path: &Path, source: &str, out: &mut BTreeMap<String, DiscoveredMcpServer>) {
    if !path.is_file() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let Ok(parsed) = toml::from_str::<RawTomlRoot>(&text) else {
        return;
    };
    for (name, entry) in parsed.mcp_servers {
        if let Some(srv) = into_discovered(name.clone(), entry, source) {
            out.insert(name, srv);
        }
    }
}

fn load_json_file(path: &Path, source: &str, out: &mut BTreeMap<String, DiscoveredMcpServer>) {
    if !path.is_file() {
        return;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let Ok(parsed) = serde_json::from_str::<RawJsonRoot>(&text) else {
        return;
    };
    for (name, entry) in parsed.mcp_servers {
        if let Some(srv) = into_discovered(name.clone(), entry, source) {
            out.insert(name, srv);
        }
    }
}

/// Discovers and merges MCP servers across standard config locations.
pub fn discover_mcp_configs(
    data_dir: Option<&Path>,
    workspace_cwd: Option<&Path>,
) -> Vec<DiscoveredMcpServer> {
    let mut merged: BTreeMap<String, DiscoveredMcpServer> = BTreeMap::new();

    if let Some(dir) = data_dir {
        load_toml_file(&dir.join("config.toml"), "data_dir/config.toml", &mut merged);
    }
    if let Some(home) = std::env::var_os("HOME") {
        load_json_file(
            &Path::new(&home).join(".claude.json"),
            "~/.claude.json",
            &mut merged,
        );
    }
    if let Some(ws) = workspace_cwd {
        load_json_file(
            &ws.join(".cursor").join("mcp.json"),
            ".cursor/mcp.json",
            &mut merged,
        );
        load_json_file(&ws.join(".mcp.json"), ".mcp.json", &mut merged);
        load_toml_file(
            &ws.join(".grok").join("config.toml"),
            ".grok/config.toml",
            &mut merged,
        );
        load_toml_file(
            &ws.join(".ea").join("config.toml"),
            ".ea/config.toml",
            &mut merged,
        );
    }

    merged.into_values().collect()
}

/// Upserts an `[mcp_servers.<name>]` block into a TOML file using `toml_edit` while preserving
/// existing comments, whitespace, and unrelated sections.
pub fn upsert_toml_mcp_server(
    path: &Path,
    name: &str,
    enabled: bool,
    spec: &McpTransportSpec,
    startup_timeout_sec: Option<u64>,
    tool_timeout_sec: Option<u64>,
) -> anyhow::Result<()> {
    let existing = if path.is_file() {
        std::fs::read_to_string(path)?
    } else {
        String::new()
    };
    let mut doc = existing.parse::<DocumentMut>().unwrap_or_else(|_| DocumentMut::new());
    if !doc.as_table().contains_key("mcp_servers") {
        doc["mcp_servers"] = Item::Table(Table::new());
    }
    let mcp_table = doc["mcp_servers"]
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("mcp_servers is not a TOML table"))?;

    let mut srv = Table::new();
    srv["enabled"] = value(enabled);
    match spec {
        McpTransportSpec::Stdio { command, args, env } => {
            srv["command"] = value(command.as_str());
            if !args.is_empty() {
                let mut arr = Array::new();
                for a in args {
                    arr.push(a.as_str());
                }
                srv["args"] = value(arr);
            }
            if !env.is_empty() {
                let mut env_tbl = toml_edit::InlineTable::new();
                for (k, v) in env {
                    env_tbl.insert(k.as_str(), v.as_str().into());
                }
                srv["env"] = value(env_tbl);
            }
        }
        McpTransportSpec::Http { url, headers } => {
            srv["url"] = value(url.as_str());
            if !headers.is_empty() {
                let mut hdr_tbl = toml_edit::InlineTable::new();
                for (k, v) in headers {
                    hdr_tbl.insert(k.as_str(), v.as_str().into());
                }
                srv["headers"] = value(hdr_tbl);
            }
        }
        _ => anyhow::bail!("Built-in connectors are stored in the MCP database"),
    }
    if let Some(s) = startup_timeout_sec {
        srv["startup_timeout_sec"] = value(s as i64);
    }
    if let Some(t) = tool_timeout_sec {
        srv["tool_timeout_sec"] = value(t as i64);
    }
    mcp_table.insert(name, Item::Table(srv));

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, doc.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_env_and_defaults() {
        unsafe {
            std::env::set_var("EA_MCP_TEST_TOKEN", "secret-xyz");
        }
        assert_eq!(expand_env_vars("Bearer ${EA_MCP_TEST_TOKEN}"), "Bearer secret-xyz");
        assert_eq!(expand_env_vars("${EA_MCP_MISSING:-fallback-1}"), "fallback-1");
    }

    #[test]
    fn discovery_priority_merges_and_toml_edit_preserves_comments() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(ws.join(".ea")).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        std::fs::write(
            data_dir.join("config.toml"),
            "# keep header comment\n[mcp_servers.docs]\ncommand = \"npx\"\nargs = [\"old-docs\"]\n",
        )
        .unwrap();
        std::fs::write(
            ws.join(".mcp.json"),
            r#"{"mcpServers":{"docs":{"command":"npx","args":["new-docs"]},"sentry":{"url":"https://mcp.sentry.io/mcp"}}}"#,
        )
        .unwrap();
        std::fs::write(
            ws.join(".ea").join("config.toml"),
            "# workspace override\n[mcp_servers.docs]\ncommand = \"node\"\nargs = [\"ea-docs.js\"]\nstartup_timeout_sec = 45\n",
        )
        .unwrap();

        let list = discover_mcp_configs(Some(&data_dir), Some(&ws));
        let docs = list.iter().find(|s| s.name == "docs").unwrap();
        assert_eq!(docs.source, ".ea/config.toml");
        assert_eq!(docs.startup_timeout_sec, Some(45));

        let sentry = list.iter().find(|s| s.name == "sentry").unwrap();
        assert_eq!(sentry.source, ".mcp.json");

        upsert_toml_mcp_server(
            &data_dir.join("config.toml"),
            "custom",
            true,
            &McpTransportSpec::Http {
                url: "http://127.0.0.1:9000/mcp".into(),
                headers: BTreeMap::new(),
            },
            Some(15),
            Some(60),
        )
        .unwrap();
        let updated = std::fs::read_to_string(data_dir.join("config.toml")).unwrap();
        assert!(updated.contains("# keep header comment"));
        assert!(updated.contains("[mcp_servers.custom]"));
    }
}
