use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{Value, json};

pub struct HttpMcpClient {
    client: reqwest::Client,
    url: String,
    headers: BTreeMap<String, String>,
    session_id: Mutex<Option<String>>,
    next_id: AtomicU64,
}

impl HttpMcpClient {
    pub async fn connect(url: &str, headers: &BTreeMap<String, String>) -> anyhow::Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .build()?;
        let inst = Self {
            client,
            url: url.to_string(),
            headers: headers.clone(),
            session_id: Mutex::new(None),
            next_id: AtomicU64::new(1),
        };
        inst.initialize().await?;
        Ok(inst)
    }

    async fn initialize(&self) -> anyhow::Result<()> {
        let _ = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": {
                        "name": "EnterpriseAgent",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            )
            .await?;

        let _ = self
            .send_raw(json!({
                "jsonrpc": "2.0",
                "method": "notifications/initialized",
                "params": {}
            }))
            .await;
        Ok(())
    }

    async fn send_raw(&self, body: Value) -> anyhow::Result<reqwest::Response> {
        let mut req = self
            .client
            .post(&self.url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .json(&body);

        for (k, v) in &self.headers {
            req = req.header(k, v);
        }
        if let Some(sid) = self.session_id.lock().clone() {
            req = req.header("Mcp-Session-Id", sid);
        }

        let resp = req.send().await?;
        if let Some(sid_hdr) = resp.headers().get("mcp-session-id")
            && let Ok(s) = sid_hdr.to_str()
        {
            *self.session_id.lock() = Some(s.to_string());
        }
        Ok(resp)
    }

    pub async fn request(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });

        let resp = self.send_raw(payload).await?;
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
