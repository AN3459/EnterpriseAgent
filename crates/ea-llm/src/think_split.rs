/// Stateful streaming splitter for `<think>...</think>` blocks emitted by local
/// Qwen / vLLM / MLX servers inside `delta.content`.
///
/// Correctly handles tags split arbitrarily across SSE token boundaries (e.g. `"<thi"` + `"nk>"`).
#[derive(Debug, Default)]
pub struct ThinkTagSplitter {
    state: State,
    pending: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    LeadingDetect,
    InThink,
    InText,
}

const OPEN_TAG: &str = "<think>";
const CLOSE_TAG: &str = "</think>";

impl ThinkTagSplitter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Push a streaming delta string; returns `(reasoning_chunks, text_chunks)`.
    pub fn push(&mut self, delta: &str) -> (Vec<String>, Vec<String>) {
        let mut reasoning = Vec::new();
        let mut text = Vec::new();
        if delta.is_empty() {
            return (reasoning, text);
        }
        self.pending.push_str(delta);

        loop {
            match self.state {
                State::LeadingDetect => {
                    // Skip leading whitespace before deciding if this starts with <think>
                    let trimmed_start = self.pending.trim_start();
                    if trimmed_start.is_empty() {
                        break;
                    }
                    if trimmed_start.starts_with(OPEN_TAG) {
                        let offset = self.pending.len() - trimmed_start.len() + OPEN_TAG.len();
                        self.pending.drain(..offset);
                        self.state = State::InThink;
                        continue;
                    }
                    if OPEN_TAG.starts_with(trimmed_start) {
                        // Partial prefix of `<think>`, wait for more bytes.
                        break;
                    }
                    self.state = State::InText;
                    let out = std::mem::take(&mut self.pending);
                    if !out.is_empty() {
                        text.push(out);
                    }
                    break;
                }
                State::InThink => {
                    if let Some(pos) = self.pending.find(CLOSE_TAG) {
                        let before = self.pending[..pos].to_string();
                        if !before.is_empty() {
                            reasoning.push(before);
                        }
                        self.pending.drain(..pos + CLOSE_TAG.len());
                        // Trim a single newline immediately after </think>
                        if self.pending.starts_with("\r\n") {
                            self.pending.drain(..2);
                        } else if self.pending.starts_with('\n') {
                            self.pending.drain(..1);
                        }
                        self.state = State::InText;
                        continue;
                    }
                    // Emit safe prefix that cannot be part of a trailing `</think>` prefix
                    let safe_len = safe_emit_len(&self.pending, CLOSE_TAG);
                    if safe_len > 0 {
                        let emit = self.pending[..safe_len].to_string();
                        self.pending.drain(..safe_len);
                        reasoning.push(emit);
                    }
                    break;
                }
                State::InText => {
                    let out = std::mem::take(&mut self.pending);
                    if !out.is_empty() {
                        text.push(out);
                    }
                    break;
                }
            }
        }

        (reasoning, text)
    }

    /// Flush any remaining buffered bytes at end-of-stream.
    pub fn finish(&mut self) -> (Vec<String>, Vec<String>) {
        let mut reasoning = Vec::new();
        let mut text = Vec::new();
        let rest = std::mem::take(&mut self.pending);
        if rest.is_empty() {
            return (reasoning, text);
        }
        match self.state {
            State::InThink => reasoning.push(rest),
            State::LeadingDetect | State::InText => text.push(rest),
        }
        (reasoning, text)
    }
}

fn safe_emit_len(buf: &str, tag: &str) -> usize {
    let max_suffix = tag.len().saturating_sub(1).min(buf.len());
    for keep in (1..=max_suffix).rev() {
        let start = buf.len() - keep;
        if buf.is_char_boundary(start) && tag.starts_with(&buf[start..]) {
            return start;
        }
    }
    buf.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_think_across_arbitrary_token_boundaries() {
        let mut s = ThinkTagSplitter::new();
        let chunks = ["  <thi", "nk>step 1 ", "step 2</th", "ink>\nFinal ", "answer"];
        let mut r_all = String::new();
        let mut t_all = String::new();
        for c in chunks {
            let (r, t) = s.push(c);
            for item in r {
                r_all.push_str(&item);
            }
            for item in t {
                t_all.push_str(&item);
            }
        }
        let (r, t) = s.finish();
        for item in r {
            r_all.push_str(&item);
        }
        for item in t {
            t_all.push_str(&item);
        }
        assert_eq!(r_all, "step 1 step 2");
        assert_eq!(t_all, "Final answer");
    }

    #[test]
    fn passes_plain_text_without_think_tag() {
        let mut s = ThinkTagSplitter::new();
        let (r1, t1) = s.push("Hello ");
        let (r2, t2) = s.push("world");
        let (rf, tf) = s.finish();
        assert!(r1.is_empty() && r2.is_empty() && rf.is_empty());
        assert_eq!(
            format!("{}{}{}", t1.concat(), t2.concat(), tf.concat()),
            "Hello world"
        );
    }
}
