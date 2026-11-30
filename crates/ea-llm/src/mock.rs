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
        for msg in messages {
            match msg {
                LlmMessage::User { content } => {
                    if !content.contains("<interjection>") {
                        tool_results_since_last_user.clear();
                        last_user_text = content.clone();
                    }
                }
                LlmMessage::Tool { name, content, .. } => {
                    tool_results_since_last_user.push((name.as_str(), content.as_str()));
                }
                _ => {}
            }
        }

        let step_count = tool_results_since_last_user.len();

        // Handle Compaction summary requests cleanly.
        if tools.is_empty() && last_user_text.to_lowercase().contains("summarize") {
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

        let in_plan_mode = last_user_text.contains("Plan Mode")
            || messages.iter().rev().take(2).any(|m| match m {
                LlmMessage::User { content } | LlmMessage::Tool { content, .. } => {
                    content.contains("current_mode=plan")
                }
                _ => false,
            });

        // Team Bot SecOps specialized mock workflow (triggered by CVE/OSS/vulnerability prompts).
        let prompt_lower = last_user_text.to_ascii_lowercase();
        let is_vuln_workflow = prompt_lower.contains("scan_oss")
            || prompt_lower.contains("vulnerability")
            || prompt_lower.contains("vulnerabilities")
            || prompt_lower.contains("cve")
            || last_user_text.contains("漏洞")
            || last_user_text.contains("依赖");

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
            || last_user_text.contains("日报")
            || last_user_text.contains("待办");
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
