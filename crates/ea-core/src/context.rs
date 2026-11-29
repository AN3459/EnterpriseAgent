use std::path::Path;

use ea_llm::{LlmClient, LlmMessage, ToolDefinition};
use ea_protocol::{AgentMode, ProviderConfig};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use xai_grok_compaction::{CompactionFileRef, CompactionItem, CompactionRole, select_turns_to_compact};
use xai_token_estimation::{estimate_tokens, exceeds_threshold};

/// Fixed, cache-friendly system prompt (block 0). Never interpolated with timestamps or mode flags.
pub const STATIC_SYSTEM_PROMPT: &str = "\
You are EnterpriseAgent, an autonomous local and cloud software engineering agent.\n\
Follow these rules strictly:\n\
1. Read files before modifying them. Never guess file paths or symbols.\n\
2. Prefer structured edits (`apply_patch` or `edit_file`) over rewriting files via shell.\n\
3. If a `<system-reminder>` says `current_mode=plan`, you MUST NOT attempt file edits or mutating shell commands; inspect the codebase and present a clear, actionable step-by-step plan.\n\
4. Keep responses concise, factual, and grounded only in observed tool outputs.\n";

/// Returns the fixed-order tool definitions (block 0). Never mutated mid-session to preserve KV cache.
pub fn static_tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "read_file".to_string(),
            description: "Read a file in the workspace with 1-based line numbers.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Workspace-relative file path." },
                    "start_line": { "type": "integer", "description": "Optional 1-based start line." },
                    "end_line": { "type": "integer", "description": "Optional 1-based inclusive end line." }
                },
                "required": ["path"]
            }),
        },
        ToolDefinition {
            name: "list_dir".to_string(),
            description: "List directory entries (up to depth 3) inside the workspace.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Workspace-relative directory path, e.g. '.'." }
                },
                "required": ["path"]
            }),
        },
        ToolDefinition {
            name: "search_files".to_string(),
            description: "Search files in the workspace using a regular expression.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regex pattern to search for." },
                    "subpath": { "type": "string", "description": "Optional subdirectory or file filter." }
                },
                "required": ["pattern"]
            }),
        },
        ToolDefinition {
            name: "edit_file".to_string(),
            description: "Replace an exact unique string occurrence inside a workspace file.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Workspace-relative file path." },
                    "old_str": { "type": "string", "description": "Exact existing snippet to replace." },
                    "new_str": { "type": "string", "description": "Replacement snippet." }
                },
                "required": ["path", "old_str", "new_str"]
            }),
        },
        ToolDefinition {
            name: "apply_patch".to_string(),
            description: "Apply a multi-file Codex patch (`*** Begin Patch` ... `*** End Patch`) with Add/Update/Delete/Move operations.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "patch": { "type": "string", "description": "Full patch text starting with `*** Begin Patch` and ending with `*** End Patch`." }
                },
                "required": ["patch"]
            }),
        },
        ToolDefinition {
            name: "run_shell".to_string(),
            description: "Execute a shell command inside the workspace under macOS Seatbelt sandbox & Sentinel approval rules.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute via zsh." }
                },
                "required": ["command"]
            }),
        },
        ToolDefinition {
            name: "spawn_subagent".to_string(),
            description: "Delegate a focused sub-task to an isolated subagent (`readonly` explorer or `worktree` worker) and receive a concise summary.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "role": { "type": "string", "description": "Short role label, e.g. 'Codebase Explorer'." },
                    "prompt": { "type": "string", "description": "Specific task instructions and output format." },
                    "isolation": { "type": "string", "enum": ["readonly", "worktree"], "description": "Defaults to readonly." }
                },
                "required": ["role", "prompt"]
            }),
        },
    ]
}

/// Captures block 1 (AGENTS.md / CLAUDE.md + top-level tree) once at session creation.
pub fn capture_workspace_bootstrap(workspace_cwd: &Path) -> String {
    let mut sections = Vec::new();
    for candidate in ["AGENTS.md", "CLAUDE.md"] {
        let p = workspace_cwd.join(candidate);
        if p.is_file()
            && let Ok(text) = std::fs::read_to_string(&p)
        {
            let trimmed = text.chars().take(8000).collect::<String>();
            sections.push(format!("<project_instructions file=\"{candidate}\">\n{trimmed}\n</project_instructions>"));
        }
    }
    if let Ok(tree) = ea_workspace::fs_tools::list_dir_tree(workspace_cwd, ".", 80) {
        sections.push(format!("<workspace_tree>\n{tree}\n</workspace_tree>"));
    }
    if sections.is_empty() {
        format!("Workspace root: {}", workspace_cwd.display())
    } else {
        format!(
            "Workspace root: {}\n\n{}",
            workspace_cwd.display(),
            sections.join("\n\n")
        )
    }
}

/// Assembles the full prompt array while keeping `[0..=1]` + `[2..tail-1]` byte-identical
/// across turns and mode switches to maximize KV Cache hits.
pub fn assemble_messages_for_call(
    bootstrap_context: &str,
    history: &[LlmMessage],
    mode: AgentMode,
) -> Vec<LlmMessage> {
    let mut out = Vec::with_capacity(history.len() + 2);
    out.push(LlmMessage::System {
        content: STATIC_SYSTEM_PROMPT.to_string(),
    });
    out.push(LlmMessage::User {
        content: bootstrap_context.to_string(),
    });
    out.extend(history.iter().cloned());

    let mode_tag = match mode {
        AgentMode::Plan => "current_mode=plan (READ-ONLY: mutating tools are locked)",
        AgentMode::Execute => "current_mode=execute (read and mutating tools enabled)",
    };
    let reminder = format!("\n\n<system-reminder>{mode_tag}</system-reminder>");

    // Attach reminder to the tail message only, never mutating the cached prefix.
    if let Some(last) = out.last_mut() {
        match last {
            LlmMessage::User { content } | LlmMessage::Tool { content, .. } => {
                content.push_str(&reminder);
            }
            _ => {
                out.push(LlmMessage::User {
                    content: reminder.trim().to_string(),
                });
            }
        }
    }
    out
}

/// Wrapper implementing `xai_grok_compaction::CompactionItem` so we reuse
/// grok-build's tool-pair-safe split-point selector directly.
struct MsgCompactionItem<'a>(&'a LlmMessage);

impl CompactionItem for MsgCompactionItem<'_> {
    fn role(&self) -> CompactionRole {
        match self.0 {
            LlmMessage::System { .. } => CompactionRole::System,
            LlmMessage::User { .. } => CompactionRole::User,
            LlmMessage::Assistant { .. } => CompactionRole::Assistant,
            LlmMessage::Tool { .. } => CompactionRole::Tool,
        }
    }

    fn text(&self) -> Option<String> {
        match self.0 {
            LlmMessage::System { content }
            | LlmMessage::User { content }
            | LlmMessage::Assistant { content, .. }
            | LlmMessage::Tool { content, .. } => Some(content.clone()),
        }
    }

    fn has_tool_requests(&self) -> bool {
        matches!(
            self.0,
            LlmMessage::Assistant { tool_calls, .. } if !tool_calls.is_empty()
        )
    }

    fn is_compaction_summary(&self) -> bool {
        matches!(
            self.0,
            LlmMessage::User { content } if content.starts_with("<compacted_context>")
        )
    }

    fn attachment_refs(&self) -> Vec<CompactionFileRef> {
        Vec::new()
    }
}

pub fn estimate_history_tokens(bootstrap: &str, history: &[LlmMessage]) -> u64 {
    let mut total = estimate_tokens(STATIC_SYSTEM_PROMPT) + estimate_tokens(bootstrap) + 600;
    for msg in history {
        total += estimate_msg_tokens(msg) as u64;
    }
    total
}

fn estimate_msg_tokens(msg: &LlmMessage) -> u32 {
    let chars = match msg {
        LlmMessage::System { content } | LlmMessage::User { content } => estimate_tokens(content),
        LlmMessage::Assistant {
            content,
            reasoning_content,
            tool_calls,
        } => {
            let rc = reasoning_content.as_deref().map(estimate_tokens).unwrap_or(0);
            let tc: u64 = tool_calls
                .iter()
                .map(|c| estimate_tokens(&c.name) + estimate_tokens(&c.arguments))
                .sum();
            estimate_tokens(content) + rc + tc
        }
        LlmMessage::Tool { name, content, .. } => estimate_tokens(name) + estimate_tokens(content),
    };
    u32::try_from(chars.max(4)).unwrap_or(u32::MAX)
}

pub async fn maybe_compact_history(
    force: bool,
    bootstrap: &str,
    history: &mut Vec<LlmMessage>,
    provider: &ProviderConfig,
    llm: &dyn LlmClient,
    cancel: CancellationToken,
) -> Option<(u64, u64, String)> {
    let before_tokens = estimate_history_tokens(bootstrap, history);
    if !force && !exceeds_threshold(before_tokens, provider.context_window, 80) {
        return None;
    }

    let items: Vec<MsgCompactionItem<'_>> = history.iter().map(MsgCompactionItem).collect();
    let counts: Vec<u32> = history.iter().map(estimate_msg_tokens).collect();
    let keep_budget = u32::try_from((provider.context_window / 4).max(4_000)).unwrap_or(32_000);
    let min_compactable = if force { 100 } else { 1_000 };

    let plan = select_turns_to_compact(&counts, &items, keep_budget, min_compactable)?;
    if plan.split_idx == 0 || plan.split_idx >= history.len() {
        return None;
    }

    let to_compact = &history[..plan.split_idx];
    let mut transcript = String::new();
    for msg in to_compact {
        match msg {
            LlmMessage::User { content } => {
                transcript.push_str(&format!("[USER]\n{content}\n\n"));
            }
            LlmMessage::Assistant {
                content,
                tool_calls,
                ..
            } => {
                transcript.push_str(&format!("[ASSISTANT]\n{content}\n"));
                for tc in tool_calls {
                    transcript.push_str(&format!("-> tool_call {}({})\n", tc.name, tc.arguments));
                }
                transcript.push('\n');
            }
            LlmMessage::Tool { name, content, .. } => {
                let clipped: String = content.chars().take(1200).collect();
                transcript.push_str(&format!("[TOOL {name}]\n{clipped}\n\n"));
            }
            LlmMessage::System { .. } => {}
        }
    }

    let summary_prompt = vec![
        LlmMessage::System {
            content: "Summarize the coding session state concisely. Preserve user goal, files modified, test outcomes, errors encountered, and pending next steps.".to_string(),
        },
        LlmMessage::User {
            content: format!("Please summarize this earlier conversation segment:\n\n{transcript}"),
        },
    ];

    let (tx, _rx) = mpsc::unbounded_channel();
    let resp = llm
        .complete_streaming(provider, &summary_prompt, &[], tx, cancel)
        .await
        .ok()?;
    let summary_text = resp.content.trim().to_string();
    if summary_text.is_empty() {
        return None;
    }

    let mut new_history = Vec::with_capacity(1 + history.len() - plan.split_idx);
    new_history.push(LlmMessage::User {
        content: format!("<compacted_context>\n{summary_text}\n</compacted_context>"),
    });
    new_history.extend(history.drain(plan.split_idx..));
    *history = new_history;

    let after_tokens = estimate_history_tokens(bootstrap, history);
    Some((before_tokens, after_tokens, summary_text))
}
