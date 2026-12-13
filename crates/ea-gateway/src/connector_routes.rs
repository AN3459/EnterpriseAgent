use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use dashmap::DashMap;
use ea_mcp::ConnectorUpdate;
use ea_mcp::builtins::outlook::{DevicePoll, poll_device_code_token, start_device_code_flow};
use ea_protocol::{
    AgentKind, AgentProfile, McpServerStatus, McpTransportSpec, OutlookAuthConfig, PrincipalRecord,
    default_graph_base_url, default_ms_login_base_url,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{GatewayState, routes_ext::resolve_caller_principal};

mod presets;
use presets::{McpPresetTemplate, presets};

#[derive(Default)]
pub(crate) struct ConnectorRequests {
    drafts: DashMap<String, ParsedDraft>,
    outlook: DashMap<(String, String), Arc<tokio::sync::Mutex<PendingOutlook>>>,
}

struct ParsedDraft {
    caller_id: String,
    expires: Instant,
    spec: McpTransportSpec,
}

struct PendingOutlook {
    id: String,
    expires: Instant,
    interval: Duration,
    next_poll: Instant,
    request: StartOutlook,
    device_code: String,
}

fn authenticated(state: &GatewayState, headers: &HeaderMap) -> Result<PrincipalRecord, StatusCode> {
    if !state.is_authorized(headers, None)
        || headers
            .get("x-ea-session-token")
            .and_then(|h| h.to_str().ok())
            .is_none_or(|token| token.trim().is_empty())
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    resolve_caller_principal(state, headers).map_err(|(status, _)| status)
}

pub fn can_configure_agent_connectors(agent: &AgentProfile, caller: &PrincipalRecord) -> bool {
    agent.can_manage_by(caller)
}

fn get_agent(
    state: &GatewayState,
    headers: &HeaderMap,
    id: &str,
    write: bool,
) -> Result<(AgentProfile, PrincipalRecord, bool), StatusCode> {
    let caller = authenticated(state, headers)?;
    let agent = state
        .agent_store
        .get(id)
        .map_err(internal)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if agent.kind==AgentKind::Personal && !state.config.read().enterprise.personal_connectors_enabled{return Err(StatusCode::FORBIDDEN)}
    let configure = can_configure_agent_connectors(&agent, &caller);
    if !configure && (write || !agent.is_visible_to_principal(&caller)) {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok((agent, caller, configure))
}

fn internal(_: impl std::fmt::Display) -> StatusCode {
    StatusCode::INTERNAL_SERVER_ERROR
}

fn bad_request(_: impl std::fmt::Display) -> StatusCode {
    StatusCode::BAD_REQUEST
}

fn redacted(mut status: McpServerStatus) -> McpServerStatus {
    status.server = status.server.redacted();
    status
}

#[derive(Serialize)]
pub struct AgentConnectorsResponse {
    can_configure: bool,
    connectors: Vec<Value>,
}

pub async fn list_agent_connectors(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<AgentConnectorsResponse>, StatusCode> {
    let (_, _, can_configure) = get_agent(&state, &headers, &id, false)?;
    let statuses = state
        .mcp_hub
        .list_statuses_for_scope(Some(&id))
        .map_err(internal)?;
    let connectors = statuses.into_iter().filter_map(|status| {
        if can_configure {
            let mut data = serde_json::to_value(redacted(status.clone())).ok()?;
            data["tool_count"] = json!(status.tools.len());
            data["kind"] = json!(status.server.spec.kind());
            Some(data)
        } else if status.connected && status.server.enabled {
            Some(json!({
                "server": {
                    "id": status.server.id, "name": status.server.name, "enabled": true,
                    "preset_id": status.server.preset_id, "account_identity": status.server.account_identity,
                },
                "connected": true, "kind": status.server.spec.kind(), "tool_count": status.tools.len(),
            }))
        } else {
            None
        }
    }).collect();
    Ok(Json(AgentConnectorsResponse {
        can_configure,
        connectors,
    }))
}

#[derive(Deserialize)]
pub struct UpsertConnector {
    id: Option<String>,
    name: String,
    #[serde(default = "enabled_default")]
    enabled: bool,
    preset_id: Option<String>,
    draft_id: Option<String>,
    spec: McpTransportSpec,
}

fn enabled_default() -> bool {
    true
}

pub async fn upsert_agent_connector(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(mut body): Json<UpsertConnector>,
) -> Result<Json<McpServerStatus>, StatusCode> {
    let (agent, caller, _) = get_agent(&state, &headers, &id, true)?;
    if let Some(draft_id) = body.draft_id {
        let draft = state
            .connector_requests
            .drafts
            .get(&draft_id)
            .filter(|draft| draft.caller_id == caller.id && draft.expires > Instant::now())
            .ok_or(StatusCode::BAD_REQUEST)?;
        if !body.spec.restore_masked_secrets(Some(&draft.spec)) {
            return Err(StatusCode::BAD_REQUEST);
        }
    }
    let expected_email = if agent.kind == AgentKind::Personal {
        if matches!(
            &body.spec,
            McpTransportSpec::BuiltinOutlook {
                pub_auth: OutlookAuthConfig::ClientCredentials { .. },
                ..
            }
        ) {
            return Err(StatusCode::FORBIDDEN);
        }
        Some(caller.email)
    } else {
        None
    };
    let status = state
        .mcp_hub
        .upsert_scoped(
            Some(&id),
            ConnectorUpdate {
                id: body.id,
                name: body.name,
                enabled: body.enabled,
                preset_id: body.preset_id,
                spec: body.spec,
                expected_email,
            },
        )
        .await
        .map_err(bad_request)?;
    notify(&state, &id);
    Ok(Json(redacted(status)))
}

pub async fn delete_agent_connector(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Path((id, cid)): Path<(String, String)>,
) -> Result<Json<Value>, StatusCode> {
    get_agent(&state, &headers, &id, true)?;
    let deleted = state
        .mcp_hub
        .remove_scoped(Some(&id), &cid)
        .await
        .map_err(internal)?;
    if !deleted {
        return Err(StatusCode::NOT_FOUND);
    }
    notify(&state, &id);
    Ok(Json(json!({"deleted": true})))
}

pub async fn test_agent_connector(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Path((id, cid)): Path<(String, String)>,
) -> Result<Json<Value>, StatusCode> {
    get_agent(&state, &headers, &id, true)?;
    let start = Instant::now();
    let status = state
        .mcp_hub
        .refresh_scoped(Some(&id), &cid)
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    notify(&state, &id);
    Ok(Json(
        json!({"status": redacted(status), "latency_ms": start.elapsed().as_millis() as u64}),
    ))
}

fn notify(state: &GatewayState, id: &str) {
    state.notify_agent_state_changed(id, &["connectors", "integrations", "soulProfile"]);
}

#[derive(Deserialize)]
pub struct StartOutlook {
    #[serde(default = "default_tenant")]
    tenant_id: String,
    client_id: String,
    #[serde(default = "default_ms_login_base_url")]
    authority_base_url: String,
    #[serde(default = "default_graph_base_url")]
    graph_base_url: String,
    #[serde(default = "enabled_default")]
    require_write_approval: bool,
}

fn default_tenant() -> String {
    "common".to_owned()
}

pub async fn start_outlook_device_code(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<StartOutlook>,
) -> Result<Json<Value>, StatusCode> {
    let (_, caller, _) = get_agent(&state, &headers, &id, true)?;
    let response =
        start_device_code_flow(&body.authority_base_url, &body.tenant_id, &body.client_id)
            .await
            .map_err(bad_request)?;
    let verification = reqwest::Url::parse(&response.verification_uri).map_err(bad_request)?;
    if !matches!(verification.scheme(), "http" | "https")
        || verification.host_str().is_none()
        || !verification.username().is_empty()
        || verification.password().is_some()
    {
        return Err(StatusCode::BAD_GATEWAY);
    }
    let challenge_id = Uuid::new_v4().simple().to_string();
    let now = Instant::now();
    let interval = Duration::from_secs(response.interval.clamp(1, 60));
    let expires_in = response.expires_in.min(1800);
    state
        .connector_requests
        .outlook
        .retain(|_, flow| flow.try_lock().map_or(true, |flow| flow.expires > now));
    state.connector_requests.outlook.insert(
        (caller.id, id),
        Arc::new(tokio::sync::Mutex::new(PendingOutlook {
            id: challenge_id.clone(),
            expires: now + Duration::from_secs(expires_in),
            interval,
            next_poll: now + interval,
            request: body,
            device_code: response.device_code,
        })),
    );
    Ok(Json(json!({
        "challenge_id": challenge_id, "user_code": response.user_code, "verification_uri": verification,
        "interval": interval.as_secs(), "expires_in": expires_in,
    })))
}

#[derive(Deserialize)]
pub struct PollOutlook {
    challenge_id: String,
}

pub async fn poll_outlook_device_code(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<PollOutlook>,
) -> Result<Json<Value>, StatusCode> {
    let (agent, caller, _) = get_agent(&state, &headers, &id, true)?;
    let key = (caller.id, id.clone());
    let pending = state
        .connector_requests
        .outlook
        .get(&key)
        .map(|flow| flow.clone())
        .ok_or(StatusCode::NOT_FOUND)?;
    let mut flow = pending.lock().await;
    let now = Instant::now();
    if flow.id != body.challenge_id {
        return Err(StatusCode::NOT_FOUND);
    }
    if flow.expires <= now {
        return Ok(Json(json!({"state": "expired"})));
    }
    if flow.next_poll > now {
        return Ok(Json(
            json!({"state": "pending", "interval": flow.interval.as_secs()}),
        ));
    }
    flow.next_poll = now + flow.interval;
    match poll_device_code_token(
        &flow.request.authority_base_url,
        &flow.request.tenant_id,
        &flow.request.client_id,
        &flow.device_code,
    )
    .await
    .map_err(bad_request)?
    {
        DevicePoll::Pending => Ok(Json(
            json!({"state": "pending", "interval": flow.interval.as_secs()}),
        )),
        DevicePoll::SlowDown => {
            flow.interval += Duration::from_secs(5);
            flow.next_poll = Instant::now() + flow.interval;
            Ok(Json(
                json!({"state": "pending", "interval": flow.interval.as_secs()}),
            ))
        }
        DevicePoll::Expired => Ok(Json(json!({"state": "expired"}))),
        DevicePoll::Denied => Ok(Json(json!({"state": "denied"}))),
        DevicePoll::Authorized(pub_auth) => {
            if !state
                .connector_requests
                .outlook
                .get(&key)
                .is_some_and(|active| Arc::ptr_eq(active.value(), &pending))
            {
                return Err(StatusCode::CONFLICT);
            }
            flow.expires = Instant::now();
            let request = &flow.request;
            let status = state
                .mcp_hub
                .upsert_authorized_outlook(
                    &id,
                    ConnectorUpdate {
                        id: None,
                        name: "outlook".into(),
                        preset_id: Some("outlook".into()),
                        enabled: true,
                        expected_email: (agent.kind == AgentKind::Personal).then_some(caller.email),
                        spec: McpTransportSpec::BuiltinOutlook {
                            graph_base_url: request.graph_base_url.clone(),
                            authority_base_url: request.authority_base_url.clone(),
                            account_email: String::new(),
                            account_display_name: String::new(),
                            pub_auth,
                            require_write_approval: request.require_write_approval,
                        },
                    },
                )
                .await
                .map_err(bad_request)?;
            notify(&state, &id);
            Ok(Json(
                json!({"state": "authorized", "status": redacted(status)}),
            ))
        }
    }
}

pub async fn list_mcp_presets(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<McpPresetTemplate>>, StatusCode> {
    authenticated(&state, &headers)?;
    Ok(Json(presets()))
}

pub async fn check_mcp_runtimes(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<Value>>, StatusCode> {
    authenticated(&state, &headers)?;
    let results = futures::future::join_all(["node", "npx", "uvx", "python3", "docker"].map(
        |name| async move {
            #[cfg(windows)]
            let executable = if name == "npx" { "npx.cmd" } else { name };
            #[cfg(not(windows))]
            let executable = name;
            let mut command = tokio::process::Command::new(executable);
            command
                .arg("--version")
                .kill_on_drop(true)
                .stdin(std::process::Stdio::null());
            let version = tokio::time::timeout(Duration::from_secs(3), command.output())
                .await
                .ok()
                .and_then(Result::ok)
                .filter(|output| output.status.success())
                .and_then(|output| {
                    let bytes = if output.stdout.is_empty() {
                        output.stderr
                    } else {
                        output.stdout
                    };
                    String::from_utf8_lossy(&bytes)
                        .lines()
                        .next()
                        .map(|line| line.chars().take(100).collect::<String>())
                });
            json!({"name": name, "available": version.is_some(), "version": version})
        },
    ))
    .await;
    Ok(Json(results))
}

#[derive(Deserialize)]
pub struct Snippet {
    snippet: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SnippetServer {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
}

fn snippet_server(name: &str, source: SnippetServer) -> anyhow::Result<(String, McpTransportSpec)> {
    let (fallback, spec) = match source {
        SnippetServer::Stdio { command, args, env } => {
            anyhow::ensure!(!command.trim().is_empty(), "MCP command is required");
            let fallback = std::path::Path::new(&command)
                .file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("stdio")
                .to_owned();
            (fallback, McpTransportSpec::Stdio { command, args, env })
        }
        SnippetServer::Http { url, headers } => {
            let parsed = reqwest::Url::parse(&url)?;
            anyhow::ensure!(
                matches!(parsed.scheme(), "http" | "https")
                    && parsed.username().is_empty()
                    && parsed.password().is_none()
                    && parsed.fragment().is_none(),
                "Invalid MCP URL"
            );
            (
                parsed.host_str().unwrap_or("http").to_owned(),
                McpTransportSpec::Http { url, headers },
            )
        }
    };
    Ok((
        ea_mcp::tool_name::sanitize_segment(
            if name.trim().is_empty() {
                &fallback
            } else {
                name
            },
            true,
            "mcp",
        ),
        spec,
    ))
}

fn parse_snippet(input: &str) -> anyhow::Result<Vec<(String, McpTransportSpec)>> {
    let input = input.trim();
    anyhow::ensure!(
        !input.is_empty() && input.len() <= 64 * 1024,
        "Invalid snippet length"
    );
    // Accept fenced blocks commonly copied from setup documentation.
    let input = if input.starts_with("```") && input.ends_with("```") {
        input
            .split_once('\n')
            .and_then(|(_, body)| body.strip_suffix("```"))
            .unwrap_or(input)
            .trim()
    } else {
        input
    };
    if input.starts_with('{') {
        let data: Value = serde_json::from_str(input)?;
        if let Some(servers) = data.get("mcpServers") {
            let servers = servers
                .as_object()
                .ok_or_else(|| anyhow::anyhow!("Invalid mcpServers config"))?;
            anyhow::ensure!(
                !servers.is_empty() && servers.len() <= 32,
                "Invalid MCP server count"
            );
            return servers
                .iter()
                .map(|(name, raw)| snippet_server(name, serde_json::from_value(raw.clone())?))
                .collect();
        }
        let name = data["name"].as_str().unwrap_or_default().to_owned();
        return Ok(vec![snippet_server(&name, serde_json::from_value(data)?)?]);
    }
    if input.starts_with("https://") || input.starts_with("http://") {
        return Ok(vec![snippet_server(
            "",
            SnippetServer::Http {
                url: input.into(),
                headers: BTreeMap::new(),
            },
        )?]);
    }
    let mut args = shell_words::split(input)?.into_iter();
    let command = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("MCP command is required"))?;
    let fallback = if matches!(command.as_str(), "npx" | "uvx" | "docker") {
        let rest = args.as_slice();
        rest.iter()
            .find(|a| !a.starts_with('-'))
            .map(|pkg| pkg.rsplit('/').next().unwrap_or(pkg))
            .unwrap_or_default()
    } else {
        ""
    }
    .to_owned();
    Ok(vec![snippet_server(
        &fallback,
        SnippetServer::Stdio {
            command,
            args: args.collect(),
            env: BTreeMap::new(),
        },
    )?])
}

pub async fn parse_mcp_snippet(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(body): Json<Snippet>,
) -> Result<Json<Value>, StatusCode> {
    let caller = authenticated(&state, &headers)?;
    let parsed = parse_snippet(&body.snippet).map_err(bad_request)?;
    let now = Instant::now();
    state
        .connector_requests
        .drafts
        .retain(|_, draft| draft.expires > now);
    if state
        .connector_requests
        .drafts
        .iter()
        .filter(|draft| draft.caller_id == caller.id)
        .count()
        > 128
    {
        return Err(StatusCode::TOO_MANY_REQUESTS);
    }
    let servers: Vec<_> = parsed.into_iter().map(|(name, spec)| {
        let sensitive_fields = spec.sensitive_field_names();
        let data = spec.redact_secrets();
        let draft_id = if sensitive_fields.is_empty() {
            None
        } else {
            let id = Uuid::new_v4().simple().to_string();
            state.connector_requests.drafts.insert(id.clone(), ParsedDraft {
                caller_id: caller.id.clone(), spec, expires: now + Duration::from_secs(900),
            });
            Some(id)
        };
        json!({"name": name, "spec": data, "sensitive_fields": sensitive_fields, "draft_id": draft_id})
    }).collect();
    Ok(Json(json!({"servers": servers})))
}
