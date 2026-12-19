//! Recovery is scoped to one uncommitted model output, never to a tool batch.
//! Attempts still go through the ordinary context planner, budget and cancellation.
use ea_llm::{LlmError, LlmMessage};

#[derive(Default)]
pub(crate) struct ResponseRecovery {
    draft: String,
    consecutive: usize,
    total: usize,
    interrupted_tool: bool,
}

impl ResponseRecovery {
    pub fn reset_step(&mut self) {
        self.consecutive = 0;
        self.draft.clear();
        self.interrupted_tool = false;
    }

    pub fn active(&self) -> bool {
        self.consecutive != 0
    }

    pub fn continuing_text(&self) -> bool {
        !self.draft.is_empty()
    }

    pub fn retry(&mut self, error: &LlmError, partial: &str) -> bool {
        let LlmError::Protocol(reason) = error else {
            return false;
        };
        let allowed = match reason.as_str() {
            "output_truncated" | "tool_arguments_truncated" => 2,
            "incomplete_stream" | "empty_response" => 1,
            _ => return false,
        };
        if self.consecutive >= allowed || self.total >= 4 {
            return false;
        }
        self.total += 1;
        self.consecutive += 1;
        self.interrupted_tool = reason == "tool_arguments_truncated";
        if !partial.trim().is_empty() {
            self.draft.push_str(partial);
        }
        true
    }

    pub fn prepare(&self, messages: &mut Vec<LlmMessage>) {
        if !self.active() {
            return;
        }
        // Keep the recovery hint request-local. Neither hidden reasoning nor a
        // partial tool request is ever replayed or promoted into user history.
        if self.continuing_text() {
            let from = self
                .draft
                .ceil_char_boundary(self.draft.len().saturating_sub(2048));
            messages.push(LlmMessage::Assistant {
                content: self.draft[from..].to_owned(),
                reasoning_content: None,
                tool_calls: Vec::new(),
            });
        }
        let action = if self.interrupted_tool {
            "The last tool request was cut off and was NOT executed. Generate one complete, smaller call with valid arguments. Split large edits into small independent changes."
        } else if self.continuing_text() {
            "Continue only the missing text after the incomplete draft. Do not repeat its ending."
        } else {
            "The previous response ended before a usable answer. Skip extended planning. Take just the next small concrete step now, or give a concise final answer if the work is verified."
        };
        messages.push(LlmMessage::user(format!(
            "{action} Retain the original goal and latest corrections. Do not repeat completed actions. Use at most one small tool call and keep the response brief."
        )));
    }

    // A continuation may echo the draft's final paragraph. Compare only a
    // bounded suffix, without erasing a coincidental single punctuation mark.
    pub fn new_text<'a>(&self, text: &'a str) -> &'a str {
        if self.draft.is_empty() {
            return text;
        }
        let max = text.len().min(self.draft.len()).min(2048);
        for size in (1..=max).rev() {
            if (size >= 12 || (size == self.draft.len() && size >= 4))
                && text.is_char_boundary(size)
                && self.draft.ends_with(&text[..size])
            {
                return &text[size..];
            }
        }
        text
    }

    pub fn finish(&mut self, content: String) -> String {
        let result = if self.continuing_text() {
            format!("{}{}", self.draft, self.new_text(&content))
        } else {
            content
        };
        self.reset_step();
        result
    }
}

#[test]
fn unicode_continuations_are_scoped_to_one_step() {
    let mut state = ResponseRecovery::default();
    let cut = LlmError::Protocol("output_truncated".into());
    assert!(state.retry(&cut, "开头。最后四字"));
    assert_eq!(
        state.finish("最后四字。结束".into()),
        "开头。最后四字。结束"
    );
    assert!(!state.active());
    assert!(state.retry(&cut, "draft"));
    state.reset_step();
    assert_eq!(state.finish("new".into()), "new");
    assert!(!state.retry(&LlmError::Cancelled, ""));
}

#[test]
fn retries_across_tool_steps_share_a_hard_cap() {
    let mut state = ResponseRecovery::default();
    let cut = LlmError::Protocol("output_truncated".into());
    for _ in 0..4 {
        assert!(state.retry(&cut, "x"));
        assert_eq!(state.finish("xyz".into()), "xxyz");
    }
    assert!(!state.retry(&cut, ""));
}
