pub mod config_discovery;
pub mod credentials;
pub mod http;
pub mod mcp_http_client;
pub mod stdio;
pub mod store;
pub mod tool_name;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dashmap::DashMap;
use ea_llm::ToolDefinition;
use ea_protocol::{
    McpDoctorReport, McpInheritance, McpServerRecord, McpServerStatus, McpToolBrief,
    McpTransportSpec, now_ms,
};
use serde_json::{Value, json};
use xai_circuit_breaker::{BreakerConfig, CircuitBreakerRegistry};

use crate::config_discovery::{DiscoveredMcpServer, discover_mcp_configs};
use crate::credentials::{McpCredentialRecord, McpCredentialStore};
use crate::http::HttpMcpClient;
use crate::stdio::StdioMcpClient;
use crate::store::McpStore;
use crate::tool_name::{format_mcp_tool_name, parse_mcp_tool_name};

const DEFAULT_STARTUP_TIMEOUT_SEC: u64 = 15;
const DEFAULT_TOOL_TIMEOUT_SEC: u64 = 60;

enum TransportClient {
    Stdio(StdioMcpClient),
    Http(HttpMcpClient),
}

impl TransportClient {
    async fn list_tools(&self) -> anyhow::Result<Value> {
        match self {
            TransportClient::Stdio(c) => c.request("tools/list", json!({})).await,
            TransportClient::Http(c) => c.list_tools().await,
        }
    }

    async fn call_tool(
        &self,
        raw_name: &str,
        args: Value,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        match self {
            TransportClient::Stdio(c) => {
                c.request_with_timeout(
                    "tools/call",
                    json!({ "name": raw_name, "arguments": args }),
                    timeout,
                )
                .await
            }
            TransportClient::Http(c) => c.call_tool(raw_name, args, Some(timeout)).await,
        }
    }
}

#[derive(Clone)]
struct ServerRuntimeMeta {
    record: McpServerRecord,
    source: String,
    startup_timeout_sec: Option<u64>,
    tool_timeout_sec: Option<u64>,
    tool_timeouts: HashMap<String, u64>,
    oauth_enabled: bool,
}

struct ConnectedServer {
    _meta: ServerRuntimeMeta,
    client: Arc<TransportClient>,
    tools: Vec<(McpToolBrief, Value)>,
}

#[derive(Clone)]
struct RegisteredToolRoute {
    server_id: String,
    server_name: String,
    raw_tool_name: String,
    brief: McpToolBrief,
    input_schema: Value,
    tool_timeout_sec: u64,
}

/// Match returned by `McpHub::search_tools` for Block 0 `search_tool`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct McpToolMatch {
    pub tool_name: String,
    pub server_id: String,
    pub server_name: String,
    pub raw_name: String,
    pub description: String,
    pub input_schema: Value,
    pub score: u32,
}

/// Manages persistent MCP connectors (`stdio` & `http`), multi-source discovery, OAuth credentials,
/// `<server>__<tool>` catalog routing, `McpInheritance` filtering, and per-server circuit breaking.
pub struct McpHub {
    store: McpStore,
    data_dir: PathBuf,
    credentials: McpCredentialStore,
    discovered: DashMap<String, DiscoveredMcpServer>,
    connected: DashMap<String, ConnectedServer>,
    last_errors: DashMap<String, String>,
    tool_routes: DashMap<String, RegisteredToolRoute>,
    breakers: CircuitBreakerRegistry,
}

impl McpHub {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        let data_dir = db_path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        let cred_path = data_dir.join("mcp_credentials.json");
        Ok(Self {
            store: McpStore::open(db_path)?,
            data_dir,
            credentials: McpCredentialStore::load(cred_path),
            discovered: DashMap::new(),
            connected: DashMap::new(),
            last_errors: DashMap::new(),
            tool_routes: DashMap::new(),
            breakers: CircuitBreakerRegistry::new(BreakerConfig::client()),
        })
    }

    pub fn credentials(&self) -> &McpCredentialStore {
        &self.credentials
    }

    pub fn set_credential(&self, server_name: &str, record: McpCredentialRecord) -> anyhow::Result<()> {
        self.credentials.set(server_name, record)
    }

    /// Discovers MCP servers from `.ea/config.toml`, `.grok/config.toml`, `.mcp.json`, `.cursor/mcp.json`,
    /// `~/.claude.json`, and `<data_dir>/config.toml`, syncing them without overwriting SQLite overrides.
    pub fn load_discovered_configs(&self, workspace_cwd: Option<&Path>) -> Vec<DiscoveredMcpServer> {
        let list = discover_mcp_configs(Some(&self.data_dir), workspace_cwd);
        self.discovered.clear();
        for item in &list {
            self.discovered.insert(item.name.clone(), item.clone());
        }
        list
    }

    fn effective_servers(&self) -> anyhow::Result<Vec<ServerRuntimeMeta>> {
        let mut by_name: BTreeMap<String, ServerRuntimeMeta> = BTreeMap::new();
        for entry in &self.discovered {
            let d = entry.value();
            by_name.insert(
                d.name.clone(),
                ServerRuntimeMeta {
                    record: McpServerRecord {
                        id: format!("disc_{}", tool_name::sanitize_segment(&d.name, true, "mcp")),
                        name: d.name.clone(),
                        enabled: d.enabled,
                        spec: d.spec.clone(),
                        created_at_ms: 0,
                    },
                    source: d.source.clone(),
                    startup_timeout_sec: d.startup_timeout_sec,
                    tool_timeout_sec: d.tool_timeout_sec,
                    tool_timeouts: d.tool_timeouts.clone(),
                    oauth_enabled: d.oauth_enabled,
                },
            );
        }
        for s in self.store.list()? {
            let disc = self.discovered.get(&s.name).map(|e| e.value().clone());
            by_name.insert(
                s.name.clone(),
                ServerRuntimeMeta {
                    record: s,
                    source: "sqlite".to_string(),
                    startup_timeout_sec: disc.as_ref().and_then(|d| d.startup_timeout_sec),
                    tool_timeout_sec: disc.as_ref().and_then(|d| d.tool_timeout_sec),
                    tool_timeouts: disc.as_ref().map(|d| d.tool_timeouts.clone()).unwrap_or_default(),
                    oauth_enabled: disc.as_ref().is_some_and(|d| d.oauth_enabled),
                },
            );
        }
        Ok(by_name.into_values().collect())
    }

    pub fn list_statuses(&self) -> anyhow::Result<Vec<McpServerStatus>> {
        let servers = self.effective_servers()?;
        let mut out = Vec::with_capacity(servers.len());
        for meta in servers {
            let oauth = self
                .credentials
                .oauth_status(&meta.record.name, meta.oauth_enabled);
            if let Some(conn) = self.connected.get(&meta.record.id) {
                out.push(McpServerStatus {
                    server: meta.record,
                    connected: true,
                    tools: conn.tools.iter().map(|(b, _)| b.clone()).collect(),
                    error: None,
                    source: Some(meta.source),
                    startup_timeout_sec: meta.startup_timeout_sec,
                    tool_timeout_sec: meta.tool_timeout_sec,
                    oauth_status: Some(oauth),
                });
            } else {
                out.push(McpServerStatus {
                    error: self.last_errors.get(&meta.record.id).map(|e| e.clone()),
                    server: meta.record,
                    connected: false,
                    tools: Vec::new(),
                    source: Some(meta.source),
                    startup_timeout_sec: meta.startup_timeout_sec,
                    tool_timeout_sec: meta.tool_timeout_sec,
                    oauth_status: Some(oauth),
                });
            }
        }
        Ok(out)
    }

    pub async fn upsert_and_connect(
        &self,
        id: Option<String>,
        name: String,
        enabled: bool,
        spec: McpTransportSpec,
    ) -> anyhow::Result<McpServerStatus> {
        let rec = self.store.upsert(id, name, enabled, spec)?;
        if !rec.enabled {
            self.disconnect_server(&rec.id);
            return Ok(McpServerStatus {
                oauth_status: Some(self.credentials.oauth_status(&rec.name, false)),
                server: rec,
                connected: false,
                tools: Vec::new(),
                error: None,
                source: Some("sqlite".to_string()),
                startup_timeout_sec: None,
                tool_timeout_sec: None,
            });
        }
        self.refresh_server(&rec.id).await
    }

    pub fn remove_server(&self, id: &str) -> anyhow::Result<bool> {
        self.disconnect_server(id);
        self.last_errors.remove(id);
        self.store.delete(id)
    }

    pub async fn refresh_all_enabled(&self) {
        let Ok(servers) = self.effective_servers() else {
            return;
        };
        for s in servers {
            if s.record.enabled {
                let _ = self.refresh_server(&s.record.id).await;
            }
        }
    }

    pub async fn refresh_server(&self, id_or_name: &str) -> anyhow::Result<McpServerStatus> {
        let meta = self
            .effective_servers()?
            .into_iter()
            .find(|m| m.record.id == id_or_name || m.record.name == id_or_name)
            .ok_or_else(|| anyhow::anyhow!("MCP server not found: {id_or_name}"))?;
        let server = meta.record.clone();
        self.disconnect_server(&server.id);
        let oauth = self.credentials.oauth_status(&server.name, meta.oauth_enabled);
        if !server.enabled {
            return Ok(McpServerStatus {
                server,
                connected: false,
                tools: Vec::new(),
                error: None,
                source: Some(meta.source),
                startup_timeout_sec: meta.startup_timeout_sec,
                tool_timeout_sec: meta.tool_timeout_sec,
                oauth_status: Some(oauth),
            });
        }

        let startup_timeout = Duration::from_secs(
            meta.startup_timeout_sec.unwrap_or(DEFAULT_STARTUP_TIMEOUT_SEC),
        );
        let default_tool_timeout = Duration::from_secs(
            meta.tool_timeout_sec.unwrap_or(DEFAULT_TOOL_TIMEOUT_SEC),
        );
        let bearer_token = self
            .credentials
            .get(&server.name)
            .and_then(|c| c.active_token().map(ToString::to_string));

        let client_res = match &server.spec {
            McpTransportSpec::Stdio { command, args, env } => StdioMcpClient::connect(
                command,
                args,
                env,
                startup_timeout,
                default_tool_timeout,
            )
            .await
            .map(|c| Arc::new(TransportClient::Stdio(c))),
            McpTransportSpec::Http { url, headers } => HttpMcpClient::connect(
                &server.name,
                url,
                headers,
                bearer_token,
                startup_timeout,
                default_tool_timeout,
            )
            .await
            .map(|c| Arc::new(TransportClient::Http(c))),
        };

        let client = match client_res {
            Ok(c) => c,
            Err(e) => {
                let msg = e.to_string();
                self.last_errors.insert(server.id.clone(), msg.clone());
                return Ok(McpServerStatus {
                    server,
                    connected: false,
                    tools: Vec::new(),
                    error: Some(msg),
                    source: Some(meta.source),
                    startup_timeout_sec: meta.startup_timeout_sec,
                    tool_timeout_sec: meta.tool_timeout_sec,
                    oauth_status: Some(oauth),
                });
            }
        };

        let tools_val = match client.list_tools().await {
            Ok(v) => v,
            Err(e) => {
                let msg = e.to_string();
                self.last_errors.insert(server.id.clone(), msg.clone());
                return Ok(McpServerStatus {
                    server,
                    connected: false,
                    tools: Vec::new(),
                    error: Some(msg),
                    source: Some(meta.source),
                    startup_timeout_sec: meta.startup_timeout_sec,
                    tool_timeout_sec: meta.tool_timeout_sec,
                    oauth_status: Some(oauth),
                });
            }
        };

        let mut parsed_tools = Vec::new();
        if let Some(arr) = tools_val.get("tools").and_then(|t| t.as_array()) {
            for t in arr {
                let Some(raw_name) = t.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let desc = t
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let schema = t
                    .get("inputSchema")
                    .cloned()
                    .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
                // Strict `<server>__<tool>` naming per GROK_BOT_DEV_GUIDE §3.1.3
                let qualified = format_mcp_tool_name(&server.name, raw_name);
                let brief = McpToolBrief {
                    name: raw_name.to_string(),
                    qualified_name: qualified.clone(),
                    description: desc,
                };
                let timeout_sec = meta
                    .tool_timeouts
                    .get(raw_name)
                    .copied()
                    .or(meta.tool_timeout_sec)
                    .unwrap_or(DEFAULT_TOOL_TIMEOUT_SEC);
                self.tool_routes.insert(
                    qualified,
                    RegisteredToolRoute {
                        server_id: server.id.clone(),
                        server_name: server.name.clone(),
                        raw_tool_name: raw_name.to_string(),
                        brief: brief.clone(),
                        input_schema: schema.clone(),
                        tool_timeout_sec: timeout_sec,
                    },
                );
                parsed_tools.push((brief, schema));
            }
        }

        self.last_errors.remove(&server.id);
        let briefs: Vec<McpToolBrief> = parsed_tools.iter().map(|(b, _)| b.clone()).collect();
        self.connected.insert(
            server.id.clone(),
            ConnectedServer {
                _meta: meta.clone(),
                client,
                tools: parsed_tools,
            },
        );

        Ok(McpServerStatus {
            server,
            connected: true,
            tools: briefs,
            error: None,
            source: Some(meta.source),
            startup_timeout_sec: meta.startup_timeout_sec,
            tool_timeout_sec: meta.tool_timeout_sec,
            oauth_status: Some(oauth),
        })
    }

    /// Runs a live connectivity probe + `tools/list` diagnostic for an MCP server.
    pub async fn doctor(&self, server_id_or_name: &str) -> anyhow::Result<McpDoctorReport> {
        let start = Instant::now();
        let status = self.refresh_server(server_id_or_name).await?;
        let latency_ms = start.elapsed().as_millis() as u64;
        let transport = match &status.server.spec {
            McpTransportSpec::Stdio { .. } => "stdio".to_string(),
            McpTransportSpec::Http { .. } => "http".to_string(),
        };
        let detail = if status.connected {
            format!(
                "Connected ({}) via {} in {}ms; {} tool(s) discovered",
                status.source.as_deref().unwrap_or("sqlite"),
                transport,
                latency_ms,
                status.tools.len()
            )
        } else {
            status
                .error
                .clone()
                .unwrap_or_else(|| "Server is disabled or offline".to_string())
        };
        Ok(McpDoctorReport {
            server_id: status.server.id,
            server_name: status.server.name,
            ok: status.connected,
            latency_ms,
            transport,
            tool_count: status.tools.len(),
            oauth_status: status.oauth_status.unwrap_or_else(|| "none".to_string()),
            detail,
            checked_at_ms: now_ms(),
        })
    }

    pub fn oauth_status(&self, server_id_or_name: &str) -> anyhow::Result<Value> {
        let meta = self
            .effective_servers()?
            .into_iter()
            .find(|m| m.record.id == server_id_or_name || m.record.name == server_id_or_name)
            .ok_or_else(|| anyhow::anyhow!("MCP server not found: {server_id_or_name}"))?;
        let status = self
            .credentials
            .oauth_status(&meta.record.name, meta.oauth_enabled);
        Ok(json!({
            "server_id": meta.record.id,
            "server_name": meta.record.name,
            "oauth_enabled": meta.oauth_enabled,
            "oauth_status": status,
        }))
    }

    fn disconnect_server(&self, id: &str) {
        self.connected.remove(id);
        let keys: Vec<String> = self
            .tool_routes
            .iter()
            .filter(|e| e.value().server_id == id)
            .map(|e| e.key().clone())
            .collect();
        for k in keys {
            self.tool_routes.remove(&k);
        }
    }

    /// Returns deterministic alphabetically sorted tool definitions (legacy inspection helper).
    pub fn tool_definitions(&self) -> Vec<ToolDefinition> {
        self.tool_definitions_for_inheritance(&McpInheritance::All)
    }

    /// Returns sorted tool definitions filtered by `allowed_server_ids` (legacy compatibility).
    pub fn tool_definitions_filtered(&self, allowed_server_ids: Option<&[String]>) -> Vec<ToolDefinition> {
        match allowed_server_ids {
            Some(ids) if !ids.is_empty() => {
                self.tool_definitions_for_inheritance(&McpInheritance::Named {
                    servers: ids.to_vec(),
                })
            }
            _ => self.tool_definitions_for_inheritance(&McpInheritance::All),
        }
    }

    /// Returns sorted tool definitions permitted by `McpInheritance`.
    pub fn tool_definitions_for_inheritance(&self, inheritance: &McpInheritance) -> Vec<ToolDefinition> {
        let mut ordered: BTreeMap<String, ToolDefinition> = BTreeMap::new();
        for entry in &self.tool_routes {
            let r = entry.value();
            if !inheritance.allows(&r.server_id, &r.server_name) {
                continue;
            }
            ordered.insert(
                entry.key().clone(),
                ToolDefinition {
                    name: entry.key().clone(),
                    description: format!("[MCP] {}", r.brief.description),
                    parameters: r.input_schema.clone(),
                },
            );
        }
        ordered.into_values().collect()
    }

    /// Keyword/BM25-style weighted search across connected MCP tools permitted by `inheritance`.
    pub fn search_tools(
        &self,
        query: &str,
        inheritance: &McpInheritance,
        limit: usize,
    ) -> Vec<McpToolMatch> {
        let terms: Vec<String> = query
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();

        let mut matches = Vec::new();
        for entry in &self.tool_routes {
            let r = entry.value();
            if !inheritance.allows(&r.server_id, &r.server_name) {
                continue;
            }
            let qual_lower = entry.key().to_ascii_lowercase();
            let raw_lower = r.raw_tool_name.to_ascii_lowercase();
            let srv_lower = r.server_name.to_ascii_lowercase();
            let desc_lower = r.brief.description.to_ascii_lowercase();
            let schema_lower = r.input_schema.to_string().to_ascii_lowercase();

            let mut score: u32 = if terms.is_empty() { 1 } else { 0 };
            for t in &terms {
                if qual_lower == *t || raw_lower == *t {
                    score += 20;
                } else {
                    if qual_lower.contains(t) {
                        score += 10;
                    }
                    if srv_lower.contains(t) {
                        score += 6;
                    }
                    if desc_lower.contains(t) {
                        score += 4;
                    }
                    if schema_lower.contains(t) {
                        score += 2;
                    }
                }
            }
            if score > 0 {
                matches.push(McpToolMatch {
                    tool_name: entry.key().clone(),
                    server_id: r.server_id.clone(),
                    server_name: r.server_name.clone(),
                    raw_name: r.raw_tool_name.clone(),
                    description: r.brief.description.clone(),
                    input_schema: r.input_schema.clone(),
                    score,
                });
            }
        }
        matches.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.tool_name.cmp(&b.tool_name))
        });
        matches.truncate(limit.clamp(1, 50));
        matches
    }

    pub async fn call_tool(&self, qualified_name: &str, args: Value) -> Result<String, String> {
        self.call_tool_with_inheritance(qualified_name, args, &McpInheritance::All)
            .await
    }

    /// Invokes a qualified `<server>__<tool>` (or legacy `mcp__<server>__<tool>`) MCP tool,
    /// enforcing `inheritance`, per-server circuit breaker, and per-tool timeouts.
    pub async fn call_tool_with_inheritance(
        &self,
        qualified_name: &str,
        args: Value,
        inheritance: &McpInheritance,
    ) -> Result<String, String> {
        let route = self
            .resolve_route(qualified_name)
            .ok_or_else(|| format!("MCP tool not connected: {qualified_name}"))?;

        if !inheritance.allows(&route.server_id, &route.server_name) {
            return Err(format!(
                "MCP tool `{}` on server `{}` is denied by this agent's McpInheritance policy",
                qualified_name, route.server_name
            ));
        }

        let breaker = self.breakers.get(&route.server_id);
        if let Some(cb) = &breaker
            && let Err(open) = cb.check()
        {
            return Err(format!(
                "MCP circuit breaker open for `{}` (retry after {}ms)",
                route.server_name,
                open.retry_after.as_millis()
            ));
        }

        let client = {
            let conn = self
                .connected
                .get(&route.server_id)
                .ok_or_else(|| format!("MCP server disconnected for `{qualified_name}`"))?;
            conn.client.clone()
        };

        let timeout = Duration::from_secs(route.tool_timeout_sec);
        let res = match client.call_tool(&route.raw_tool_name, args, timeout).await {
            Ok(v) => {
                if let Some(cb) = &breaker {
                    cb.record(xai_circuit_breaker::Outcome::Success);
                }
                v
            }
            Err(e) => {
                if let Some(cb) = &breaker {
                    cb.record(xai_circuit_breaker::Outcome::Failure);
                }
                return Err(format!("MCP call failed: {e}"));
            }
        };

        let is_error = res
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let text = flatten_mcp_content(&res);
        if is_error { Err(text) } else { Ok(text) }
    }

    fn resolve_route(&self, qualified_name: &str) -> Option<RegisteredToolRoute> {
        if let Some(r) = self.tool_routes.get(qualified_name) {
            return Some(r.value().clone());
        }
        // Fallback for legacy `mcp__<server>__<tool>` identifiers
        if let Some((srv, tool)) = parse_mcp_tool_name(qualified_name) {
            let canonical = format_mcp_tool_name(srv, tool);
            if let Some(r) = self.tool_routes.get(&canonical) {
                return Some(r.value().clone());
            }
        }
        None
    }
}

fn flatten_mcp_content(res: &Value) -> String {
    if let Some(items) = res.get("content").and_then(|c| c.as_array()) {
        let mut parts = Vec::new();
        for item in items {
            if let Some(txt) = item.get("text").and_then(|v| v.as_str()) {
                parts.push(txt.to_string());
            } else {
                parts.push(item.to_string());
            }
        }
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    serde_json::to_string_pretty(res).unwrap_or_else(|_| res.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, routing::post};

    #[tokio::test]
    async fn stdio_mcp_roundtrip_and_inheritance_filtering() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("mcp.db");
        let script_path = dir.path().join("mock_mcp.mjs");
        std::fs::write(
            &script_path,
            r#"
import readline from 'node:readline';
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2024-11-05', capabilities: {} } }) + '\n');
  } else if (msg.method === 'tools/list') {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0',
      id: msg.id,
      result: {
        tools: [{ name: 'echo_tool', description: 'Echoes input', inputSchema: { type: 'object', properties: { msg: { type: 'string' } } } }]
      }
    }) + '\n');
  } else if (msg.method === 'tools/call') {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0',
      id: msg.id,
      result: { content: [{ type: 'text', text: 'ECHO:' + (msg.params?.arguments?.msg || '') }] }
    }) + '\n');
  }
});
"#,
        )
        .unwrap();

        let hub = McpHub::open(&db).unwrap();
        let status = hub
            .upsert_and_connect(
                None,
                "test".into(),
                true,
                McpTransportSpec::Stdio {
                    command: "node".into(),
                    args: vec![script_path.to_string_lossy().to_string()],
                    env: BTreeMap::new(),
                },
            )
            .await
            .unwrap();

        assert!(status.connected, "error: {:?}", status.error);
        assert_eq!(status.tools.len(), 1);
        assert_eq!(status.tools[0].qualified_name, "test__echo_tool");

        let hits = hub.search_tools("echo", &McpInheritance::All, 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].tool_name, "test__echo_tool");

        // Inheritance::None & Inheritance::Except(["test"]) hide and deny tool access.
        assert!(hub.search_tools("echo", &McpInheritance::None, 10).is_empty());
        assert!(
            hub.search_tools("echo", &McpInheritance::Except { servers: vec!["test".into()] }, 10)
                .is_empty()
        );
        let denied = hub
            .call_tool_with_inheritance(
                "test__echo_tool",
                json!({ "msg": "blocked" }),
                &McpInheritance::None,
            )
            .await
            .unwrap_err();
        assert!(denied.contains("denied by this agent's McpInheritance"));

        let out = hub
            .call_tool_with_inheritance(
                "test__echo_tool",
                json!({ "msg": "hello-mcp" }),
                &McpInheritance::Named {
                    servers: vec!["test".into()],
                },
            )
            .await
            .unwrap();
        assert_eq!(out, "ECHO:hello-mcp");

        let report = hub.doctor("test").await.unwrap();
        assert!(report.ok);
        assert_eq!(report.tool_count, 1);
        assert_eq!(report.transport, "stdio");
    }

    #[tokio::test]
    async fn http_mcp_roundtrip() {
        async fn rpc_handler(Json(req): Json<Value>) -> Json<Value> {
            let id = req.get("id").cloned().unwrap_or(Value::Null);
            let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
            match method {
                "initialize" => Json(json!({ "jsonrpc": "2.0", "id": id, "result": { "capabilities": {} } })),
                "tools/list" => Json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "tools": [{ "name": "ping", "description": "Ping remote", "inputSchema": { "type": "object" } }] }
                })),
                "tools/call" => Json(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "content": [{ "type": "text", "text": "PONG_HTTP" }] }
                })),
                _ => Json(json!({ "jsonrpc": "2.0", "id": id, "result": {} })),
            }
        }

        let app = Router::new().route("/mcp", post(rpc_handler));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let hub = McpHub::open(&dir.path().join("mcp.db")).unwrap();
        let status = hub
            .upsert_and_connect(
                None,
                "remote".into(),
                true,
                McpTransportSpec::Http {
                    url: format!("http://{addr}/mcp"),
                    headers: BTreeMap::new(),
                },
            )
            .await
            .unwrap();

        assert!(status.connected, "error: {:?}", status.error);
        let out = hub.call_tool("remote__ping", json!({})).await.unwrap();
        assert_eq!(out, "PONG_HTTP");
    }
}
