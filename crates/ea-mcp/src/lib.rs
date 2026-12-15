pub mod builtins;
pub mod config_discovery;
pub mod credentials;
pub mod department;
pub mod http;
pub mod mcp_http_client;
pub mod stdio;
mod stdio_scope;
pub mod store;
pub mod tool_name;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use dashmap::DashMap;
use ea_llm::ToolDefinition;
use ea_protocol::{
    McpDoctorReport, McpInheritance, McpServerRecord, McpServerStatus, McpToolBrief,
    McpTransportSpec, now_ms,
};
use serde_json::{Value, json};
use xai_circuit_breaker::{BreakerConfig, CircuitBreakerRegistry};

use crate::builtins::gitea::{self, AccountVerificationError, GiteaConnectorClient};
use crate::builtins::outlook::OutlookConnectorClient;
use crate::config_discovery::{DiscoveredMcpServer, discover_mcp_configs};
use crate::credentials::{McpCredentialRecord, McpCredentialStore};
use crate::http::HttpMcpClient;
use crate::stdio::StdioMcpClient;
use crate::store::McpStore;
use crate::tool_name::format_mcp_tool_name;

const DEFAULT_STARTUP_TIMEOUT_SEC: u64 = 15;
const DEFAULT_TOOL_TIMEOUT_SEC: u64 = 60;

enum TransportClient {
    Stdio(StdioMcpClient),
    Http(HttpMcpClient),
    Outlook(OutlookConnectorClient),
    Gitea(GiteaConnectorClient),
}

impl TransportClient {
    async fn list_tools(&self) -> anyhow::Result<Value> {
        match self {
            TransportClient::Stdio(c) => c.request("tools/list", json!({})).await,
            TransportClient::Http(c) => c.list_tools().await,
            TransportClient::Outlook(_) => Ok(json!({"tools": builtins::outlook::tools()})),
            TransportClient::Gitea(_) => Ok(json!({"tools": builtins::gitea::tools()})),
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
            TransportClient::Outlook(c) => {
                tokio::time::timeout(timeout, c.call(raw_name, args)).await?
            }
            TransportClient::Gitea(c) => {
                tokio::time::timeout(timeout, c.call(raw_name, args)).await?
            }
        }
    }
    async fn verified_identity(&self, server: &mut McpServerRecord) -> anyhow::Result<()> {
        let secrets = server.spec.secret_values();
        match (self, &mut server.spec) {
            (
                Self::Outlook(client),
                McpTransportSpec::BuiltinOutlook {
                    account_email,
                    account_display_name,
                    ..
                },
            ) => {
                let (email, display_name) = client.profile().await?;
                anyhow::ensure!(
                    account_email.is_empty() || account_email.eq_ignore_ascii_case(&email),
                    "Outlook account does not match the configured mailbox"
                );
                *account_email = clean_identity(client.redact(email).await);
                *account_display_name = clean_identity(client.redact(display_name).await);
                server.account_identity = Some(account_email.clone());
            }
            (
                Self::Gitea(client),
                McpTransportSpec::BuiltinGitea {
                    account_login,
                    account_email,
                    base_url,
                    ..
                },
            ) => {
                let profile = client.profile().await?;
                *account_login = clean_identity(scrub(
                    profile["login"].as_str().unwrap_or_default().into(),
                    &secrets,
                ));
                *account_email = clean_identity(scrub(
                    profile["email"].as_str().unwrap_or_default().into(),
                    &secrets,
                ));
                let label = if account_email.is_empty() {
                    base_url
                } else {
                    account_email
                };
                server.account_identity = Some(format!("@{} ({})", account_login, label));
            }
            _ => {}
        }
        Ok(())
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
    generation: uuid::Uuid,
    secrets: Vec<String>,
    client: Arc<TransportClient>,
    tools: Vec<(McpToolBrief, Value)>,
}

#[derive(Clone)]
struct RegisteredToolRoute {
    generation: uuid::Uuid,
    is_write_tool: bool,
    require_write_approval: bool,
    account_identity: Option<String>,
    server_id: String,
    server_name: String,
    raw_tool_name: String,
    brief: McpToolBrief,
    input_schema: Value,
    tool_timeout_sec: u64,
}

#[derive(Clone)]
pub struct McpToolPolicy {
    generation: uuid::Uuid,
    pub is_write_tool: bool,
    pub require_write_approval: bool,
    pub account_identity: Option<String>,
}

pub struct GiteaGitCredentials {
    pub base_url: String,
    pub access_token: String,
    pub account_login: String,
    pub require_write_approval: bool,
}

pub struct ConnectorUpdate {
    pub id: Option<String>,
    pub name: String,
    pub preset_id: Option<String>,
    pub enabled: bool,
    pub spec: McpTransportSpec,
    pub expected_email: Option<String>,
}

// These shipped stdio presets duplicate native tools. Keep their stored records for
// compatibility, but don't start them or include them in any agent's MCP catalog.
fn is_retired_preset(name: &str, preset_id: Option<&str>, spec: &McpTransportSpec) -> bool {
    let McpTransportSpec::Stdio { command, args, env } = spec else {
        return false;
    };
    matches!(preset_id, Some("filesystem" | "fetch"))
        || (preset_id.is_none()
            && name.eq_ignore_ascii_case("fetch")
            && command == "uvx"
            && args == &["mcp-server-fetch"]
            && env.is_empty())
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
    store: Arc<McpStore>,
    private_history: AtomicBool,
    scope_locks: DashMap<String, Arc<tokio::sync::Mutex<()>>>,
    data_dir: PathBuf,
    credentials: McpCredentialStore,
    discovered: DashMap<String, DiscoveredMcpServer>,
    connected: DashMap<String, ConnectedServer>,
    last_errors: DashMap<String, String>,
    tool_routes: DashMap<(String, String), RegisteredToolRoute>,
    breakers: CircuitBreakerRegistry,
}

impl McpHub {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        let data_dir = db_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let cred_path = data_dir.join("mcp_credentials.json");
        let store = Arc::new(McpStore::open(db_path)?);
        let private_history = AtomicBool::new(store.has_private_history()?);
        Ok(Self {
            store,
            private_history,
            scope_locks: DashMap::new(),
            data_dir,
            credentials: McpCredentialStore::load(cred_path),
            discovered: DashMap::new(),
            connected: DashMap::new(),
            last_errors: DashMap::new(),
            tool_routes: DashMap::new(),
            breakers: CircuitBreakerRegistry::new(BreakerConfig::client()),
        })
    }

    /// Legacy unauthenticated access cannot be used with scopes or their historical transcripts.
    pub fn has_private_history(&self) -> bool {
        self.private_history.load(Ordering::Acquire)
    }

    pub fn credentials(&self) -> &McpCredentialStore {
        &self.credentials
    }

    pub fn set_credential(
        &self,
        server_name: &str,
        record: McpCredentialRecord,
    ) -> anyhow::Result<()> {
        self.credentials.set(server_name, record)
    }

    /// Discovers MCP servers from `.ea/config.toml`, `.grok/config.toml`, `.mcp.json`, `.cursor/mcp.json`,
    /// `~/.claude.json`, and `<data_dir>/config.toml`, syncing them without overwriting SQLite overrides.
    pub fn load_discovered_configs(
        &self,
        workspace_cwd: Option<&Path>,
    ) -> Vec<DiscoveredMcpServer> {
        let list = discover_mcp_configs(Some(&self.data_dir), workspace_cwd);
        self.discovered.clear();
        for item in &list {
            self.discovered.insert(item.name.clone(), item.clone());
        }
        list
    }

    fn effective_servers(&self) -> anyhow::Result<Vec<ServerRuntimeMeta>> {
        let mut by_name: BTreeMap<(String, String), ServerRuntimeMeta> = BTreeMap::new();
        for entry in &self.discovered {
            let d = entry.value();
            by_name.insert(
                (String::new(), d.name.clone()),
                ServerRuntimeMeta {
                    record: McpServerRecord {
                    owner_department_id:None,
                        owner_agent_id: None,
                        preset_id: None,
                        account_identity: None,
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
            let disc = s
                .owner_agent_id
                .is_none()
                .then(|| self.discovered.get(&s.name).map(|e| e.value().clone()))
                .flatten();
            by_name.insert(
                (s.owner_agent_id.clone().unwrap_or_default(), s.name.clone()),
                ServerRuntimeMeta {
                    record: s,
                    source: "sqlite".to_string(),
                    startup_timeout_sec: disc.as_ref().and_then(|d| d.startup_timeout_sec),
                    tool_timeout_sec: disc.as_ref().and_then(|d| d.tool_timeout_sec),
                    tool_timeouts: disc
                        .as_ref()
                        .map(|d| d.tool_timeouts.clone())
                        .unwrap_or_default(),
                    oauth_enabled: disc.as_ref().is_some_and(|d| d.oauth_enabled),
                },
            );
        }
        Ok(by_name
            .into_values()
            .filter(|meta| {
                let server = &meta.record;
                !is_retired_preset(&server.name, server.preset_id.as_deref(), &server.spec)
            })
            .collect())
    }

    pub fn list_statuses(&self) -> anyhow::Result<Vec<McpServerStatus>> {
        self.list_statuses_for_scope(None)
    }

    pub fn list_statuses_for_scope(
        &self,
        owner: Option<&str>,
    ) -> anyhow::Result<Vec<McpServerStatus>> {
        Ok(self
            .effective_servers()?
            .into_iter()
            .filter(|meta| meta.record.owner_agent_id.as_deref() == owner)
            .map(|meta| self.status(meta))
            .collect())
    }

    fn status(&self, meta: ServerRuntimeMeta) -> McpServerStatus {
        let server = meta.record;
        let conn = self.connected.get(&server.id);
        let oauth_status = server.owner_agent_id.is_none().then(|| {
            self.credentials
                .oauth_status(&server.name, meta.oauth_enabled)
        });
        McpServerStatus {
            error: self.last_errors.get(&server.id).map(|e| e.clone()),
            connected: conn.is_some(),
            tools: conn
                .as_ref()
                .map(|c| c.tools.iter().map(|(brief, _)| brief.clone()).collect())
                .unwrap_or_default(),
            server,
            source: Some(meta.source),
            startup_timeout_sec: meta.startup_timeout_sec,
            tool_timeout_sec: meta.tool_timeout_sec,
            oauth_status,
        }
    }

    fn scope_lock(&self, owner: Option<&str>) -> Arc<tokio::sync::Mutex<()>> {
        self.scope_locks
            .entry(owner.unwrap_or_default().to_owned())
            .or_default()
            .clone()
    }

    fn find_server(
        &self,
        owner: Option<&str>,
        id_or_name: &str,
    ) -> anyhow::Result<ServerRuntimeMeta> {
        let servers = self.effective_servers()?;
        let mut candidates = servers
            .into_iter()
            .filter(|meta| meta.record.owner_agent_id.as_deref() == owner);
        if owner.is_some() {
            return candidates
                .find(|m| m.record.id == id_or_name)
                .ok_or_else(|| anyhow::anyhow!("MCP server not found"));
        }
        candidates
            .find(|m| m.record.id == id_or_name || m.record.name == id_or_name)
            .ok_or_else(|| anyhow::anyhow!("MCP server not found"))
    }

    pub async fn upsert_and_connect(
        &self,
        id: Option<String>,
        name: String,
        enabled: bool,
        spec: McpTransportSpec,
    ) -> anyhow::Result<McpServerStatus> {
        self.upsert_scoped(
            None,
            ConnectorUpdate {
                id,
                name,
                preset_id: None,
                enabled,
                spec,
                expected_email: None,
            },
        )
        .await
    }

    pub async fn upsert_scoped(
        &self,
        owner: Option<&str>,
        update: ConnectorUpdate,
    ) -> anyhow::Result<McpServerStatus> {
        self.upsert_with_previous(owner, update, false).await
    }

    pub async fn upsert_authorized_outlook(
        &self,
        owner: &str,
        update: ConnectorUpdate,
    ) -> anyhow::Result<McpServerStatus> {
        self.upsert_with_previous(Some(owner), update, true).await
    }

    async fn upsert_with_previous(
        &self,
        owner: Option<&str>,
        update: ConnectorUpdate,
        replace_outlook: bool,
    ) -> anyhow::Result<McpServerStatus> {
        let lock = self.scope_lock(owner);
        let _guard = lock.lock().await;
        let ConnectorUpdate {
            id,
            name,
            enabled,
            preset_id,
            mut spec,
            expected_email,
        } = update;
        anyhow::ensure!(
            owner.is_some()
                || !matches!(
                    spec,
                    McpTransportSpec::BuiltinOutlook { .. } | McpTransportSpec::BuiltinGitea { .. }
                ),
            "Built-in account connections require an Agent scope"
        );
        let (name, preset_id) = match &spec {
            McpTransportSpec::BuiltinOutlook { .. } => {
                ("outlook".to_owned(), Some("outlook".to_owned()))
            }
            McpTransportSpec::BuiltinGitea { .. } => ("gitea".to_owned(), Some("gitea".to_owned())),
            _ => (name.trim().to_owned(), preset_id),
        };
        anyhow::ensure!(
            !name.is_empty() && name.len() <= 100,
            "Invalid MCP server name"
        );
        anyhow::ensure!(
            !is_retired_preset(&name, preset_id.as_deref(), &spec),
            "The workspace file and web fetch tools are built in"
        );
        let servers = self.effective_servers()?;
        let previous = if let Some(id) = id {
            let existing = self.store.get(&id)?;
            match existing {
                Some(existing) if existing.owner_agent_id.as_deref() == owner => Some(existing),
                None if owner.is_none()
                    && (servers
                        .iter()
                        .any(|m| m.record.id == id && m.record.owner_agent_id.is_none())
                        || !id.starts_with("disc_")) =>
                {
                    None
                }
                _ => anyhow::bail!("MCP server not found"),
            }
            .map(|existing| (id.clone(), Some(existing)))
            .unwrap_or((id, None))
        } else {
            let existing = self.store.list()?.into_iter().find(|server| {
                server.owner_agent_id.as_deref() == owner
                    && server.name == name
                    && (replace_outlook
                        || is_retired_preset(&server.name, server.preset_id.as_deref(), &server.spec))
            });
            let id = existing
                .as_ref()
                .map(|m| m.id.clone())
                .unwrap_or_else(new_server_id);
            (id, existing)
        };
        let (id, previous) = previous;
        if owner.is_some() {
            let key = tool_name::sanitize_segment(&name, true, "server");
            anyhow::ensure!(
                !servers.iter().any(|m| m.record.id != id
                    && m.record.owner_agent_id.as_deref() == owner
                    && tool_name::sanitize_segment(&m.record.name, true, "server") == key),
                "This MCP name is already in use"
            );
        }
        anyhow::ensure!(
            spec.restore_masked_secrets(previous.as_ref().map(|r| &r.spec)),
            "Re-enter credentials for this connector destination"
        );
        if let McpTransportSpec::BuiltinGitea { access_token, .. } = &mut spec {
            *access_token = access_token.trim().to_owned();
        }
        let identity = previous
            .as_ref()
            .filter(|old| old.spec == spec || same_builtin_credentials(&old.spec, &spec));
        let account_identity = identity.and_then(|r| r.account_identity.clone());
        sync_identity_fields(&mut spec, identity.map(|r| &r.spec));
        if let (Some(expected), McpTransportSpec::BuiltinOutlook { account_email, .. }) =
            (expected_email, &mut spec)
        {
            anyhow::ensure!(
                !expected.trim().is_empty(),
                "Employee directory email is required"
            );
            *account_email = expected;
        }
        validate_spec(&spec)?;
        let record = McpServerRecord {
                    owner_department_id:None,
            id,
            name,
            preset_id,
            account_identity,
            owner_agent_id: owner.map(str::to_owned),
            enabled,
            spec,
            created_at_ms: previous.map_or_else(now_ms, |r| r.created_at_ms),
        };
        self.store.save(&record)?;
        if owner.is_some() {
            self.private_history.store(true, Ordering::Release);
        }
        let meta = self.find_server(owner, &record.id)?;
        self.refresh_meta(meta).await
    }

    pub async fn remove_server(&self, id: &str) -> anyhow::Result<bool> {
        self.remove_scoped(None, id).await
    }

    pub async fn remove_scoped(&self, owner: Option<&str>, id: &str) -> anyhow::Result<bool> {
        let lock = self.scope_lock(owner);
        let _guard = lock.lock().await;
        let deleted = self.store.delete(id, owner)?;
        if deleted {
            self.disconnect_server(id);
            self.last_errors.remove(id);
        }
        Ok(deleted)
    }

    pub async fn refresh_all_enabled(&self) {
        let Ok(servers) = self.effective_servers() else {
            return;
        };
        for meta in servers.into_iter().filter(|m| m.record.enabled) {
            let _ = self
                .refresh_scoped(meta.record.owner_agent_id.as_deref(), &meta.record.id)
                .await;
        }
    }

    pub async fn refresh_server(&self, id_or_name: &str) -> anyhow::Result<McpServerStatus> {
        self.refresh_scoped(None, id_or_name).await
    }

    pub async fn refresh_scoped(
        &self,
        owner: Option<&str>,
        id_or_name: &str,
    ) -> anyhow::Result<McpServerStatus> {
        let lock = self.scope_lock(owner);
        let _guard = lock.lock().await;
        self.refresh_meta(self.find_server(owner, id_or_name)?)
            .await
    }

    async fn refresh_meta(&self, mut meta: ServerRuntimeMeta) -> anyhow::Result<McpServerStatus> {
        let mut server = meta.record.clone();
        self.disconnect_server(&server.id);
        self.last_errors.remove(&server.id);
        if !server.enabled {
            return Ok(self.status(meta));
        }

        if server.owner_agent_id.is_some()
            && matches!(server.spec, McpTransportSpec::Stdio { .. })
            && !stdio_scope::is_available()
        {
            self.last_errors
                .insert(server.id, "isolated_stdio_unavailable".into());
            return Ok(self.status(meta));
        }

        let startup_timeout = Duration::from_secs(
            meta.startup_timeout_sec
                .unwrap_or(DEFAULT_STARTUP_TIMEOUT_SEC),
        );
        let default_tool_timeout =
            Duration::from_secs(meta.tool_timeout_sec.unwrap_or(DEFAULT_TOOL_TIMEOUT_SEC));
        let bearer_token = if server.owner_agent_id.is_none() {
            self.credentials
                .get(&server.name)
                .and_then(|c| c.active_token().map(ToString::to_string))
        } else {
            None
        };
        let mut secrets = server.spec.secret_values();
        secrets.extend(bearer_token.clone());
        let connected = async {
            let client = match &server.spec {
                McpTransportSpec::Stdio { command, args, env } => {
                    let client = if server.owner_agent_id.is_some() {
                        let scoped = stdio_scope::command(
                            &self.data_dir,
                            &server.id,
                            command,
                            args,
                            server.preset_id.as_deref() == Some("filesystem"),
                        )?;
                        StdioMcpClient::connect_command(
                            scoped,
                            env,
                            startup_timeout,
                            default_tool_timeout,
                            true,
                        )
                        .await?
                    } else {
                        StdioMcpClient::connect(
                            command,
                            args,
                            env,
                            startup_timeout,
                            default_tool_timeout,
                        )
                        .await?
                    };
                    TransportClient::Stdio(client)
                }
                McpTransportSpec::Http { url, headers } => TransportClient::Http(
                    HttpMcpClient::connect(
                        &server.name,
                        url,
                        headers,
                        bearer_token,
                        startup_timeout,
                        default_tool_timeout,
                    )
                    .await?,
                ),
                McpTransportSpec::BuiltinOutlook { .. } => {
                    TransportClient::Outlook(OutlookConnectorClient::new(
                        server.id.clone(),
                        server.spec.clone(),
                        self.store.clone(),
                    )?)
                }
                McpTransportSpec::BuiltinGitea {
                    base_url,
                    access_token,
                    default_owner,
                    ..
                } => TransportClient::Gitea(GiteaConnectorClient::new(
                    base_url,
                    access_token,
                    default_owner,
                )?),
            };
            client.verified_identity(&mut server).await?;
            let tools = client.list_tools().await?;
            Ok::<_, anyhow::Error>((Arc::new(client), tools))
        };
        let (client, mut tools_val) = match tokio::time::timeout(startup_timeout, connected).await {
            Ok(Ok(result)) => result,
            outcome => {
                let message = match outcome {
                    Ok(Err(err)) => err.downcast_ref::<AccountVerificationError>()
                        .map(AccountVerificationError::code)
                        .unwrap_or_else(|| "Connector verification failed".into()),
                    Err(_) if matches!(server.spec, McpTransportSpec::BuiltinGitea { .. }) =>
                        AccountVerificationError::Timeout.code(),
                    Err(_) => "Connector verification timed out".into(),
                    Ok(Ok(_)) => unreachable!(),
                };
                self.last_errors.insert(server.id.clone(), message);
                return Ok(self.status(meta));
            }
        };

        if server.account_identity.is_some() {
            // OAuth refresh may have rotated the tokens while verifying the connection.
            if let Some(stored) = self.store.get(&server.id)? {
                let identity_spec = server.spec.clone();
                server.spec = stored.spec;
                sync_identity_fields(&mut server.spec, Some(&identity_spec));
                self.store.save(&server)?;
            }
            meta.record = server.clone();
        }
        redact_json(&mut tools_val, &secrets);
        let generation = uuid::Uuid::new_v4();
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
                    (server.owner_agent_id.clone().unwrap_or_default(), qualified),
                    RegisteredToolRoute {
                        generation,
                        is_write_tool: is_write_tool(&server.spec, raw_name),
                        require_write_approval: match &server.spec {
                            McpTransportSpec::BuiltinOutlook {
                                require_write_approval,
                                ..
                            }
                            | McpTransportSpec::BuiltinGitea {
                                require_write_approval,
                                ..
                            } => *require_write_approval,
                            _ => false,
                        },
                        account_identity: server.account_identity.clone(),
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

        self.connected.insert(
            server.id,
            ConnectedServer {
                generation,
                secrets,
                client,
                tools: parsed_tools,
            },
        );
        Ok(self.status(meta))
    }

    /// Runs a live connectivity probe + `tools/list` diagnostic for an MCP server.
    pub async fn doctor(&self, server_id_or_name: &str) -> anyhow::Result<McpDoctorReport> {
        let start = Instant::now();
        let status = self.refresh_server(server_id_or_name).await?;
        let latency_ms = start.elapsed().as_millis() as u64;
        let transport = status.server.spec.kind().to_owned();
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
        let meta = self.find_server(None, server_id_or_name)?;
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
        let keys: Vec<_> = self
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
    pub fn tool_definitions_filtered(
        &self,
        allowed_server_ids: Option<&[String]>,
    ) -> Vec<ToolDefinition> {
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
    pub fn tool_definitions_for_inheritance(
        &self,
        inheritance: &McpInheritance,
    ) -> Vec<ToolDefinition> {
        let mut ordered: BTreeMap<String, ToolDefinition> = BTreeMap::new();
        for entry in &self.tool_routes {
            let r = entry.value();
            let (scope, name) = entry.key();
            if !scope.is_empty() || !inheritance.allows(&r.server_id, &r.server_name) {
                continue;
            }
            ordered.insert(
                name.clone(),
                ToolDefinition {
                    name: name.clone(),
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
        self.search_tools_for_agent(query, None, inheritance, limit)
    }

    pub fn search_tools_for_agent(
        &self,
        query: &str,
        agent_id: Option<&str>,
        inheritance: &McpInheritance,
        limit: usize,
    ) -> Vec<McpToolMatch> {
        let agent_id = connector_scope(agent_id);
        let routes: Vec<_> = self
            .tool_routes
            .iter()
            .map(|entry| (entry.key().clone(), entry.value().clone()))
            .collect();
        let mut visible = BTreeMap::new();
        for ((scope, name), route) in routes {
            if scope.is_empty() && inheritance.allows(&route.server_id, &route.server_name) {
                visible.entry(name).or_insert(route);
            } else if Some(scope.as_str()) == agent_id {
                visible.insert(name, route);
            }
        }
        let terms: Vec<String> = query
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
            .map(|t| t.trim().to_ascii_lowercase())
            .filter(|t| !t.is_empty())
            .collect();

        let mut matches = Vec::new();
        for (name, r) in visible {
            let qual_lower = name.to_ascii_lowercase();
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
                    tool_name: name,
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
        self.call_tool_for_agent(qualified_name, args, None, inheritance)
            .await
            .map_err(|e| e.to_string())
    }

    pub fn tool_policy_for_agent(
        &self,
        name: &str,
        agent_id: Option<&str>,
        inheritance: &McpInheritance,
    ) -> Option<McpToolPolicy> {
        let route = self.resolve_route(name, agent_id, inheritance)?;
        Some(McpToolPolicy {
            generation: route.generation,
            is_write_tool: route.is_write_tool,
            require_write_approval: route.require_write_approval,
            account_identity: route.account_identity,
        })
    }

    pub async fn call_tool_for_agent(
        &self,
        name: &str,
        args: Value,
        agent_id: Option<&str>,
        inheritance: &McpInheritance,
    ) -> anyhow::Result<String> {
        self.call_tool_checked(name, args, agent_id, inheritance, None)
            .await
    }

    pub async fn call_tool_checked(
        &self,
        qualified_name: &str,
        args: Value,
        agent_id: Option<&str>,
        inheritance: &McpInheritance,
        policy: Option<&McpToolPolicy>,
    ) -> anyhow::Result<String> {
        let route = self
            .resolve_route(qualified_name, agent_id, inheritance)
            .ok_or_else(|| {
                if self
                    .resolve_route(qualified_name, None, &McpInheritance::All)
                    .is_some()
                {
                    anyhow::anyhow!(
                        "MCP tool {qualified_name} denied by this agent's McpInheritance policy"
                    )
                } else {
                    anyhow::anyhow!("MCP tool not connected: {qualified_name}")
                }
            })?;
        anyhow::ensure!(
            policy.is_none_or(|p| p.generation == route.generation),
            "MCP connector changed. Discover the tool again before retrying."
        );

        let breaker = self.breakers.get(&route.server_id);
        if let Some(cb) = &breaker
            && let Err(open) = cb.check()
        {
            anyhow::bail!(
                "MCP circuit breaker open for `{}` (retry after {}ms)",
                route.server_name,
                open.retry_after.as_millis()
            );
        }

        let (client, secrets) = {
            let conn = self
                .connected
                .get(&route.server_id)
                .ok_or_else(|| anyhow::anyhow!("MCP server disconnected for `{qualified_name}`"))?;
            anyhow::ensure!(conn.generation == route.generation, "MCP connector changed");
            (conn.client.clone(), conn.secrets.clone())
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
                let message = scrub(e.to_string(), &secrets);
                let message = if let TransportClient::Outlook(client) = &*client {
                    client.redact(message).await
                } else {
                    message
                };
                anyhow::bail!("MCP call failed: {message}");
            }
        };

        let is_error = res
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let text = scrub(flatten_mcp_content(&res), &secrets);
        let text = if let TransportClient::Outlook(client) = &*client {
            client.redact(text).await
        } else {
            text
        };
        if is_error {
            anyhow::bail!("{text}");
        }
        Ok(text)
    }

    fn resolve_route(
        &self,
        qualified_name: &str,
        agent_id: Option<&str>,
        inheritance: &McpInheritance,
    ) -> Option<RegisteredToolRoute> {
        let resolve = |name: &str| {
            if let Some(scope) = connector_scope(agent_id)
                && let Some(route) = self.tool_routes.get(&(scope.to_owned(), name.to_owned()))
            {
                return Some(route.value().clone());
            }
            let route = self.tool_routes.get(&(String::new(), name.to_owned()))?;
            inheritance
                .allows(&route.server_id, &route.server_name)
                .then(|| route.value().clone())
        };
        resolve(qualified_name).or_else(|| qualified_name.strip_prefix("mcp__").and_then(resolve))
    }

    pub fn format_agent_connectors_summary(
        &self,
        agent_id: Option<&str>,
        inheritance: &McpInheritance,
    ) -> Option<String> {
        let agent_id = connector_scope(agent_id);
        let servers = self.effective_servers().ok()?;
        let mut visible = BTreeMap::new();
        for meta in servers {
            let server = meta.record;
            let Some(conn) = self.connected.get(&server.id) else {
                continue;
            };
            if conn.tools.is_empty() {
                continue;
            }
            let identity = server
                .account_identity
                .as_deref()
                .map(clean_identity)
                .unwrap_or_default();
            let name = tool_name::sanitize_segment(&server.name, true, "server");
            let label = if identity.is_empty() {
                String::new()
            } else {
                format!("Account: {identity}, ")
            };
            let line = format!(
                r#"- {name} ({label}{} tools) — call search_tool("{name}") to inspect"#,
                conn.tools.len()
            );
            if server.owner_agent_id.is_none() && inheritance.allows(&server.id, &server.name) {
                visible.entry(name).or_insert(line);
            } else if server.owner_agent_id.is_some()
                && server.owner_agent_id.as_deref() == agent_id
            {
                visible.insert(name, line);
            }
        }
        (!visible.is_empty()).then(|| {
            format!(
                "<connected_integrations>
{}
</connected_integrations>",
                visible.into_values().collect::<Vec<_>>().join(
                    "
"
                )
            )
        })
    }

    pub fn department_git_endpoint(
        &self,
        department: &str,
        server: &str,
        identity: &str,
    ) -> Option<String> {
        let record = self.store.department_record(department, server).ok()??;
        if !record.enabled
            || record.account_identity.as_deref() != Some(identity)
            || record.preset_id.as_deref() != Some("gitea")
        {
            return None;
        }
        store::department_hosts(&record.spec).ok()?;
        let McpTransportSpec::BuiltinGitea {
            base_url,
            account_login,
            ..
        } = record.spec
        else {
            return None;
        };
        if !account_login.is_empty() && account_login != identity {
            return None;
        }
        Some(gitea::instance_url(&base_url).ok()?.to_string())
    }

    pub fn gitea_git_credentials(&self, agent_id: &str) -> Option<GiteaGitCredentials> {
        let meta = self.effective_servers().ok()?.into_iter().find(|m| {
            m.record.owner_agent_id.as_deref() == Some(agent_id)
                && m.record.enabled
                && self.connected.contains_key(&m.record.id)
                && matches!(m.record.spec, McpTransportSpec::BuiltinGitea { .. })
        })?;
        let McpTransportSpec::BuiltinGitea {
            base_url,
            access_token,
            account_login,
            require_write_approval,
            ..
        } = meta.record.spec
        else {
            return None;
        };
        Some(GiteaGitCredentials {
            base_url: gitea::instance_url(&base_url).ok()?.to_string(),
            access_token,
            account_login,
            require_write_approval,
        })
    }
}

fn new_server_id() -> String {
    format!("mcp_{}", uuid::Uuid::new_v4().simple())
}

fn connector_scope(agent_id: Option<&str>) -> Option<&str> {
    agent_id
        .map(|id| id.strip_prefix("group_boro:").unwrap_or(id))
        .filter(|id| !id.is_empty())
}

fn same_builtin_credentials(previous: &McpTransportSpec, next: &McpTransportSpec) -> bool {
    matches!(
        previous,
        McpTransportSpec::BuiltinGitea { .. } | McpTransportSpec::BuiltinOutlook { .. }
    ) && previous.same_credential_destination(next)
        && previous.secret_values() == next.secret_values()
}

fn sync_identity_fields(spec: &mut McpTransportSpec, identity: Option<&McpTransportSpec>) {
    match spec {
        McpTransportSpec::BuiltinOutlook {
            account_email,
            account_display_name,
            ..
        } => {
            account_email.clear();
            account_display_name.clear();
            if let Some(McpTransportSpec::BuiltinOutlook {
                account_email: email,
                account_display_name: name,
                ..
            }) = identity
            {
                account_email.clone_from(email);
                account_display_name.clone_from(name);
            }
        }
        McpTransportSpec::BuiltinGitea {
            account_login,
            account_email,
            ..
        } => {
            account_login.clear();
            account_email.clear();
            if let Some(McpTransportSpec::BuiltinGitea {
                account_login: login,
                account_email: email,
                ..
            }) = identity
            {
                account_login.clone_from(login);
                account_email.clone_from(email);
            }
        }
        _ => {}
    }
}

fn validate_spec(spec: &McpTransportSpec) -> anyhow::Result<()> {
    match spec {
        McpTransportSpec::Stdio { command, .. } => {
            anyhow::ensure!(!command.trim().is_empty(), "MCP command is required")
        }
        McpTransportSpec::Http { url, .. } => {
            let url = url::Url::parse(url)?;
            anyhow::ensure!(
                matches!(url.scheme(), "http" | "https")
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.fragment().is_none(),
                "Invalid MCP HTTP URL"
            );
        }
        McpTransportSpec::BuiltinOutlook {
            authority_base_url,
            graph_base_url,
            ..
        } => {
            builtins::base_url(authority_base_url)?;
            builtins::base_url(graph_base_url)?;
        }
        McpTransportSpec::BuiltinGitea {
            base_url,
            access_token,
            ..
        } => {
            gitea::instance_url(base_url)?;
            reqwest::header::HeaderValue::from_str(&GiteaConnectorClient::authorization(
                access_token,
            ))?;
            anyhow::ensure!(
                !access_token.trim().is_empty(),
                "Gitea access token is required"
            );
        }
    }
    Ok(())
}

fn is_write_tool(spec: &McpTransportSpec, name: &str) -> bool {
    match spec {
        McpTransportSpec::BuiltinOutlook { .. } => {
            matches!(name, "send_email" | "reply_email" | "create_event")
        }
        McpTransportSpec::BuiltinGitea { .. } => {
            !matches!(name, "whoami") && !name.starts_with("get_") && !name.starts_with("list_")
        }
        _ => !["list_", "get_", "read_", "search_"]
            .iter()
            .any(|prefix| name.starts_with(prefix)),
    }
}

fn clean_identity(value: impl AsRef<str>) -> String {
    value
        .as_ref()
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>'))
        .take(256)
        .collect()
}

fn scrub(mut text: String, secrets: &[String]) -> String {
    for secret in secrets {
        text = text.replace(secret, ea_protocol::MCP_SECRET_MASK);
        let encoded_url: String = url::form_urlencoded::byte_serialize(secret.as_bytes()).collect();
        if encoded_url != *secret {
            text = text.replace(&encoded_url, ea_protocol::MCP_SECRET_MASK);
        }
        // JSON content can embed opaque credentials containing quotes or newlines.
        if let Ok(encoded) = serde_json::to_string(secret) {
            text = text.replace(&encoded[1..encoded.len() - 1], ea_protocol::MCP_SECRET_MASK);
        }
    }
    text
}

fn redact_json(value: &mut Value, secrets: &[String]) {
    match value {
        Value::String(text) => *text = scrub(std::mem::take(text), secrets),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|value| redact_json(value, secrets)),
        Value::Object(items) => {
            *items = std::mem::take(items)
                .into_iter()
                .map(|(key, mut value)| {
                    redact_json(&mut value, secrets);
                    (scrub(key, secrets), value)
                })
                .collect();
        }
        _ => {}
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
    async fn legacy_builtin_presets_are_inactive_and_custom_servers_remain_visible() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("mcp.db");
        let store = McpStore::open(&db).unwrap();
        for (id, name, owner, preset, spec) in [
            ("old-fetch", "fetch", None, None, McpTransportSpec::Stdio {
                command: "uvx".into(), args: vec!["mcp-server-fetch".into()], env: BTreeMap::new(),
            }),
            ("old-files", "workspace files", Some("agent"), Some("filesystem"), McpTransportSpec::Stdio {
                command: "npx".into(),
                args: vec!["-y".into(), "@modelcontextprotocol/server-filesystem".into(), "/tmp".into()],
                env: BTreeMap::new(),
            }),
            ("custom", "fetch", Some("agent"), None, McpTransportSpec::Http {
                url: "https://example.test/mcp".into(), headers: BTreeMap::new(),
            }),
        ] {
            store.save(&McpServerRecord {
                    owner_department_id:None,
                id: id.into(), name: name.into(), owner_agent_id: owner.map(str::to_owned),
                preset_id: preset.map(str::to_owned), account_identity: None, enabled: true,
                spec, created_at_ms: 0,
            }).unwrap();
        }
        let hub = McpHub::open(&db).unwrap();
        assert!(hub.list_statuses().unwrap().is_empty());
        let scoped = hub.list_statuses_for_scope(Some("agent")).unwrap();
        assert_eq!(scoped.len(), 1);
        assert_eq!(scoped[0].server.id, "custom");
        assert!(hub.refresh_server("old-fetch").await.is_err());
        assert!(hub.refresh_scoped(Some("agent"), "old-files").await.is_err());
        assert!(store.get("old-fetch").unwrap().is_some());
        let replacement = hub.upsert_and_connect(
            None,
            "fetch".into(),
            false,
            McpTransportSpec::Http {
                url: "https://example.test/extraction".into(),
                headers: BTreeMap::new(),
            },
        ).await.unwrap();
        assert_eq!(replacement.server.id, "old-fetch");
        assert_eq!(hub.list_statuses().unwrap().len(), 1);
    }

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
