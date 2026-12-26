use ea_llm::ToolCallSpec;
use ea_protocol::{BotMessageKind, SharedArtifactRef};
use serde_json::Value;

use crate::bot_router::{
    BotBusyPolicy, BotMessageReplyRequest, BotMessageSendRequest, BotPromptMode, BotRouterError,
    BotSendPromptRequest, BotThreadReadRequest, SharedListRequest, SharedPublishRequest,
    SharedReadRequest,
};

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
    let Some(caller_principal) = env.caller_id.as_deref().filter(|s| !s.trim().is_empty()) else {
        return (
            BotRouterError::Unauthorized(
                "Missing authorized caller principal for cross-bot tool".to_string(),
            )
            .to_tool_error_json(),
            false,
        );
    };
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
            let mut prompt = args
                .get("prompt")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if args["include_task_plan"] == true {
                let access = serde_json::json!({"action":"get"});
                if env.allowed_tool_names.as_ref().is_some_and(|a| !a.contains("task_state"))
                    || env.tool_authz_check.as_ref().is_some_and(|check| check("task_state", &access).is_err()) {
                    return ("BLOCKED: task plan access denied".into(), false);
                }
                let Some(task) = &env.task else {
                    return ("Error: no scoped task available for handoff".into(),false);
                };
                prompt.push_str(&task.lock().handoff());
            }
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
        "bot_message_send" => {
            let target = args
                .get("target")
                .or_else(|| args.get("agent_id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let kind = args
                .get("kind")
                .and_then(|v| v.as_str())
                .and_then(BotMessageKind::from_wire)
                .unwrap_or(BotMessageKind::Delegation);
            let body = args
                .get("body")
                .or_else(|| args.get("prompt"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let artifacts: Vec<SharedArtifactRef> = args
                .get("artifacts")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let dispute_kind = match serde_json::from_value(args["dispute_kind"].clone()) {
                Ok(v) => v,
                Err(_) => return ("Invalid dispute_kind".into(), true),
            };
            let req = BotMessageSendRequest {
                dispute_kind,
                payload_ref: args.get("payload_ref").cloned().or_else(|| {
                    serde_json::from_str::<Value>(&body)
                        .ok()
                        .filter(|v| v["kind"] == "finding")
                }),
                action_required: None,
                sender_session_id: env.session_id.clone(),
                sender_agent_id: env.agent_id.clone(),
                sender_attempt_id: env.turn_id.clone(),
                caller_principal_id: caller_principal.to_string(),
                target,
                kind,
                body,
                conversation_id: args
                    .get("conversation_id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                reply_to_message_id: args
                    .get("reply_to_message_id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                artifacts,
                request_version: args.get("request_key").and_then(|v| v.as_str()).map(|_| 2),
                request_key: args
                    .get("request_key")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                root_run_id: ea_llm::Run::current().map(|r| r.context.root_run_id.to_string()),
                task_id: args
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .or_else(|| env.task.as_ref().map(|t| t.lock().active_task_id())),
            };
            match router.send_bot_message(req).await {
                Ok(res) => (
                    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), true),
            }
        }
        "bot_message_reply" => {
            let conversation_id = args
                .get("conversation_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let reply_to_message_id = args
                .get("reply_to_message_id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let kind = args
                .get("kind")
                .and_then(|v| v.as_str())
                .and_then(BotMessageKind::from_wire)
                .unwrap_or(BotMessageKind::Reply);
            let body = args
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let artifacts: Vec<SharedArtifactRef> = args
                .get("artifacts")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();
            let dispute_kind = match serde_json::from_value(args["dispute_kind"].clone()) {
                Ok(v) => v,
                Err(_) => return ("Invalid dispute_kind".into(), true),
            };
            let req = BotMessageReplyRequest {
                dispute_kind,
                sender_session_id: env.session_id.clone(),
                sender_agent_id: env.agent_id.clone(),
                sender_attempt_id: env.turn_id.clone(),
                caller_principal_id: caller_principal.to_string(),
                conversation_id,
                reply_to_message_id,
                kind,
                body,
                artifacts,
                request_version: args.get("request_key").and_then(|v| v.as_str()).map(|_| 2),
                request_key: args
                    .get("request_key")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                root_run_id: ea_llm::Run::current().map(|r| r.context.root_run_id.to_string()),
            };
            match router.reply_bot_message(req).await {
                Ok(res) => (
                    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), true),
            }
        }
        "bot_thread_read" => {
            let req = BotThreadReadRequest {
                session_id: env.session_id.clone(),
                caller_principal_id: caller_principal.to_string(),
                caller_agent_id: env.agent_id.clone(),
                conversation_id: args
                    .get("conversation_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                after_seq: args.get("after_seq").and_then(|v| v.as_i64()),
                limit: args.get("limit").and_then(|v| v.as_u64()).map(|n| n as usize),
            };
            match router.read_bot_thread(req).await {
                Ok(res) => (
                    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        "shared_publish" => {
            let logical_path = args
                .get("path")
                .or_else(|| args.get("logical_path"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let content = if let Some(src_path) = args
                .get("source_path")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                match ea_workspace::resolve_readable_path(
                    &env.workspace_cwd,
                    &env.extra_read_roots,
                    src_path,
                ) {
                    Ok(full) => match std::fs::read(&full) {
                        Ok(bytes) => bytes,
                        Err(e) => {
                            return (
                                BotRouterError::AttachmentError(format!(
                                    "Could not read source file `{src_path}`: {e}"
                                ))
                                .to_tool_error_json(),
                                false,
                            );
                        }
                    },
                    Err(e) => {
                        return (
                            BotRouterError::AttachmentError(format!(
                                "Source file `{src_path}` outside allowed workspace: {e}"
                            ))
                            .to_tool_error_json(),
                            false,
                        );
                    }
                }
            } else if let Some(raw_text) = args.get("content").and_then(|v| v.as_str()) {
                raw_text.as_bytes().to_vec()
            } else {
                return (
                    BotRouterError::AttachmentError(
                        "shared_publish requires `source_path` or `content`".into(),
                    )
                    .to_tool_error_json(),
                    false,
                );
            };
            let recipient_agent_ids = args
                .get("recipient_agent_ids")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let req = SharedPublishRequest {
                session_id: env.session_id.clone(),
                agent_id: env.agent_id.clone(),
                caller_principal_id: caller_principal.to_string(),
                root_run_id: ea_llm::Run::current().map(|r| r.context.root_run_id.to_string()),
                logical_path,
                content,
                expected_version: args.get("expected_version").and_then(|v| v.as_i64()),
                conversation_id: args
                    .get("conversation_id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                task_id: args
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .or_else(|| env.task.as_ref().map(|t| t.lock().active_task_id())),
                recipient_agent_ids,
                commit_sha: args
                    .get("commit_sha")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
            };
            if let Err(reason) = super::begin_effect() {
                return (format!("BLOCKED: {reason}"), false);
            }
            match router.shared_publish(req).await {
                Ok(res) => (
                    serde_json::to_string_pretty(&res).unwrap_or_else(|_| "{}".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        "shared_list" => {
            let req = SharedListRequest {
                session_id: env.session_id.clone(),
                agent_id: env.agent_id.clone(),
                caller_principal_id: caller_principal.to_string(),
                prefix: args
                    .get("prefix")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                conversation_id: args
                    .get("conversation_id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                task_id: args
                    .get("task_id")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string),
            };
            match router.shared_list(req).await {
                Ok(entries) => (
                    serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        "shared_read" => {
            let req = SharedReadRequest {
                session_id: env.session_id.clone(),
                agent_id: env.agent_id.clone(),
                caller_principal_id: caller_principal.to_string(),
                logical_path: args
                    .get("path")
                    .or_else(|| args.get("logical_path"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                version: args.get("version").and_then(|v| v.as_i64()),
                conversation_id: args
                    .get("conversation_id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string),
                start_line: args
                    .get("start_line")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize),
                end_line: args
                    .get("end_line")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as usize),
            };
            match router.shared_read(req).await {
                Ok(resp) => (
                    serde_json::to_string_pretty(&resp).unwrap_or_else(|_| "{}".to_string()),
                    false,
                ),
                Err(e) => (e.to_tool_error_json(), false),
            }
        }
        other => (format!("Unknown bot tool: {other}"), false),
    }
}
