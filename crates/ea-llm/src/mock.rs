use async_trait::async_trait;
use ea_protocol::ProviderConfig;
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::LlmClient;
use crate::types::{LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk, ToolCallSpec, ToolDefinition};

/// Deterministic offline mock provider used for automated integration tests and
/// instant zero-key Electron GUI verification.
#[derive(Default)]
pub struct MockLlmClient;

impl MockLlmClient {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl LlmClient for MockLlmClient {
    async fn complete_streaming(
        &self,
        _config: &ProviderConfig,
        messages: &[LlmMessage],
        tools: &[ToolDefinition],
        chunk_tx: mpsc::UnboundedSender<StreamChunk>,
        cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        if cancel.is_cancelled() {
            return Err(LlmError::Cancelled);
        }

        // Count how many tool results belong to the latest user turn, tracking tool results as well.
        let mut tool_results_since_last_user: Vec<(&str, &str)> = Vec::new();
        let mut last_user_text = String::new();
        let mut last_user_images = &[][..];
        for msg in messages {
            match msg {
                LlmMessage::User { content, images } => {
                    if !content.contains("<interjection>") {
                        tool_results_since_last_user.clear();
                        last_user_text = content.clone();
                        last_user_images = images;
                    }
                }
                LlmMessage::Tool { name, content, .. } => {
                    tool_results_since_last_user.push((name.as_str(), content.as_str()));
                }
                _ => {}
            }
        }

        let step_count = tool_results_since_last_user.len();
        if !last_user_images.is_empty() {
            let images = last_user_images
                .iter()
                .map(|image| format!("{} ({})", image.filename, image.mime_type))
                .collect::<Vec<_>>()
                .join(", ");
            let content = format!(
                "[Vision: received {} image(s): {images}]",
                last_user_images.len()
            );
            let _ = chunk_tx.send(StreamChunk::Text(content.clone()));
            return Ok(LlmResponse {
                content,
                reasoning_content: None,
                tool_calls: Vec::new(),
                usage: LlmUsage::default(),
            });
        }
        // Composite group rooms prepend settled `<room_shared_context>` to the user message and
        // append a tail `<system-reminder>` that may contain peer prompts. Intent detection must
        // inspect only the current human prompt, never historical/peer text.
        let before_reminder = last_user_text
            .split("<system-reminder>")
            .next()
            .unwrap_or(last_user_text.as_str());
        let current_user_text = match before_reminder.rfind("</room_shared_context>") {
            Some(idx) => before_reminder[idx + "</room_shared_context>".len()..]
                .trim()
                .to_string(),
            None => before_reminder.trim().to_string(),
        };
        // Handle Compaction summary requests cleanly.
        if tools.is_empty() && current_user_text.to_lowercase().contains("summarize") {
            let summary = "Goal: Demo task. Completed: Inspected workspace. Next: Continue.";
            let _ = chunk_tx.send(StreamChunk::Text(summary.to_string()));
            return Ok(LlmResponse {
                content: summary.to_string(),
                reasoning_content: None,
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 400,
                    completion_tokens: 40,
                    cached_tokens: 200,
                },
            });
        }

        let had_recent_clarification = messages.iter().rev().take(4).any(|m| {
            matches!(
                m,
                LlmMessage::Tool { name, content, .. }
                    if name == "ask_user_question"
                        && content.contains("User replied directly in the conversation")
            )
        });
        if had_recent_clarification {
            let text = format!(
                "已结合代码检查与您的补充回复完成需求定版：\n- 用户补充策略：{current_user_text}"
            );
            let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
            return Ok(LlmResponse {
                content: text,
                reasoning_content: Some(
                    "Incorporated user's direct chat clarification into finalized specification."
                        .to_string(),
                ),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 430,
                    completion_tokens: 42,
                    cached_tokens: 240,
                },
            });
        }

        // Interactive requirement clarification test pattern: read code first -> ask_user_question -> finalize spec.
        if current_user_text.contains("[TEST_ASK_CLARIFICATION]") {
            if step_count == 0 {
                return Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some("Inspecting workspace files before asking clarification questions.".to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_clarify_list_1".to_string(),
                        name: "list_dir".to_string(),
                        arguments: json!({ "path": "." }).to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 220,
                        completion_tokens: 20,
                        cached_tokens: 100,
                    },
                });
            }
            if step_count == 1 {
                return Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some("Found workspace structure; asking user about unstated duplicate and error-handling behavior.".to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_clarify_ask_1".to_string(),
                        name: "ask_user_question".to_string(),
                        arguments: json!({
                            "questions": [
                                {
                                    "id": "conflict_policy",
                                    "header": "异常系处理",
                                    "question": "当批量操作遇到重复工号或权限冲突时应如何处理？",
                                    "multi_select": false,
                                    "options": [
                                        {
                                            "label": "整批回滚并返回冲突明细 (推荐)",
                                            "description": "保证事务一致性，避免出现部分成功脏状态。"
                                        },
                                        {
                                            "label": "跳过冲突项并继续处理其余记录",
                                            "description": "适合幂等同步场景，在回执中单独列出失败行。"
                                        }
                                    ]
                                },
                                {
                                    "id": "notify_channels",
                                    "header": "审计与通知",
                                    "question": "执行完成后需要同步触发哪些审计或通知渠道？",
                                    "multi_select": true,
                                    "options": [
                                        {
                                            "label": "写入审计日志并通知发起人 (推荐)",
                                            "description": "记录完整操作前后变更明细并推送应用内回执。"
                                        },
                                        {
                                            "label": "抄送部门负责人邮箱",
                                            "description": "仅在涉及跨部门权限或批量变更超过阈值时发送。"
                                        }
                                    ]
                                }
                            ]
                        })
                        .to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 310,
                        completion_tokens: 55,
                        cached_tokens: 180,
                    },
                });
            }
            let last_tool_out = tool_results_since_last_user
                .last()
                .map(|(_, c)| c.split("<system-reminder>").next().unwrap_or(*c).trim())
                .unwrap_or_default();
            let text = format!(
                "已结合代码检查与您的确认完成需求定版：\n{}",
                last_tool_out
            );
            let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
            return Ok(LlmResponse {
                content: text,
                reasoning_content: Some("Finalized specification incorporating user's clarification.".to_string()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 420,
                    completion_tokens: 48,
                    cached_tokens: 240,
                },
            });
        }

        // Enterprise R&D Phase 2: Spec publishing + Dev -> Independent QA -> SecOps gate mock patterns.
        if current_user_text.contains("[RD_GATE_DEV]") {
            let reply = json!({
                "delivered": true,
                "summary": "Implemented isolated branch patch and local unit checks against pinned shared/specs contract."
            })
            .to_string();
            let _ = chunk_tx.send(StreamChunk::Text(reply.clone()));
            return Ok(LlmResponse {
                content: reply,
                reasoning_content: Some("Completed isolated branch implementation step.".to_string()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 280,
                    completion_tokens: 34,
                    cached_tokens: 140,
                },
            });
        }
        if current_user_text.contains("[RD_GATE_QA]") {
            let can_shell = tools.iter().any(|t| t.name == "run_shell");
            if step_count == 0 && can_shell {
                return Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some("Executing independent verification suite via run_shell against pinned acceptance criteria.".to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_rd_qa_shell_1".to_string(),
                        name: "run_shell".to_string(),
                        arguments: json!({
                            "command": r#"mkdir -p verify && cd verify && printf '%s' '{"scripts":{"test":"node < check.js"}}' > package.json && printf '%s' 'const assert = require("node:assert"); assert.deepStrictEqual("id,name".split(","), ["id","name"]);' > check.js && npm test --offline"#
                        })
                        .to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 310,
                        completion_tokens: 26,
                        cached_tokens: 160,
                    },
                });
            }
            if step_count == 0 {
                return Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some("Inspecting workspace files independently.".to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_rd_qa_list_1".to_string(),
                        name: "list_dir".to_string(),
                        arguments: json!({ "path": "." }).to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 290,
                        completion_tokens: 22,
                        cached_tokens: 150,
                    },
                });
            }
            let reply = json!({
                "approved": true,
                "summary": "Independent QA verified all Given/When/Then acceptance criteria and exception-matrix negative cases.",
                "checks": [
                    "Pinned shared/specs contract verified",
                    "Acceptance and boundary test suite exited 0"
                ],
                "blocking_defects": []
            })
            .to_string();
            let _ = chunk_tx.send(StreamChunk::Text(reply.clone()));
            return Ok(LlmResponse {
                content: reply,
                reasoning_content: Some("Independent QA gate passed with verified tool execution.".to_string()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 360,
                    completion_tokens: 46,
                    cached_tokens: 200,
                },
            });
        }
        if current_user_text.contains("[RD_GATE_SECOPS]") {
            let can_scan = tools.iter().any(|t| t.name == "scan_oss_vulnerabilities");
            if step_count == 0 && can_scan {
                return Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some("Scanning repository lockfiles for reachable vulnerabilities and auditing diff for secrets.".to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_rd_secops_scan_1".to_string(),
                        name: "scan_oss_vulnerabilities".to_string(),
                        arguments: json!({ "path": "." }).to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 300,
                        completion_tokens: 24,
                        cached_tokens: 150,
                    },
                });
            }
            if step_count == 0 {
                return Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some("Inspecting workspace files for secrets and RBAC boundaries.".to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_rd_secops_list_1".to_string(),
                        name: "list_dir".to_string(),
                        arguments: json!({ "path": "." }).to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 280,
                        completion_tokens: 20,
                        cached_tokens: 140,
                    },
                });
            }
            let reply = json!({
                "approved": true,
                "summary": "Dependency reachability scan and incremental secret/RBAC diff audit passed with zero blocking findings.",
                "reachable_vulns": [],
                "secret_or_auth_findings": []
            })
            .to_string();
            let _ = chunk_tx.send(StreamChunk::Text(reply.clone()));
            return Ok(LlmResponse {
                content: reply,
                reasoning_content: Some("SecOps gate passed with verified scan evidence.".to_string()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 340,
                    completion_tokens: 42,
                    cached_tokens: 190,
                },
            });
        }

        // Composite Group Chat triage / direct @mention / delegation test patterns.
        if current_user_text.contains("[TEST_GROUP_SEC_CHECK]") {
            let text = "@secops specialist report: zero critical CVEs found.".to_string();
            let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
            return Ok(LlmResponse {
                content: text,
                reasoning_content: Some("Completed specialist security audit.".to_string()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 280,
                    completion_tokens: 20,
                    cached_tokens: 140,
                },
            });
        }
        if current_user_text.contains("[TEST_GROUP_DIRECT_MENTION]") {
            let text = "Direct specialist response from @sre-ops without Primary Bot.".to_string();
            let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
            return Ok(LlmResponse {
                content: text,
                reasoning_content: Some("Replying directly to explicit @sre-ops mention.".to_string()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 260,
                    completion_tokens: 18,
                    cached_tokens: 130,
                },
            });
        }
        if current_user_text.contains("[TEST_GROUP_DELEGATE]") {
            if step_count == 0 {
                let room_sid = extract_tag_value(&current_user_text, "[GroupRoom session_id=", "]")
                    .unwrap_or_default();
                return Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some("Primary Lead delegating specialist audit to @secops.".to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_grp_del_1".to_string(),
                        name: "bot_send_prompt".to_string(),
                        arguments: json!({
                            "agent_id": "agt_team_secops",
                            "prompt": "Run [TEST_GROUP_SEC_CHECK]",
                            "mode": "blocking",
                            "on_busy": "queue",
                            "room_session_id": room_sid
                        })
                        .to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 390,
                        completion_tokens: 34,
                        cached_tokens: 200,
                    },
                });
            }
            let text = "Primary Lead @boro summary: @secops completed audit cleanly.".to_string();
            let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
            return Ok(LlmResponse {
                content: text,
                reasoning_content: Some("Synthesized specialist audit report.".to_string()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 450,
                    completion_tokens: 22,
                    cached_tokens: 260,
                },
            });
        }

        // Handle direct bot-to-bot test tokens first before general workflows.
        if current_user_text.contains("<bot_reply") && current_user_text.contains("[TEST_BOT_ASYNC_DELEGATE]")
            || current_user_text.contains("<bot_reply") && current_user_text.contains("MOCK_BOT_B_ASYNC_ACK")
        {
            let text = "Async delegation summary: received reply from @secops.".to_string();
            let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
            return Ok(LlmResponse {
                content: text,
                reasoning_content: Some("Synthesizing async cross-bot reply.".to_string()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 420,
                    completion_tokens: 24,
                    cached_tokens: 200,
                },
            });
        }
        if current_user_text.contains("[TEST_BOT_ASYNC_DELEGATE]") {
            if step_count == 0 {
                return Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some("Delegating asynchronously to @secops.".to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_bot_async_1".to_string(),
                        name: "bot_send_prompt".to_string(),
                        arguments: json!({
                            "agent_id": "agt_team_secops",
                            "prompt": "Execute MOCK_BOT_B_ASYNC_ACK task.",
                            "mode": "async",
                            "on_busy": "queue"
                        })
                        .to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 380,
                        completion_tokens: 30,
                        cached_tokens: 200,
                    },
                });
            }
            let text = "Dispatched async task to @secops; waiting for completion callback.".to_string();
            let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
            return Ok(LlmResponse {
                content: text,
                reasoning_content: None,
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 410,
                    completion_tokens: 20,
                    cached_tokens: 220,
                },
            });
        }
        if current_user_text.contains("MOCK_BOT_B_ASYNC_ACK") {
            let text = "MOCK_BOT_B_ASYNC_ACK completed cleanly.".to_string();
            let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
            return Ok(LlmResponse {
                content: text,
                reasoning_content: None,
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 240,
                    completion_tokens: 14,
                    cached_tokens: 120,
                },
            });
        }
        if current_user_text.contains("MOCK_BOT_B_BLOCKING_ACK") {
            let text = "MOCK_BOT_B_BLOCKING_ACK completed cleanly.".to_string();
            let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
            return Ok(LlmResponse {
                content: text,
                reasoning_content: None,
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 240,
                    completion_tokens: 14,
                    cached_tokens: 120,
                },
            });
        }

        let in_plan_mode = current_user_text.contains("Plan Mode")
            || messages.iter().rev().take(2).any(|m| match m {
                LlmMessage::User { content, .. } | LlmMessage::Tool { content, .. } => {
                    content.contains("current_mode=plan")
                }
                _ => false,
            });

        // Team Bot SecOps specialized mock workflow (triggered by CVE/OSS/vulnerability prompts).
        let prompt_lower = current_user_text.to_ascii_lowercase();
        let is_vuln_workflow = prompt_lower.contains("scan_oss")
            || prompt_lower.contains("vulnerability")
            || prompt_lower.contains("vulnerabilities")
            || prompt_lower.contains("cve")
            || current_user_text.contains("漏洞")
            || current_user_text.contains("依赖");

        if is_vuln_workflow {
            return mock_oss_vuln_workflow(
                in_plan_mode,
                &tool_results_since_last_user,
                &chunk_tx,
            );
        }

        // Personal Assistant (Muse) briefing/memory mock workflow.
        let is_briefing_workflow = prompt_lower.contains("briefing")
            || prompt_lower.contains("personal memory")
            || current_user_text.contains("日报")
            || current_user_text.contains("待办");
        if is_briefing_workflow {
            return mock_personal_briefing_workflow(step_count, &chunk_tx);
        }

        let can_apply_patch = tools.iter().any(|t| t.name == "apply_patch");
        if (in_plan_mode || !can_apply_patch) && step_count == 0 {
            let reason = "Session is in read-only mode. Inspecting directory first without mutating files.";
            let _ = chunk_tx.send(StreamChunk::Reasoning(reason.to_string()));
            return Ok(LlmResponse {
                content: String::new(),
                reasoning_content: Some(reason.to_string()),
                tool_calls: vec![ToolCallSpec {
                    id: "mock_plan_list".to_string(),
                    name: "list_dir".to_string(),
                    arguments: json!({ "path": "." }).to_string(),
                }],
                usage: LlmUsage {
                    prompt_tokens: 600,
                    completion_tokens: 35,
                    cached_tokens: 480,
                },
            });
        }

        if in_plan_mode || !can_apply_patch {
            let plan = "## Execution Plan (Mock)\n1. Inspect workspace layout.\n2. Switch to Execute mode to create `ea_demo.txt` and verify via shell.";
            let _ = chunk_tx.send(StreamChunk::Text(plan.to_string()));
            return Ok(LlmResponse {
                content: plan.to_string(),
                reasoning_content: Some("Plan ready for review.".to_string()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 720,
                    completion_tokens: 50,
                    cached_tokens: 600,
                },
            });
        }

        // Standard Execute mode multi-step demo:
        // Step 0: list_dir
        // Step 1: apply_patch creating ea_demo.txt
        // Step 2: run_shell `echo ea_sandbox_ok && cat ea_demo.txt` (triggers Sentinel approval in AutoSafe!)
        // Step 3: final summary
        match step_count {
            0 => {
                let r = "Step 1: Inspecting workspace directory before making edits.";
                let _ = chunk_tx.send(StreamChunk::Reasoning(r.to_string()));
                Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some(r.to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_call_1".to_string(),
                        name: "list_dir".to_string(),
                        arguments: json!({ "path": "." }).to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 800,
                        completion_tokens: 30,
                        cached_tokens: 640,
                    },
                })
            }
            1 => {
                let r = "Step 2: Creating `ea_demo.txt` using 3-pass apply_patch.";
                let _ = chunk_tx.send(StreamChunk::Reasoning(r.to_string()));
                let patch = "*** Begin Patch\n*** Add File: ea_demo.txt\n+EnterpriseAgent mock verification file\n+Line 2: ready for Shadow Git checkpoint\n*** End Patch";
                Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some(r.to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_call_2".to_string(),
                        name: "apply_patch".to_string(),
                        arguments: json!({ "patch": patch }).to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 950,
                        completion_tokens: 60,
                        cached_tokens: 800,
                    },
                })
            }
            2 => {
                let r = "Step 3: Verifying `ea_demo.txt` via sandboxed shell (triggers Sentinel approval).";
                let _ = chunk_tx.send(StreamChunk::Reasoning(r.to_string()));
                Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some(r.to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_call_3".to_string(),
                        name: "run_shell".to_string(),
                        arguments: json!({ "command": "cat ea_demo.txt && echo MOCK_SHELL_OK" })
                            .to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 1120,
                        completion_tokens: 45,
                        cached_tokens: 960,
                    },
                })
            }
            _ => {
                let r = "All tool executions succeeded. Summarizing result.";
                let text = "Mock turn completed: inspected workspace, created `ea_demo.txt` via `apply_patch`, verified output under macOS Seatbelt sandbox, and recorded a Shadow Git checkpoint.";
                let _ = chunk_tx.send(StreamChunk::Reasoning(r.to_string()));
                let _ = chunk_tx.send(StreamChunk::Text(text.to_string()));
                Ok(LlmResponse {
                    content: text.to_string(),
                    reasoning_content: Some(r.to_string()),
                    tool_calls: Vec::new(),
                    usage: LlmUsage {
                        prompt_tokens: 1280,
                        completion_tokens: 48,
                        cached_tokens: 1120,
                    },
                })
            }
        }
    }
}

fn extract_tag_value(haystack: &str, prefix: &str, suffix: &str) -> Option<String> {
    let start = haystack.find(prefix)? + prefix.len();
    let rest = &haystack[start..];
    let end = rest.find(suffix)?;
    Some(rest[..end].trim().to_string())
}

fn mock_oss_vuln_workflow(
    in_plan_mode: bool,
    steps: &[(&str, &str)],
    chunk_tx: &mpsc::UnboundedSender<StreamChunk>,
) -> Result<LlmResponse, LlmError> {
    match steps.len() {
        0 => {
            let r = "Running native `scan_oss_vulnerabilities` across workspace lockfiles and manifests.";
            let _ = chunk_tx.send(StreamChunk::Reasoning(r.to_string()));
            Ok(LlmResponse {
                content: String::new(),
                reasoning_content: Some(r.to_string()),
                tool_calls: vec![ToolCallSpec {
                    id: "mock_vuln_scan".to_string(),
                    name: "scan_oss_vulnerabilities".to_string(),
                    arguments: json!({ "offline_only": true }).to_string(),
                }],
                usage: LlmUsage {
                    prompt_tokens: 720,
                    completion_tokens: 25,
                    cached_tokens: 580,
                },
            })
        }
        1 => {
            let scan_out = steps[0].1;
            if !in_plan_mode && scan_out.contains("VULNERABLE") && scan_out.contains("package.json") {
                let r = "Detected vulnerable dependency in `package.json`; reading manifest before patching.";
                let _ = chunk_tx.send(StreamChunk::Reasoning(r.to_string()));
                return Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some(r.to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_vuln_read_pkg".to_string(),
                        name: "read_file".to_string(),
                        arguments: json!({ "path": "package.json" }).to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 860,
                        completion_tokens: 28,
                        cached_tokens: 700,
                    },
                });
            }
            let text = format!(
                "### OSS Security Scan Complete\n\n```\n{}\n```\n\nReview the advisories above before upgrading lockfiles or applying breaking API migrations.",
                scan_out.lines().take(18).collect::<Vec<_>>().join("\n")
            );
            let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
            Ok(LlmResponse {
                content: text,
                reasoning_content: Some("Presented OSS vulnerability audit report.".into()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 880,
                    completion_tokens: 64,
                    cached_tokens: 720,
                },
            })
        }
        2 => {
            let pkg_contents = steps[1].1;
            if pkg_contents.contains("4.17.15") {
                let r = "Patching vulnerable `lodash` constraint in `package.json` inside isolated worktree.";
                let _ = chunk_tx.send(StreamChunk::Reasoning(r.to_string()));
                return Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: Some(r.to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_vuln_edit_pkg".to_string(),
                        name: "edit_file".to_string(),
                        arguments: json!({
                            "path": "package.json",
                            "old_str": "\"lodash\": \"^4.17.15\"",
                            "new_str": "\"lodash\": \"^4.17.21\""
                        })
                        .to_string(),
                    }],
                    usage: LlmUsage {
                        prompt_tokens: 940,
                        completion_tokens: 38,
                        cached_tokens: 780,
                    },
                });
            }
            let text = "Inspected `package.json`. No automatic `4.17.15` string matched; please upgrade listed advisories manually or via DeepSeek/Qwen.";
            let _ = chunk_tx.send(StreamChunk::Text(text.to_string()));
            Ok(LlmResponse {
                content: text.to_string(),
                reasoning_content: None,
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 920,
                    completion_tokens: 32,
                    cached_tokens: 760,
                },
            })
        }
        _ => {
            let r = "Re-running scan or finalizing remediation summary.";
            let text = "### OSS Remediation Applied (Isolated Worktree)\n- Upgraded `lodash` from `^4.17.15` (`CVE-2021-23337`) to `^4.17.21`.\n- Shadow Git checkpoint recorded; main repository checkout remains untouched until reviewed and merged.";
            let _ = chunk_tx.send(StreamChunk::Reasoning(r.to_string()));
            let _ = chunk_tx.send(StreamChunk::Text(text.to_string()));
            Ok(LlmResponse {
                content: text.to_string(),
                reasoning_content: Some(r.to_string()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 1020,
                    completion_tokens: 46,
                    cached_tokens: 860,
                },
            })
        }
    }
}

fn mock_personal_briefing_workflow(
    step_count: usize,
    chunk_tx: &mpsc::UnboundedSender<StreamChunk>,
) -> Result<LlmResponse, LlmError> {
    match step_count {
        0 => {
            let r = "Checking personal scheduled routines and active workspace memories.";
            let _ = chunk_tx.send(StreamChunk::Reasoning(r.to_string()));
            Ok(LlmResponse {
                content: String::new(),
                reasoning_content: Some(r.to_string()),
                tool_calls: vec![
                    ToolCallSpec {
                        id: "mock_muse_routines".to_string(),
                        name: "list_routines".to_string(),
                        arguments: "{}".to_string(),
                    },
                    ToolCallSpec {
                        id: "mock_muse_mem".to_string(),
                        name: "memory_search".to_string(),
                        arguments: json!({ "query": "" }).to_string(),
                    },
                ],
                usage: LlmUsage {
                    prompt_tokens: 680,
                    completion_tokens: 28,
                    cached_tokens: 540,
                },
            })
        }
        _ => {
            let text = "### Personal Assistant Briefing\nChecked your scheduled routines and active memories. Switch provider to **DeepSeek Reasoner** or **Mac Studio Qwen 3.8 Next** in Settings to generate live summaries over your full documents and calendars.";
            let _ = chunk_tx.send(StreamChunk::Text(text.to_string()));
            Ok(LlmResponse {
                content: text.to_string(),
                reasoning_content: Some("Compiled personal assistant briefing.".into()),
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 760,
                    completion_tokens: 42,
                    cached_tokens: 620,
                },
            })
        }
    }
}
