use std::path::Path;

use ea_llm::ToolCallSpec;
use ea_protocol::{AgentMode, DecisionKind, EventMsg, McpInheritance, SecurityPreset};
use serde_json::{Value, json};
use xai_tool_runtime::ToolSearchIndex;

use super::registry::{EaMcpToolSearchIndex, translate_mcp_text_output};
use super::shell_pty::connector_approval;
use super::{MCP_OUTPUT_SPILL_BYTES, ToolExecEnv};

pub(crate) fn execute_search_tool(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let Some(hub) = &env.mcp_hub else {
        return ("[]".to_string(), false);
    };
    let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(10) as usize;

    // Exercise the canonical xai-tool-runtime `ToolSearchIndex` abstraction while keeping
    // the exact legacy JSON shape expected by existing tool prompts and tests.
    let index = EaMcpToolSearchIndex::new(
        hub.clone(),
        env.agent_id.clone(),
        env.mcp_inheritance.clone(),
    );
    let snapshot = index.search_snapshot(query, limit);
    if snapshot.results.is_empty() {
        return ("[]".to_string(), false);
    }
    let hits = hub.search_tools_for_agent(
        query,
        env.agent_id.as_deref(),
        &env.mcp_inheritance,
        limit,
    );
    (
        serde_json::to_string_pretty(&hits).unwrap_or_else(|_| "[]".to_string()),
        false,
    )
}

pub(crate) async fn execute_use_tool(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    let tool_name = args
        .get("tool_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if crate::context::requires_explicit_capability(tool_name) {
        return ("BLOCKED: computer tools cannot be called via MCP".into(),false)
    }
    if tool_name.is_empty() {
        return ("use_tool error: tool_name is required".to_string(), false);
    }

    let effective_args = if let Some(rel) = args
        .get("tool_input_file")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        match read_scoped_json_input(env, rel) {
            Ok(v) => v,
            Err(e) => return (format!("use_tool tool_input_file error: {e}"), false),
        }
    } else {
        args.get("arguments").cloned().unwrap_or_else(|| json!({}))
    };

    execute_mcp_route(env, call, tool_name, effective_args).await
}

pub(crate) async fn execute_mcp_route(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    tool_name: &str,
    args: Value,
) -> (String, bool) {
    let Some(hub) = &env.mcp_hub else {
        return ("MCP Hub unavailable.".to_string(), false);
    };
    if let Some(authz) = &env.tool_authz_check
        && let Err(reason) = authz("use_tool", &json!({ "tool_name": tool_name, "arguments": &args }))
    {
        return (format!("BLOCKED: {reason}"), false);
    }
    let scope = env.agent_id.as_deref();
    let Some(route) = hub.tool_policy_for_agent(tool_name, scope, &env.mcp_inheritance) else {
        let reason = if hub
            .tool_policy_for_agent(tool_name, None, &McpInheritance::All)
            .is_some()
        {
            "denied by this agent's McpInheritance policy"
        } else {
            "MCP tool not connected"
        };
        return (format!("{reason}: {tool_name}"), false);
    };
    if route.is_write_tool && env.mode == AgentMode::Plan {
        return (
            format!(
                "BLOCKED: Session is in read-only Plan Mode (`{tool_name}` is disabled)."
            ),
            false,
        );
    }
    if route.is_write_tool
        && (route.require_write_approval || env.policy.preset() == SecurityPreset::StrictAsk)
    {
        let identity = route.account_identity.as_deref().unwrap_or(tool_name);
        let target = ["subject", "title", "repo", "message_id"]
            .iter()
            .find_map(|key| args[*key].as_str())
            .map(|value| {
                value
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(150)
                    .collect::<String>()
            });
        let reply = connector_approval(&env.request_approval, tool_name, identity, target.as_deref());
        let approved = tokio::select! {
            decision = reply => matches!(decision, Ok(DecisionKind::ApproveOnce)),
            _ = env.cancel.cancelled() => false,
        };
        env.policy.log_human_decision(
            &env.session_id,
            "mcp",
            tool_name,
            if approved { "approve_once" } else { "deny" },
        );
        if !approved {
            return (
                format!(
                    "DENIED: External action `{tool_name}` requires approval for this call."
                ),
                false,
            );
        }
    }
    if env.cancel.is_cancelled() {
        return ("MCP call interrupted.".to_string(), false);
    }
    match hub
        .call_tool_checked(tool_name, args, scope, &env.mcp_inheritance, Some(&route))
        .await
    {
        Ok(text) => {
            let normalized = translate_mcp_text_output(tool_name, text);
            let final_text = spill_large_mcp_output(env, &call.id, tool_name, normalized);
            (env.emit)(EventMsg::ToolOutputDelta {
                call_id: call.id.clone(),
                stream: "stdout".to_string(),
                chunk: final_text.chars().take(1500).collect(),
                speaker: env.default_speaker.clone(),
            });
            (final_text, false)
        }
        Err(e) => (format!("use_tool `{tool_name}` error: {e}"), false),
    }
}

fn read_scoped_json_input(env: &ToolExecEnv, rel_path: &str) -> anyhow::Result<Value> {
    let p = Path::new(rel_path);
    if p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        anyhow::bail!(
            "tool_input_file must be a safe relative path inside workspace or session dir"
        );
    }
    let ws_candidate = env.workspace_cwd.join(p);
    let sess_candidate = env
        .data_dir
        .join("sessions")
        .join(&env.session_id)
        .join(p);
    let target = if ws_candidate.is_file() {
        ws_candidate
    } else if sess_candidate.is_file() {
        sess_candidate
    } else {
        anyhow::bail!("tool_input_file not found: {rel_path}");
    };
    let raw = std::fs::read_to_string(target)?;
    Ok(serde_json::from_str(&raw)?)
}

fn spill_large_mcp_output(
    env: &ToolExecEnv,
    call_id: &str,
    tool_name: &str,
    text: String,
) -> String {
    if text.len() <= MCP_OUTPUT_SPILL_BYTES {
        return text;
    }
    let mcp_dir = env
        .data_dir
        .join("sessions")
        .join(&env.session_id)
        .join("mcp");
    if std::fs::create_dir_all(&mcp_dir).is_ok() {
        let safe_id: String = call_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let file_path = mcp_dir.join(format!("{safe_id}.json"));
        let payload = json!({
            "tool_name": tool_name,
            "call_id": call_id,
            "byte_len": text.len(),
            "output": text,
        });
        if let Ok(serialized) = serde_json::to_string_pretty(&payload)
            && std::fs::write(&file_path, serialized).is_ok()
        {
            let preview: String = text.chars().take(1800).collect();
            return format!(
                "{preview}\n\n[MCP output exceeded 20KB ({} bytes) and was saved in full to {} — use `read_file` or inspect the file if needed.]",
                text.len(),
                file_path.display()
            );
        }
    }
    text.chars().take(MCP_OUTPUT_SPILL_BYTES).collect()
}
