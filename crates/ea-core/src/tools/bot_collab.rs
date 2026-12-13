use ea_llm::ToolCallSpec;
use serde_json::Value;

use crate::bot_router::{BotBusyPolicy, BotPromptMode, BotSendPromptRequest};

use super::ToolExecEnv;

pub(crate) async fn execute_bot_tool(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    let Some(router) = &env.bot_router else {
        return (
            "Cross-bot router is not attached in this standalone session.".to_string(),
            false,
        );
    };
    let caller_principal = env.caller_id.as_deref().unwrap_or("usr_alice");
    match call.name.as_str() {
        "bot_list_agents" => match router.list_agents(caller_principal).await {
            Ok(list) => (
                serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".to_string()),
                false,
            ),
            Err(e) => (e.to_tool_error_json(), false),
        },
        "bot_search_agents" => {
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            match router.search_agents(caller_principal, query).await {
                Ok(list) => (
                    serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        "bot_send_prompt" => {
            let target_agent = args
                .get("agent_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let prompt = args
                .get("prompt")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let mode = match args.get("mode").and_then(|v| v.as_str()) {
                Some("fire_and_forget") => BotPromptMode::FireAndForget,
                Some("async") => BotPromptMode::Async,
                Some("blocking") => BotPromptMode::Blocking,
                _ => BotPromptMode::FireAndForget,
            };
            let on_busy = match args.get("on_busy").and_then(|v| v.as_str()) {
                Some("supersede") => BotBusyPolicy::Supersede,
                Some("reject") => BotBusyPolicy::Reject,
                _ => BotBusyPolicy::Queue,
            };
            let paths = args
                .get("paths")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str())
                        .map(|path| {
                            ea_workspace::resolve_readable_path(
                                &env.workspace_cwd,
                                &env.extra_read_roots,
                                path,
                            )
                            .map(|resolved| resolved.to_string_lossy().into_owned())
                        })
                        .collect::<Result<Vec<_>, _>>()
                })
                .transpose();
            let paths = match paths {
                Ok(paths) => paths.unwrap_or_default(),
                Err(error) => {
                    return (
                        crate::bot_router::BotRouterError::AttachmentError(error.to_string())
                            .to_tool_error_json(),
                        false,
                    );
                }
            };
            let timeout_secs = args
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .map(|ms| (ms / 1000).max(5))
                .unwrap_or(120);
            let room_session_id = args
                .get("room_session_id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            let req = BotSendPromptRequest {
                sender_session_id: env.session_id.clone(),
                sender_agent_id: env.agent_id.clone(),
                sender_attempt_id: env.turn_id.clone(),
                caller_principal_id: caller_principal.to_string(),
                sender_workspace_cwd: env.workspace_cwd.clone(),
                target_agent,
                prompt,
                mode,
                on_busy,
                paths,
                timeout_secs,
                room_session_id,
                root_run_id: ea_llm::Run::current().map(|r| r.context.root_run_id.to_string()),
                parent_step_key: args
                    .get("step_key")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned),
                audience_scope: None,
                expected_job_code: args
                    .get("expected_job_code")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned),
            };
            match router.send_prompt(req).await {
                Ok(res) => (
                    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        "bot_await_turn" => {
            let delivery_id = args
                .get("delivery_id")
                .and_then(|v| v.as_str())
                .or_else(|| {
                    args.get("handle")
                        .and_then(|h| h.get("delivery_id"))
                        .and_then(|v| v.as_str())
                })
                .unwrap_or("");
            let timeout_secs = args
                .get("timeout_ms")
                .and_then(|v| v.as_u64())
                .map(|ms| (ms / 1000).max(1))
                .unwrap_or(120);
            let caller_agent = env.agent_id.as_deref().unwrap_or(&env.session_id);
            match router.await_turn(caller_agent, delivery_id, timeout_secs).await {
                Ok(res) => (
                    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        "bot_get_agent_transcript_tail" => {
            let target = args.get("agent_id").and_then(|v| v.as_str()).unwrap_or("");
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20) as usize;
            match router
                .get_transcript_tail(caller_principal, target, limit)
                .await
            {
                Ok(entries) => (
                    serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        "bot_transcript_offbox" => {
            let target = args.get("agent_id").and_then(|v| v.as_str()).unwrap_or("");
            let query = args
                .get("cursor")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            match router
                .transcript_offbox(caller_principal, target, query, 20)
                .await
            {
                Ok(entries) => (
                    serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        other => (format!("Unknown bot tool: {other}"), false),
    }
}
