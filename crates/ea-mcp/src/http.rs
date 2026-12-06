//! Streamable HTTP MCP transport built on quarantined `rmcp 3.4` (`StreamableHttpClientTransport`)
//! with fallback to stateless direct JSON-RPC HTTP POST for legacy/mock HTTP MCP servers.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use http::{HeaderName, HeaderValue};
use parking_lot::Mutex;
use rmcp::model::{CallToolRequestParams, ClientConfig, PaginatedRequestParams};
use rmcp::service::{RoleClient, RunningService, ServiceExt};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Value, json};

use crate::mcp_http_client::McpHttpClient;

enum HttpInner {
    Rmcp(RunningService<RoleClient, ClientConfig>),
    Legacy {
        client: reqwest::Client,
        url: String,
        headers: BTreeMap<String, String>,
        bearer_token: Option<String>,
        session_id: Mutex<Option<String>>,
        next_id: AtomicU64,
    },
}

pub struct HttpMcpClient {
    inner: HttpInner,
    default_tool_timeout: Duration,
}

impl HttpMcpClient {
    pub async fn connect(
        server_name: &str,
        url: &str,
        headers: &BTreeMap<String, String>,
        bearer_token: Option<String>,
        startup_timeout: Duration,
        default_tool_timeout: Duration,
    ) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(startup_timeout.min(Duration::from_secs(15)))
            .timeout(default_tool_timeout.max(Duration::from_secs(30)))
            .build()?;

        let mut hdr_map = HashMap::new();
        for (k, v) in headers {
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                hdr_map.insert(name, val);
            }
        }

        let wrapped = McpHttpClient::new(
            client.clone(),
            server_name,
            hdr_map,
            bearer_token.clone(),
        );
        let transport = StreamableHttpClientTransport::with_client(
            wrapped,
            StreamableHttpClientTransportConfig::with_uri(url),
        );
        let client_info = ClientConfig::default();
        if let Ok(Ok(running)) = tokio::time::timeout(startup_timeout, client_info.serve(transport)).await {
            return Ok(Self {
                inner: HttpInner::Rmcp(running),
                default_tool_timeout,
            });
        }

        // Graceful fallback for stateless JSON-RPC HTTP servers that omit MCP `serverInfo` or SSE handshake headers.
        let inst = Self {
            inner: HttpInner::Legacy {
                client,
                url: url.to_string(),
                headers: headers.clone(),
                bearer_token,
                session_id: Mutex::new(None),
                next_id: AtomicU64::new(1),
            },
            default_tool_timeout,
        };
        tokio::time::timeout(startup_timeout, inst.legacy_initialize())
            .await
            .map_err(|_| anyhow::anyhow!("MCP HTTP initialize timed out after {}s", startup_timeout.as_secs()))??;
        Ok(inst)
    }

    pub async fn list_tools(&self) -> anyhow::Result<Value> {
        match &self.inner {
            HttpInner::Rmcp(running) => {
                let res = tokio::time::timeout(
                    self.default_tool_timeout,
                    running.list_tools(Some(PaginatedRequestParams::default())),
                )
                .await
                .map_err(|_| anyhow::anyhow!("MCP tools/list timed out"))??;
                Ok(serde_json::to_value(res)?)
            }
            HttpInner::Legacy { .. } => {
                self.legacy_request("tools/list", json!({}), self.default_tool_timeout)
                    .await
            }
        }
    }

    pub async fn call_tool(
        &self,
        raw_name: &str,
        args: Value,
        timeout: Option<Duration>,
    ) -> anyhow::Result<Value> {
        let effective_timeout = timeout.unwrap_or(self.default_tool_timeout);
        match &self.inner {
            HttpInner::Rmcp(running) => {
                let arguments = args.as_object().cloned();
                let mut params = CallToolRequestParams::new(raw_name.to_string());
                if let Some(map) = arguments {
                    params = params.with_arguments(map);
                }
                let res = tokio::time::timeout(effective_timeout, running.call_tool(params))
                    .await
                    .map_err(|_| anyhow::anyhow!("MCP tool `{raw_name}` timed out"))??;
                Ok(serde_json::to_value(res)?)
            }
            HttpInner::Legacy { .. } => {
                self.legacy_request(
                    "tools/call",
                    json!({ "name": raw_name, "arguments": args }),
                    effective_timeout,
                )
                .await
            }
        }
    }

    async fn legacy_initialize(&self) -> anyhow::Result<()> {
        let _ = self
            .legacy_request(
                "initialize",
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": {
                        "name": "EnterpriseAgent",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
                self.default_tool_timeout,
            )
            .await?;
        let _ = self
            .legacy_send_raw(json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized",
                "params": {}
            }))
            .await;
        Ok(())
    }

    async fn legacy_send_raw(&self, body: Value) -> anyhow::Result<reqwest::Response> {
        let HttpInner::Legacy {
            client,
            url,
            headers,
            bearer_token,
            session_id,
            ..
        } = &self.inner
        else {
            anyhow::bail!("not legacy transport");
        };
        let mut req = client
            .post(url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .json(&body);

        for (k, v) in headers {
            req = req.header(k, v);
        }
        if let Some(tok) = bearer_token
            && !headers.keys().any(|k| k.eq_ignore_ascii_case("authorization"))
        {
            req = req.header("Authorization", format!("Bearer {tok}"));
        }
        if let Some(sid) = session_id.lock().clone() {
            req = req.header("Mcp-Session-Id", sid);
        }

        let resp = req.send().await?;
        if let Some(sid_hdr) = resp.headers().get("mcp-session-id")
            && let Ok(s) = sid_hdr.to_str()
        {
            *session_id.lock() = Some(s.to_string());
        }
        Ok(resp)
    }

    async fn legacy_request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let HttpInner::Legacy { next_id, .. } = &self.inner else {
            anyhow::bail!("not legacy transport");
        };
        let id = next_id.fetch_add(1, Ordering::SeqCst);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });

        let resp = tokio::time::timeout(timeout, self.legacy_send_raw(payload))
            .await
            .map_err(|_| anyhow::anyhow!("MCP HTTP request `{method}` timed out"))??;
        let status = resp.status();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let text = resp.text().await?;
        if !status.is_success() {
            anyhow::bail!("MCP HTTP {status}: {text}");
        }

        let rpc_val = if content_type.contains("text/event-stream") {
            extract_sse_jsonrpc(&text, id)?
        } else {
            serde_json::from_str::<Value>(&text)?
        };

        if let Some(err) = rpc_val.get("error") {
            anyhow::bail!("MCP RPC error: {err}");
        }
        Ok(rpc_val.get("result").cloned().unwrap_or(Value::Null))
    }
}

fn extract_sse_jsonrpc(sse_body: &str, expected_id: u64) -> anyhow::Result<Value> {
    let mut last_valid: Option<Value> = None;
    for line in sse_body.lines() {
        let trimmed = line.trim();
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(data) {
            if val.get("id").and_then(|v| v.as_u64()) == Some(expected_id) {
                return Ok(val);
            }
            last_valid = Some(val);
        }
    }
    last_valid.ok_or_else(|| anyhow::anyhow!("empty SSE response from MCP server"))
}
