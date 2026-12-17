//! `/btw` zero-tool side-call helpers, `ChatStateActor` conversation bridge, and
//! `xai-compaction-transcript` Markdown segment archiving.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::Utc;
use ea_llm::LlmMessage;
use xai_compaction_transcript::{
    COMPACTION_DIR, CompactionDetail, INDEX_FILE, INDEX_HEADER, extract_keywords,
    parse_segment_index, render_index_row, render_segment_md, segment_filename,
};
use xai_grok_sampling_types::{AssistantItem, ConversationItem, ToolCall};

/// Instruction injected on ephemeral `/btw` side-call prompts so the model answers immediately
/// from existing session context and live status without calling tools or interrupting active work.
pub const SIDE_QUESTION_INSTRUCTION: &str = "This is a side question from the user. \
You must answer this question directly in a single response.\n\n\
IMPORTANT CONTEXT:\n\
- You are a separate, lightweight agent spawned to answer this one question\n\
- The main agent is NOT interrupted - it continues working independently in the background\n\
- You share the conversation context but are a completely separate instance\n\
- Do NOT reference being interrupted or what you were \"previously doing\" - that framing is incorrect\n\n\
CRITICAL CONSTRAINTS:\n\
- Do NOT call any tools, respond with plain text only\n\
- A tool call cannot help you: nothing runs on the host and you get no turn in which to read a result\n\
- This is a one-off response - there will be no follow-up turns\n\
- You can ONLY provide information based on the conversation context, live task status provided below, and any images attached to this side question\n\
- NEVER say things like \"Let me try...\", \"I'll now...\", \"Let me check...\", or promise to take any action\n\
- If you don't know the answer, say so - do not offer to look it up or investigate\n\n\
Simply answer the question with the information you have.";

/// Strips any incomplete trailing tool run (`LlmMessage::Tool` results or `LlmMessage::Assistant`
/// with pending `tool_calls`) from a snapshot so `/btw` requests end cleanly on a valid boundary.
pub fn pop_trailing_tool_run(messages: &mut Vec<LlmMessage>) {
    while let Some(last) = messages.last() {
        let remove = match last {
            LlmMessage::Tool { .. } => true,
            LlmMessage::Assistant { tool_calls, .. } => !tool_calls.is_empty(),
            LlmMessage::System { .. } | LlmMessage::User { .. } => false,
        };
        if !remove {
            break;
        }
        messages.pop();
    }
}

/// Converts a core `LlmMessage` into an `xai_grok_sampling_types::ConversationItem` for
/// `ChatStateActor` tracking and `xai-compaction-transcript` Markdown rendering.
pub fn llm_message_to_conversation_item(msg: &LlmMessage) -> ConversationItem {
    match msg {
        LlmMessage::System { content } => ConversationItem::system(content.as_str()),
        LlmMessage::User { content, .. } => ConversationItem::user(content.as_str()),
        LlmMessage::Assistant {
            content,
            tool_calls,
            ..
        } => {
            if tool_calls.is_empty() {
                ConversationItem::assistant(content.as_str())
            } else {
                ConversationItem::Assistant(AssistantItem {
                    content: Arc::<str>::from(content.as_str()),
                    tool_calls: tool_calls
                        .iter()
                        .map(|tc| ToolCall {
                            id: Arc::<str>::from(tc.id.as_str()),
                            name: tc.name.clone(),
                            arguments: Arc::<str>::from(tc.arguments.as_str()),
                        })
                        .collect(),
                    model_id: None,
                    model_fingerprint: None,
                    reasoning_effort: None,
                })
            }
        }
        LlmMessage::Tool {
            tool_call_id,
            content,
            ..
        } => ConversationItem::tool_result(tool_call_id.as_str(), content.as_str()),
    }
}

pub fn llm_messages_to_conversation_items(messages: &[LlmMessage]) -> Vec<ConversationItem> {
    messages.iter().map(llm_message_to_conversation_item).collect()
}

/// Archives a compacted slice of conversation messages into `<session_dir>/compaction/segment_NNN.md`
/// and appends an indexed row to `<session_dir>/compaction/INDEX.md`.
pub fn archive_compacted_segment(
    session_dir: &Path,
    compacted_messages: &[LlmMessage],
    summary: &str,
) -> std::io::Result<PathBuf> {
    let dir = session_dir.join(COMPACTION_DIR);
    std::fs::create_dir_all(&dir)?;

    let mut max_idx = 0u64;
    for entry in std::fs::read_dir(&dir)?.flatten() {
        if let Some(name) = entry.file_name().to_str()
            && let Some(idx) = parse_segment_index(name)
        {
            max_idx = max_idx.max(idx);
        }
    }
    let next_idx = max_idx + 1;
    let items = llm_messages_to_conversation_items(compacted_messages);
    let ts = Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let md = render_segment_md(&items, summary, next_idx, CompactionDetail::Balanced, &ts);
    let seg_path = dir.join(segment_filename(next_idx));
    // Store a reversible snapshot separately from the lossy human-readable index.
    let mut raw=tempfile::NamedTempFile::new_in(&dir)?;
    let mut safe=compacted_messages.to_vec();
    for message in &mut safe {
        if let LlmMessage::Assistant{reasoning_content,..}=message {*reasoning_content=None;}
    }
    serde_json::to_writer(&mut raw,&safe)?;
    raw.as_file().sync_all()?;
    let mut rendered=tempfile::NamedTempFile::new_in(&dir)?;
    rendered.write_all(md.as_bytes())?;
    rendered.as_file().sync_all()?;
    rendered.persist_noclobber(&seg_path)?;
    raw.persist_noclobber(seg_path.with_extension("json"))?;

    let index_path = dir.join(INDEX_FILE);
    let needs_header = !index_path.exists()
        || std::fs::metadata(&index_path)
            .map(|m| m.len() == 0)
            .unwrap_or(true);
    let keywords = extract_keywords(summary);
    let row = render_index_row(next_idx, items.len(), md.len(), &keywords);
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&index_path)?;
    if needs_header {
        f.write_all(INDEX_HEADER.as_bytes())?;
    }
    f.write_all(row.as_bytes())?;
    f.sync_all()?;
    Ok(seg_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ea_llm::ToolCallSpec;

    #[test]
    fn pop_trailing_tool_run_strips_incomplete_tail_but_keeps_completed_turns() {
        let mut msgs = vec![
            LlmMessage::user("first question"),
            LlmMessage::Assistant {
                content: "done".into(),
                reasoning_content: None,
                tool_calls: vec![],
            },
            LlmMessage::user("run slow check"),
            LlmMessage::Assistant {
                content: "".into(),
                reasoning_content: None,
                tool_calls: vec![ToolCallSpec {
                    id: "tc_1".into(),
                    name: "run_shell".into(),
                    arguments: "{}".into(),
                }],
            },
            LlmMessage::Tool {
                tool_call_id: "tc_1".into(),
                name: "run_shell".into(),
                content: "partial output".into(),
            },
        ];
        pop_trailing_tool_run(&mut msgs);
        assert_eq!(msgs.len(), 3);
        assert!(matches!(msgs.last(), Some(LlmMessage::User { .. })));
    }

    #[test]
    fn archive_compacted_segment_writes_segment_and_index_rows() {
        let dir = tempfile::tempdir().unwrap();
        let slice = vec![
            LlmMessage::user("Analyze repository dependencies"),
            LlmMessage::Assistant {
                content: "Found outdated Cargo.lock entries.".into(),
                reasoning_content: None,
                tool_calls: vec![],
            },
        ];
        let seg1 = archive_compacted_segment(dir.path(), &slice, "Audited Cargo dependencies").unwrap();
        assert!(seg1.ends_with("compaction/segment_001.md"));
        let seg1_text = std::fs::read_to_string(&seg1).unwrap();
        assert!(seg1_text.contains("Audited Cargo dependencies"));
        assert!(seg1_text.contains("Analyze repository dependencies"));

        let seg2 = archive_compacted_segment(dir.path(), &slice, "Patched vulnerability").unwrap();
        assert!(seg2.ends_with("compaction/segment_002.md"));
        let index = std::fs::read_to_string(dir.path().join("compaction/INDEX.md")).unwrap();
        assert!(index.contains("segment_001.md"));
        assert!(index.contains("segment_002.md"));
    }
}
