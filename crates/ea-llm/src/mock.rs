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

        // Count how many tool results belong to the latest user turn.
        let mut tool_results_since_last_user = 0usize;
        let mut last_user_text = String::new();
        for msg in messages {
            match msg {
                LlmMessage::User { content } => {
                    // Ignore steer interjections when tracking top-level scripted steps? No, keep simple.
                    if !content.contains("<interjection>") {
                        tool_results_since_last_user = 0;
                        last_user_text = content.clone();
                    }
                }
                LlmMessage::Tool { .. } => {
                    tool_results_since_last_user += 1;
                }
                _ => {}
            }
        }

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

        if in_plan_mode && tool_results_since_last_user == 0 {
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
        match tool_results_since_last_user {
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
