pub mod http;
pub mod store;
pub mod stdio;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use dashmap::DashMap;
use ea_llm::ToolDefinition;
use ea_protocol::{McpServerStatus, McpToolBrief, McpTransportSpec};
use serde_json::{Value, json};

use crate::http::HttpMcpClient;
use crate::stdio::StdioMcpClient;
use crate::store::McpStore;

enum TransportClient {
    Stdio(StdioMcpClient),
    Http(HttpMcpClient),
}

impl TransportClient {
    async fn request(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        match self {
            TransportClient::Stdio(c) => c.request(method, params).await,
            TransportClient::Http(c) => c.request(method, params).await,
        }
    }
}

struct ConnectedServer {
    client: Arc<TransportClient>,
    tools: Vec<(McpToolBrief, Value)>,
}

struct RegisteredToolRoute {
    server_id: String,
    raw_tool_name: String,
    brief: McpToolBrief,
    input_schema: Value,
}

/// Manages persistent MCP connectors (`stdio` & `http`), discovers tools, and routes calls.
pub struct McpHub {
    store: McpStore,
    connected: DashMap<String, ConnectedServer>,
    last_errors: DashMap<String, String>,
    tool_routes: DashMap<String, RegisteredToolRoute>,
}

impl McpHub {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            store: McpStore::open(db_path)?,
            connected: DashMap::new(),
            last_errors: DashMap::new(),
            tool_routes: DashMap::new(),
        })
    }

    pub fn list_statuses(&self) -> anyhow::Result<Vec<McpServerStatus>> {
        let records = self.store.list()?;
        let mut out = Vec::with_capacity(records.len());
        for server in records {
            if let Some(conn) = self.connected.get(&server.id) {
                out.push(McpServerStatus {
                    server,
                    connected: true,
                    tools: conn.tools.iter().map(|(b, _)| b.clone()).collect(),
                    error: None,
                });
            } else {
                out.push(McpServerStatus {
                    error: self.last_errors.get(&server.id).map(|e| e.clone()),
                    server,
                    connected: false,
                    tools: Vec::new(),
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
                server: rec,
                connected: false,
                tools: Vec::new(),
                error: None,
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
        let Ok(servers) = self.store.list() else {
            return;
        };
        for s in servers {
            if s.enabled {
                let _ = self.refresh_server(&s.id).await;
            }
        }
    }

    pub async fn refresh_server(&self, id: &str) -> anyhow::Result<McpServerStatus> {
        let server = self
            .store
            .get(id)?
            .ok_or_else(|| anyhow::anyhow!("MCP server not found: {id}"))?;
        self.disconnect_server(id);
        if !server.enabled {
            return Ok(McpServerStatus {
                server,
                connected: false,
                tools: Vec::new(),
                error: None,
            });
        }

        let client_res = match &server.spec {
            McpTransportSpec::Stdio { command, args, env } => {
                StdioMcpClient::connect(command, args, env)
                    .await
                    .map(|c| Arc::new(TransportClient::Stdio(c)))
            }
            McpTransportSpec::Http { url, headers } => HttpMcpClient::connect(url, headers)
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
                });
            }
        };

        let tools_val = match client.request("tools/list", json!({})).await {
            Ok(v) => v,
            Err(e) => {
                let msg = e.to_string();
                self.last_errors.insert(server.id.clone(), msg.clone());
                return Ok(McpServerStatus {
                    server,
                    connected: false,
                    tools: Vec::new(),
                    error: Some(msg),
                });
            }
        };

        let server_slug = sanitize_ident(&server.name);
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
                let qualified = format!("mcp__{}__{}", server_slug, sanitize_ident(raw_name));
                let brief = McpToolBrief {
                    name: raw_name.to_string(),
                    qualified_name: qualified.clone(),
                    description: desc,
                };
                self.tool_routes.insert(
                    qualified,
                    RegisteredToolRoute {
                        server_id: server.id.clone(),
                        raw_tool_name: raw_name.to_string(),
                        brief: brief.clone(),
                        input_schema: schema.clone(),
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
                client,
                tools: parsed_tools,
            },
        );

        Ok(McpServerStatus {
            server,
            connected: true,
            tools: briefs,
            error: None,
        })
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

    /// Returns deterministic alphabetically sorted tool definitions (preserves KV cache prefix).
    pub fn tool_definitions(&self) -> Vec<ToolDefinition> {
        self.tool_definitions_filtered(None)
    }

    /// Returns sorted tool definitions filtered by allowed MCP server IDs (or all when empty/`None`).
    pub fn tool_definitions_filtered(&self, allowed_server_ids: Option<&[String]>) -> Vec<ToolDefinition> {
        let mut ordered: BTreeMap<String, ToolDefinition> = BTreeMap::new();
        for entry in &self.tool_routes {
            let r = entry.value();
            if let Some(allowed) = allowed_server_ids
                && !allowed.is_empty()
                && !allowed.iter().any(|id| id == &r.server_id)
            {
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

    pub async fn call_tool(&self, qualified_name: &str, args: Value) -> Result<String, String> {
        let (server_id, raw_name) = {
            let route = self
                .tool_routes
                .get(qualified_name)
                .ok_or_else(|| format!("MCP tool not connected: {qualified_name}"))?;
            (route.server_id.clone(), route.raw_tool_name.clone())
        };

        let client = {
            let conn = self
                .connected
                .get(&server_id)
                .ok_or_else(|| format!("MCP server disconnected for `{qualified_name}`"))?;
            conn.client.clone()
        };

        let res = client
            .request(
                "tools/call",
                json!({
                    "name": raw_name,
                    "arguments": args
                }),
            )
            .await
            .map_err(|e| format!("MCP call failed: {e}"))?;

        let is_error = res
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let text = flatten_mcp_content(&res);
        if is_error {
            Err(text)
        } else {
            Ok(text)
        }
    }
}

fn sanitize_ident(raw: &str) -> String {
    let mut s: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if s.is_empty() {
        s.push_str("tool");
    }
    s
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
    async fn stdio_mcp_roundtrip() {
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
        assert_eq!(status.tools[0].qualified_name, "mcp__test__echo_tool");

        let defs = hub.tool_definitions();
        assert_eq!(defs.len(), 1);
        let out = hub
            .call_tool("mcp__test__echo_tool", json!({ "msg": "hello-mcp" }))
            .await
            .unwrap();
        assert_eq!(out, "ECHO:hello-mcp");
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
        let out = hub.call_tool("mcp__remote__ping", json!({})).await.unwrap();
        assert_eq!(out, "PONG_HTTP");
    }
}
