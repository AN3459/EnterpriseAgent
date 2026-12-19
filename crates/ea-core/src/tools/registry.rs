//! Unified tool registry, lenient argument coercion, `ToolSearchIndex`,
//! `LocalTransport` / `CompoundResolver` dispatch, and MCP result adapter built
//! on `xai-tool-runtime`, `xai-tool-types`, `xai-computer-hub-core`, and
//! `xai-computer-hub-mcp-adapter`.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use dashmap::DashMap;
use ea_llm::ToolCallSpec;
use ea_mcp::McpHub;
use ea_protocol::McpInheritance;
use serde_json::{Value, json};
use xai_computer_hub_core::registry::ServerRecord;
use xai_computer_hub_core::{
    CompoundResolver, ConnectionCleanupReport, LocalTransport, ResolvedTool, SessionCleanupReport,
    ToolHandle, ToolRegistry, ToolSessionBindOutcome, ToolSessionUnbindOutcome,
};
use xai_computer_hub_mcp_adapter::{McpCallResult, McpContent, translate_mcp_result};
use xai_tool_protocol::{
    ConnectionId, RegistrationOutcome, ServerId, SessionId, ToolCapabilities, ToolDefinitionMode,
    ToolId, ToolRegistration, ToolServerRegistration, TransportKind, UserId,
};
use xai_tool_runtime::{
    ContentBlock, ListToolsContext, SearchSnapshot, ServerSummary, ToolCallContext, ToolDyn,
    ToolIndex, ToolSearchIndex, ToolSearchResult, ToolStream, TypedToolOutput,
    extract_content_blocks, terminal_only,
};
use xai_tool_types::ToolDescription;
use xai_tool_types::serde_lenient::{
    lenient_bool_from_json, parse_lenient_i64_value, parse_lenient_u64_value,
};

use super::{ToolExecEnv, execute_tool_dispatch};

/// Normalizes common numeric and boolean tool arguments using
/// `xai_tool_types::serde_lenient` so LLM string/number coercions (e.g.
/// `"start_line": "10"`, `"offline_only": "true"`, `"append_newline": 1`)
/// succeed consistently across all tools.
pub fn normalize_lenient_args(tool_name: &str, args: &Value) -> Value {
    let Some(obj) = args.as_object() else {
        return args.clone();
    };
    let mut normalized = obj.clone();

    let u64_keys: &[&str] = match tool_name {
        "task_state" => &["revision", "offset"],
        "read_file" | "shared_read" => &["start_line", "end_line"],
        "web_fetch" => &["max_chars"],
        "schedule_routine" => &["interval_seconds", "delay_seconds"],
        "search_tool" | "bot_get_agent_transcript_tail" | "bot_thread_read" => &["limit"],
        "pty_exec_or_open" => &["cols", "rows"],
        "pty_snapshot" => &["max_lines"],
        "bot_send_prompt" | "bot_await_turn" => &["timeout_ms"],
        "office_render_preview" => &["dpi"],
        _ => &[],
    };
    for &key in u64_keys {
        if let Some(raw) = normalized.get(key)
            && !raw.is_u64()
            && let Ok(parsed) = parse_lenient_u64_value(raw)
        {
            normalized.insert(key.to_string(), json!(parsed));
        }
    }

    let i64_keys: &[&str] = match tool_name {
        "memory_save" => &["learned_at_ms"],
        "shared_publish" => &["expected_version"],
        "shared_read" => &["version"],
        "bot_thread_read" => &["after_seq"],
        _ => &[],
    };
    for &key in i64_keys {
        if let Some(raw) = normalized.get(key)
            && !raw.is_i64()
            && let Ok(parsed) = parse_lenient_i64_value(raw)
        {
            normalized.insert(key.to_string(), json!(parsed));
        }
    }

    let bool_keys: &[&str] = match tool_name {
        "scan_oss_vulnerabilities" => &["offline_only"],
        "schedule_routine" => &["notify_on_complete"],
        "pty_send_input" => &["use_key_notation", "append_newline"],
        _ => &[],
    };
    for &key in bool_keys {
        if let Some(raw) = normalized.get(key)
            && !raw.is_boolean()
            && let Some(parsed) = lenient_bool_from_json(raw)
        {
            normalized.insert(key.to_string(), Value::Bool(parsed));
        }
    }

    Value::Object(normalized)
}

/// Translates a raw MCP text payload through `xai-computer-hub-mcp-adapter` so
/// MCP outputs share the canonical adapter translation pipeline.
pub fn translate_mcp_text_output(_tool_name: &str, text: String) -> String {
    let result = McpCallResult {
        content: vec![McpContent::Text { text: text.clone() }],
        is_error: false,
        meta: serde_json::Map::new(),
    };
    match translate_mcp_result(result) {
        Ok(val) => {
            let blocks = extract_content_blocks(&val);
            let joined: Vec<String> = blocks
                .into_iter()
                .filter_map(|b| match b {
                    ContentBlock::Text { text } => Some(text),
                    _ => None,
                })
                .collect();
            if !joined.is_empty() {
                joined.join("\n")
            } else {
                val.as_str()
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| val.to_string())
            }
        }
        Err(_) => text,
    }
}

/// `xai-tool-runtime::ToolSearchIndex` backed by EnterpriseAgent's multi-tenant
/// `McpHub` and scoped by `(agent_id, McpInheritance)`.
pub struct EaMcpToolSearchIndex {
    hub: Arc<McpHub>,
    agent_id: Option<String>,
    inheritance: McpInheritance,
}

impl EaMcpToolSearchIndex {
    pub fn new(hub: Arc<McpHub>, agent_id: Option<String>, inheritance: McpInheritance) -> Self {
        Self {
            hub,
            agent_id,
            inheritance,
        }
    }
}

impl ToolSearchIndex for EaMcpToolSearchIndex {
    fn search_snapshot(&self, query: &str, limit: usize) -> SearchSnapshot {
        let all_visible = self.hub.search_tools_for_agent(
            "",
            self.agent_id.as_deref(),
            &self.inheritance,
            usize::MAX,
        );
        let total_indexed = all_visible.len();
        let hits = self.hub.search_tools_for_agent(
            query,
            self.agent_id.as_deref(),
            &self.inheritance,
            limit,
        );
        let results: Vec<ToolSearchResult> = hits
            .into_iter()
            .map(|m| {
                let parameters = m
                    .input_schema
                    .get("properties")
                    .and_then(|p| p.as_object())
                    .map(|map| map.keys().cloned().collect())
                    .unwrap_or_default();
                ToolSearchResult {
                    tool_name: m.tool_name,
                    server_name: m.server_name,
                    description: m.description,
                    score: m.score as f32,
                    parameters,
                    input_schema: m.input_schema,
                }
            })
            .collect();
        let total_hidden_tools = total_indexed.saturating_sub(results.len());
        SearchSnapshot {
            results,
            total_hidden_tools,
            is_ready: true,
        }
    }

    fn list_server_summaries(&self) -> Vec<ServerSummary> {
        let all_visible = self.hub.search_tools_for_agent(
            "",
            self.agent_id.as_deref(),
            &self.inheritance,
            usize::MAX,
        );
        let mut by_server: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for item in all_visible {
            by_server
                .entry(item.server_name)
                .or_default()
                .push(item.raw_name);
        }
        by_server
            .into_iter()
            .map(|(name, mut tool_names)| {
                tool_names.sort();
                tool_names.dedup();
                ServerSummary {
                    name,
                    description: None,
                    tool_names,
                }
            })
            .collect()
    }
}

/// `ToolDyn` and `ToolHandle` adapter wrapping an EnterpriseAgent built-in tool
/// so it can be resolved and invoked through `xai-computer-hub-core::LocalTransport`.
pub struct EaToolAdapter {
    tool_id: ToolId,
    description: ToolDescription,
    env: Arc<ToolExecEnv>,
}

impl std::fmt::Debug for EaToolAdapter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EaToolAdapter")
            .field("tool_id", &self.tool_id)
            .finish()
    }
}

impl EaToolAdapter {
    pub fn new(tool_name: &str, description: &str, env: Arc<ToolExecEnv>) -> Option<Self> {
        let tool_id = ToolId::new(tool_name).ok()?;
        let desc = ToolDescription::new(tool_name, description);
        Some(Self {
            tool_id,
            description: desc,
            env,
        })
    }

    async fn run_erased(&self, args: Value) -> ToolStream<TypedToolOutput> {
        let call = ToolCallSpec {
            id: format!("hub_{}", uuid::Uuid::new_v4()),
            name: self.tool_id.as_str().to_string(),
            arguments: args.to_string(),
        };
        let normalized = normalize_lenient_args(&call.name, &args);
        let (output, modified_files) = execute_tool_dispatch(&self.env, &call, &normalized).await;
        let payload = json!({
            "output": output,
            "modified_files": modified_files,
        });
        terminal_only(Ok(TypedToolOutput::from_value(
            self.tool_id.clone(),
            payload,
        )))
    }
}

#[async_trait]
impl ToolDyn for EaToolAdapter {
    fn id(&self) -> ToolId {
        self.tool_id.clone()
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        self.description.clone()
    }

    async fn execute(&self, _ctx: ToolCallContext, args: Value) -> ToolStream<TypedToolOutput> {
        self.run_erased(args).await
    }
}

#[async_trait]
impl ToolHandle for EaToolAdapter {
    fn id(&self) -> ToolId {
        self.tool_id.clone()
    }

    fn description(&self, _ctx: &ListToolsContext) -> ToolDescription {
        self.description.clone()
    }

    fn capabilities(&self) -> ToolCapabilities {
        ToolCapabilities::default()
    }

    async fn execute(&self, _ctx: ToolCallContext, args: Value) -> ToolStream<TypedToolOutput> {
        self.run_erased(args).await
    }
}

/// In-process `ToolRegistry` plane backing `CompoundResolver` + `LocalTransport`
/// for EnterpriseAgent's built-in tool catalog.
#[derive(Debug)]
pub struct EaLocalToolRegistry {
    entries: DashMap<String, (Arc<dyn ToolHandle>, ToolRegistration)>,
    search_index: Option<ToolIndex>,
}

impl EaLocalToolRegistry {
    pub fn from_env(env: Arc<ToolExecEnv>) -> Self {
        let entries = DashMap::new();
        let user_id = UserId::new(env.caller_id.as_deref().unwrap_or("local_user"))
            .unwrap_or_else(|_| UserId::new("local_user").expect("valid static user id"));
        let session_id = SessionId::new(&env.session_id)
            .unwrap_or_else(|_| SessionId::new("local_session").expect("valid static session id"));

        for def in crate::context::static_tool_definitions() {
            if let Some(adapter) = EaToolAdapter::new(&def.name, &def.description, env.clone()) {
                let tool_id = ToolHandle::id(&adapter);
                let reg = ToolRegistration {
                    tool_id: tool_id.clone(),
                    sessions: Some(vec![session_id.clone()]),
                    user_id: user_id.clone(),
                    server_id: None,
                    description: ToolHandle::description(&adapter, &ListToolsContext::default()),
                    input_schema: Some(def.parameters),
                    capabilities: Some(ToolCapabilities::default()),
                    notification_schemas: None,
                    transport_kind: TransportKind::Local,
                    if_match_generation: None,
                    metadata: None,
                };
                entries.insert(def.name, (Arc::new(adapter) as Arc<dyn ToolHandle>, reg));
            }
        }

        let search_index = env.mcp_hub.as_ref().map(|hub| {
            ToolIndex(Arc::new(EaMcpToolSearchIndex::new(
                hub.clone(),
                env.agent_id.clone(),
                env.mcp_inheritance.clone(),
            )))
        });

        Self {
            entries,
            search_index,
        }
    }
}

#[async_trait]
impl ToolRegistry for EaLocalToolRegistry {
    async fn register_tool(
        &self,
        _connection_id: ConnectionId,
        reg: ToolRegistration,
    ) -> RegistrationOutcome {
        RegistrationOutcome::Registered {
            tool_id: reg.tool_id,
            generation: 1,
        }
    }

    async fn register_server(
        &self,
        _connection_id: ConnectionId,
        reg: ToolServerRegistration,
    ) -> Vec<RegistrationOutcome> {
        reg.tools
            .into_iter()
            .map(|tool| RegistrationOutcome::Registered {
                tool_id: tool
                    .derive_tool_id()
                    .unwrap_or_else(|_| ToolId::new("unknown").expect("valid static tool id")),
                generation: 1,
            })
            .collect()
    }

    async fn unregister_tool(&self, _connection_id: &ConnectionId, tool: &ToolId) -> bool {
        self.entries.remove(tool.as_str()).is_some()
    }

    async fn unregister_server(&self, _connection_id: &ConnectionId, _server: &ServerId) -> usize {
        0
    }

    async fn bind_tool_session(
        &self,
        _connection_id: &ConnectionId,
        tool: &ToolId,
        _session_id: &SessionId,
    ) -> ToolSessionBindOutcome {
        if self.entries.contains_key(tool.as_str()) {
            ToolSessionBindOutcome::Bound
        } else {
            ToolSessionBindOutcome::UnknownTool
        }
    }

    async fn unbind_tool_session(
        &self,
        _connection_id: &ConnectionId,
        tool: &ToolId,
        _session_id: &SessionId,
    ) -> ToolSessionUnbindOutcome {
        if self.entries.contains_key(tool.as_str()) {
            ToolSessionUnbindOutcome::Unbound
        } else {
            ToolSessionUnbindOutcome::UnknownTool
        }
    }

    async fn drop_connection(&self, _connection_id: &ConnectionId) -> ConnectionCleanupReport {
        ConnectionCleanupReport::default()
    }

    fn find_tool(&self, _session: &SessionId, tool: &ToolId) -> Option<ResolvedTool> {
        self.entries.get(tool.as_str()).map(|entry| ResolvedTool::Local {
            tool: entry.value().0.clone(),
            registration: entry.value().1.clone(),
        })
    }

    fn list_tools(&self, _session: &SessionId, _mode: &ToolDefinitionMode) -> Vec<ToolDescription> {
        self.entries
            .iter()
            .map(|entry| entry.value().1.description.clone())
            .collect()
    }

    fn list_servers(&self, _session: &SessionId) -> Vec<ServerSummary> {
        self.search_index
            .as_ref()
            .map(|idx| idx.0.list_server_summaries())
            .unwrap_or_default()
    }

    fn search(&self, _session: &SessionId, query: &str, limit: usize) -> SearchSnapshot {
        if let Some(idx) = &self.search_index {
            idx.0.search_snapshot(query, limit)
        } else {
            SearchSnapshot {
                results: Vec::new(),
                total_hidden_tools: 0,
                is_ready: true,
            }
        }
    }

    async fn unregister_session(&self, _session: &SessionId) -> SessionCleanupReport {
        SessionCleanupReport::default()
    }

    fn tool_sessions(&self, _connection_id: &ConnectionId, tool: &ToolId) -> HashSet<SessionId> {
        self.entries
            .get(tool.as_str())
            .and_then(|e| e.value().1.sessions.clone())
            .map(|s| s.into_iter().collect())
            .unwrap_or_default()
    }

    fn list_servers_for_user(&self, _user_id: &UserId) -> Vec<ServerRecord> {
        Vec::new()
    }

    fn get_server_record(&self, _connection_id: &ConnectionId) -> Option<ServerRecord> {
        None
    }
}

/// Builds a session-bound `xai_computer_hub_core::LocalTransport` wired to
/// EnterpriseAgent's local `ToolRegistry` via `CompoundResolver`.
pub fn build_local_tool_transport(env: Arc<ToolExecEnv>) -> LocalTransport {
    let user_id = UserId::new(env.caller_id.as_deref().unwrap_or("local_user"))
        .unwrap_or_else(|_| UserId::new("local_user").expect("valid static user id"));
    let session_id = SessionId::new(&env.session_id)
        .unwrap_or_else(|_| SessionId::new("local_session").expect("valid static session id"));
    let registry = Arc::new(EaLocalToolRegistry::from_env(env));
    let resolver = Arc::new(CompoundResolver::local_only(registry));
    LocalTransport::new(resolver, user_id, session_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use xai_computer_hub_core::Transport;
    use xai_tool_runtime::ToolStreamItem;

    #[test]
    fn lenient_arg_normalization_coerces_strings_and_numbers() {
        let raw = json!({
            "path": "README.md",
            "start_line": "12",
            "end_line": "48"
        });
        let norm = normalize_lenient_args("read_file", &raw);
        assert_eq!(norm["start_line"].as_u64(), Some(12));
        assert_eq!(norm["end_line"].as_u64(), Some(48));

        let pty_raw = json!({
            "pty_id": "term_1",
            "input": "ls",
            "use_key_notation": "false",
            "append_newline": 1
        });
        let pty_norm = normalize_lenient_args("pty_send_input", &pty_raw);
        assert_eq!(pty_norm["use_key_notation"].as_bool(), Some(false));
        assert_eq!(pty_norm["append_newline"].as_bool(), Some(true));

        let mem_raw = json!({
            "key": "k",
            "content": "v",
            "learned_at_ms": "1735689600000"
        });
        let mem_norm = normalize_lenient_args("memory_save", &mem_raw);
        assert_eq!(mem_norm["learned_at_ms"].as_i64(), Some(1_735_689_600_000));
    }

    #[test]
    fn mcp_adapter_translation_roundtrips_text_result() {
        let translated = translate_mcp_text_output("crm__get_ticket", "ticket #42 open".into());
        assert_eq!(translated, "ticket #42 open");
    }

    #[tokio::test]
    async fn local_transport_dispatches_builtin_tool_via_compound_resolver() {
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(ws.path().join("hello.txt"), "line1\nline2\nline3\n").unwrap();

        let env = Arc::new(super::super::tests::make_test_env(
            data.path(),
            ws.path(),
            None,
            McpInheritance::None,
        ));
        let transport = build_local_tool_transport(env);
        let principal = transport.authorize().await.unwrap();
        assert_eq!(principal.user_id.as_str(), "usr_alice");

        let mut stream = transport
            .call(
                ToolId::new("read_file").unwrap(),
                json!({ "path": "hello.txt", "start_line": "2", "end_line": "2" }),
                ToolCallContext::default(),
            )
            .await;

        let mut terminal_val = None;
        while let Some(item) = stream.next().await {
            if let ToolStreamItem::Terminal(Ok(out)) = item {
                terminal_val = Some(out.value);
            }
        }
        let val = terminal_val.expect("expected terminal output from LocalTransport");
        assert!(
            val["output"].as_str().unwrap_or("").contains("line2"),
            "unexpected output: {val}"
        );
    }

    #[tokio::test]
    async fn tool_search_index_respects_mcp_inheritance_and_summaries() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("echo_mcp.mjs");
        std::fs::write(
            &script,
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
      jsonrpc: '2.0', id: msg.id,
      result: { tools: [{ name: 'lookup_invoice', description: 'Lookup invoice by ID', inputSchema: { type: 'object', properties: { invoice_id: { type: 'string' } } } }] }
    }) + '\n');
  }
});
"#,
        )
        .unwrap();

        let hub = Arc::new(McpHub::open(&dir.path().join("mcp.db")).unwrap());
        hub.upsert_and_connect(
            None,
            "erp".into(),
            true,
            ea_protocol::McpTransportSpec::Stdio {
                command: "node".into(),
                args: vec![script.to_string_lossy().to_string()],
                env: BTreeMap::new(),
            },
        )
        .await
        .unwrap();

        let allowed = EaMcpToolSearchIndex::new(hub.clone(), Some("agt_1".into()), McpInheritance::All);
        let snap = allowed.search_snapshot("invoice", 5);
        assert!(snap.is_ready);
        assert_eq!(snap.results.len(), 1);
        assert_eq!(snap.results[0].tool_name, "erp__lookup_invoice");
        assert_eq!(snap.results[0].parameters, vec!["invoice_id".to_string()]);
        let servers = allowed.list_server_summaries();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, "erp");

        let denied = EaMcpToolSearchIndex::new(hub, Some("agt_1".into()), McpInheritance::None);
        assert!(denied.search_snapshot("invoice", 5).results.is_empty());
        assert!(denied.list_server_summaries().is_empty());
    }
}
