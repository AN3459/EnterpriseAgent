use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use dashmap::DashMap;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, oneshot};

pub struct StdioMcpClient {
    stdin: Mutex<ChildStdin>,
    pending: Arc<DashMap<u64, oneshot::Sender<Result<Value, String>>>>,
    next_id: AtomicU64,
    default_timeout: Duration,
    _child: Mutex<Child>,
}

impl StdioMcpClient {
    pub async fn connect(
        command: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
        startup_timeout: Duration,
        default_timeout: Duration,
    ) -> anyhow::Result<Self> {
        let mut cmd = Command::new(command);
        cmd.args(args);
        Self::connect_command(cmd, env, startup_timeout, default_timeout, false).await
    }

    pub(crate) async fn connect_command(
        mut cmd: Command,
        env: &BTreeMap<String, String>,
        startup_timeout: Duration,
        default_timeout: Duration,
        isolate_home: bool,
    ) -> anyhow::Result<Self> {
        cmd.env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        for key in ["PATH", "HOME", "TMPDIR", "LANG", "SYSTEMROOT", "USERPROFILE"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.envs(env);
        if isolate_home && let Some(path) = cmd.as_std().get_current_dir().map(Path::to_path_buf) {
            cmd.env("HOME", &path).env("TMPDIR", &path).env("USERPROFILE", path);
        }
        #[cfg(unix)]
        cmd.process_group(0);

        let mut child = cmd
            .spawn()
            .map_err(|e| anyhow::anyhow!("failed to spawn MCP stdio: {e}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("MCP child stdin missing"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("MCP child stdout missing"))?;

        let pending: Arc<DashMap<u64, oneshot::Sender<Result<Value, String>>>> =
            Arc::new(DashMap::new());
        let pending_reader = pending.clone();

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                if let Some(id) = val.get("id").and_then(|v| v.as_u64())
                    && let Some((_, tx)) = pending_reader.remove(&id)
                {
                    if let Some(err) = val.get("error") {
                        let _ = tx.send(Err(err.to_string()));
                    } else {
                        let _ = tx.send(Ok(val.get("result").cloned().unwrap_or(Value::Null)));
                    }
                }
            }
        });

        let client = Self {
            stdin: Mutex::new(stdin),
            pending,
            next_id: AtomicU64::new(1),
            default_timeout,
            _child: Mutex::new(child),
        };

        client.initialize(startup_timeout).await?;
        Ok(client)
    }

    async fn initialize(&self, startup_timeout: Duration) -> anyhow::Result<()> {
        let _ = self
            .request_with_timeout(
                "initialize",
                json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": {
                        "name": "EnterpriseAgent",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
                startup_timeout,
            )
            .await?;
        self.notify("notifications/initialized", json!({})).await?;
        Ok(())
    }

    pub async fn notify(&self, method: &str, params: Value) -> anyhow::Result<()> {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        let line = format!("{}\n", serde_json::to_string(&payload)?);
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(line.as_bytes()).await?;
        stdin.flush().await?;
        Ok(())
    }

    pub async fn request(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.request_with_timeout(method, params, self.default_timeout)
            .await
    }

    pub async fn request_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> anyhow::Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let (tx, rx) = oneshot::channel();
        self.pending.insert(id, tx);

        let line = format!("{}\n", serde_json::to_string(&payload)?);
        {
            let mut stdin = self.stdin.lock().await;
            if let Err(e) = stdin.write_all(line.as_bytes()).await {
                self.pending.remove(&id);
                return Err(e.into());
            }
            if let Err(e) = stdin.flush().await {
                self.pending.remove(&id);
                return Err(e.into());
            }
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(val))) => Ok(val),
            Ok(Ok(Err(rpc_err))) => anyhow::bail!("MCP RPC error: {rpc_err}"),
            Ok(Err(_)) => anyhow::bail!("MCP stdio closed before response"),
            Err(_) => {
                self.pending.remove(&id);
                anyhow::bail!("MCP request `{method}` timed out after {}s", timeout.as_secs());
            }
        }
    }
}
