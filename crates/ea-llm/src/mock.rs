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

        // Composite Group Chat triage / direct @mention / delegation test patterns.
        if current_user_text.contains("[TEST_GROUP_SEC_CHECK]") {
            let text = "@sec-fixer specialist report: zero critical CVEs found.".to_string();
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
            let text = "Direct specialist response from @release-steward without Primary Bot.".to_string();
            let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
            return Ok(LlmResponse {
                content: text,
                reasoning_content: Some("Replying directly to explicit @release-steward mention.".to_string()),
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
                    reasoning_content: Some("Primary Lead delegating specialist audit to @sec-fixer.".to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_grp_del_1".to_string(),
                        name: "bot_send_prompt".to_string(),
                        arguments: json!({
                            "agent_id": "agt_team_sec_fixer",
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
            let text = "Primary Lead @boro summary: @sec-fixer completed audit cleanly.".to_string();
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
            let text = "Async delegation summary: received reply from @sec-fixer.".to_string();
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
                    reasoning_content: Some("Delegating asynchronously to @sec-fixer.".to_string()),
                    tool_calls: vec![ToolCallSpec {
                        id: "mock_bot_async_1".to_string(),
                        name: "bot_send_prompt".to_string(),
                        arguments: json!({
                            "agent_id": "agt_team_sec_fixer",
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
            let text = "Dispatched async task to @sec-fixer; waiting for completion callback.".to_string();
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

        if in_plan_mode && step_count == 0 {
            let reason = "Session is in read-only Plan Mode. Inspecting directory first without mutating files.";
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

        if in_plan_mode {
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
