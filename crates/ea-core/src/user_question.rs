//! Structured interactive clarification tool (`ask_user_question`).
//!
//! Enables Requirements Analysts, Developers, and other interactive Bots to pause
//! after inspecting workspace code and ask the human 1-4 concise decision questions
//! with selectable choices (recommended option first) and built-in custom free-form input.

use std::collections::HashSet;

use ea_llm::ToolDefinition;
use ea_protocol::{UserQuestionAnswer, UserQuestionItem, UserQuestionOption, UserQuestionResponse};
use serde_json::{Value, json};
use xai_tool_types::serde_lenient::lenient_bool_from_json;

pub const ASK_USER_QUESTION_TOOL_NAME: &str = "ask_user_question";

pub const NO_INTERACTIVE_USER_TEXT: &str = "No interactive human user is attached to this automated or delegated run. Proceed using your recommended defaults, and record any explicit assumptions in your deliverable.";

pub fn definition() -> ToolDefinition {
    ToolDefinition {
        name: ASK_USER_QUESTION_TOOL_NAME.to_string(),
        description: "Ask the user 1-4 structured clarification questions with selectable options when a requirement is ambiguous or omits critical implementation decisions (such as edge cases, exception/error handling, permission boundaries, or data compatibility). Always inspect relevant workspace code/files first so you never ask questions that reading the codebase can answer, and skip this tool when the request is already unambiguous. Put your recommended option first (suffixed with '(Recommended)' or '(推荐)') and do not add a placeholder 'Other' option because the client automatically provides a custom free-form input box.".to_string(),
        parameters: json!({
            "type": "object",
            "required": ["questions"],
            "properties": {
                "questions": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 4,
                    "description": "1 to 4 focused decision questions grounded in your codebase inspection.",
                    "items": {
                        "type": "object",
                        "required": ["question", "options"],
                        "properties": {
                            "id": {
                                "type": "string",
                                "description": "Stable snake_case identifier for this question, e.g. 'conflict_policy'."
                            },
                            "header": {
                                "type": "string",
                                "description": "Short topic chip (<= 16 characters), e.g. '异常系处理' or 'Error Policy'."
                            },
                            "question": {
                                "type": "string",
                                "description": "Clear single-sentence question without 'select all that apply' boilerplate."
                            },
                            "multi_select": {
                                "type": "boolean",
                                "description": "Set true only when multiple options can be combined."
                            },
                            "options": {
                                "type": "array",
                                "minItems": 2,
                                "maxItems": 5,
                                "description": "2 to 4 concrete choices. Put the recommended option first; omit 'Other'.",
                                "items": {
                                    "type": "object",
                                    "required": ["label", "description"],
                                    "properties": {
                                        "label": {
                                            "type": "string",
                                            "description": "Concise option title (1-8 words), e.g. '返回 409 并保留草稿 (推荐)'."
                                        },
                                        "description": {
                                            "type": "string",
                                            "description": "One short sentence explaining the engineering impact or trade-off."
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }),
    }
}

fn is_placeholder_other_label(label: &str) -> bool {
    let trimmed = label
        .trim()
        .trim_end_matches(['.', '。', ':', '：', '…'])
        .trim()
        .to_ascii_lowercase();
    matches!(
        trimmed.as_str(),
        "other" | "others" | "custom" | "other (specify)" | "其他" | "其它" | "自定义" | "その他"
    )
}

fn slugify_id(raw: &str, fallback_index: usize) -> String {
    let slug: String = raw
        .trim()
        .chars()
        .take(48)
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let collapsed = slug
        .split('_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    if collapsed.is_empty() {
        format!("q_{fallback_index}")
    } else {
        collapsed
    }
}

fn derive_short_header(raw_header: Option<&str>, question: &str, index: usize) -> String {
    if let Some(h) = raw_header.map(str::trim).filter(|s| !s.is_empty()) {
        return h.chars().take(24).collect();
    }
    let cleaned = question.trim().trim_end_matches(['?', '？', '.', '。']);
    let preview: String = cleaned.chars().take(14).collect();
    if preview.is_empty() {
        format!("Q{index}")
    } else if cleaned.chars().count() > 14 {
        format!("{preview}…")
    } else {
        preview
    }
}

/// Validates and normalizes LLM-generated `ask_user_question` arguments, tolerating
/// common schema variations (`is_multi_select` / `multiSelect`, string option shorthands,
/// missing `id`/`header`, or redundant `"Other"` items).
pub fn parse_and_normalize_questions(args: &Value) -> Result<Vec<UserQuestionItem>, String> {
    let arr = args
        .get("questions")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "ask_user_question requires a non-empty `questions` array.".to_string())?;
    if arr.is_empty() {
        return Err("ask_user_question requires at least 1 question.".to_string());
    }

    let mut seen_ids = HashSet::new();
    let mut normalized = Vec::new();

    for (idx, item) in arr.iter().take(4).enumerate() {
        let obj = item
            .as_object()
            .ok_or_else(|| format!("questions[{idx}] must be a JSON object."))?;
        let question = obj
            .get("question")
            .or_else(|| obj.get("prompt"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("questions[{idx}].question must be a non-empty string."))?
            .to_string();

        let multi_select = obj
            .get("multi_select")
            .or_else(|| obj.get("is_multi_select"))
            .or_else(|| obj.get("multiSelect"))
            .and_then(|v| v.as_bool().or_else(|| lenient_bool_from_json(v)))
            .unwrap_or(false);

        let raw_opts = obj
            .get("options")
            .and_then(|v| v.as_array())
            .ok_or_else(|| format!("questions[{idx}].options must be an array of at least 2 choices."))?;

        let mut parsed_opts: Vec<UserQuestionOption> = Vec::new();
        let mut seen_labels = HashSet::new();
        for opt in raw_opts {
            let (label, description) = if let Some(s) = opt.as_str() {
                (s.trim().to_string(), String::new())
            } else if let Some(o) = opt.as_object() {
                let l = o
                    .get("label")
                    .or_else(|| o.get("title"))
                    .or_else(|| o.get("value"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                let d = o
                    .get("description")
                    .or_else(|| o.get("detail"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                (l, d)
            } else {
                continue;
            };
            if label.is_empty() || !seen_labels.insert(label.to_lowercase()) {
                continue;
            }
            parsed_opts.push(UserQuestionOption { label, description });
        }

        // Strip trailing placeholder "Other" option when at least 2 real options remain,
        // since the Desktop card automatically renders a custom input field.
        if parsed_opts.len() > 2 {
            let non_other_count = parsed_opts
                .iter()
                .filter(|o| !is_placeholder_other_label(&o.label))
                .count();
            if non_other_count >= 2 {
                parsed_opts.retain(|o| !is_placeholder_other_label(&o.label));
            }
        }
        parsed_opts.truncate(5);

        if parsed_opts.len() < 2 {
            return Err(format!(
                "questions[{idx}] must provide at least 2 distinct non-empty options."
            ));
        }

        let base_id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .map(|s| slugify_id(s, idx + 1))
            .unwrap_or_else(|| format!("q_{}", idx + 1));
        let mut unique_id = base_id.clone();
        let mut suffix = 2usize;
        while !seen_ids.insert(unique_id.clone()) {
            unique_id = format!("{base_id}_{suffix}");
            suffix += 1;
        }

        let header = derive_short_header(
            obj.get("header").and_then(|v| v.as_str()),
            &question,
            idx + 1,
        );

        normalized.push(UserQuestionItem {
            id: unique_id,
            header,
            question,
            multi_select,
            options: parsed_opts,
        });
    }

    Ok(normalized)
}

fn lookup_answer<'a>(
    q: &UserQuestionItem,
    index: usize,
    answers: &'a std::collections::BTreeMap<String, UserQuestionAnswer>,
) -> Option<&'a UserQuestionAnswer> {
    answers
        .get(&q.id)
        .or_else(|| answers.get(&q.question))
        .or_else(|| answers.get(&format!("q_{}", index + 1)))
}

/// Formats the structured user response as the tool return string visible to the LLM.
pub fn format_tool_result(
    questions: &[UserQuestionItem],
    response: &UserQuestionResponse,
) -> String {
    match response {
        UserQuestionResponse::Submitted { answers } => {
            let mut lines = vec!["User answered your clarification questions:".to_string()];
            for (idx, q) in questions.iter().enumerate() {
                let ans = lookup_answer(q, idx, answers);
                let labels: Vec<&str> = ans
                    .map(|a| {
                        a.selected_labels
                            .iter()
                            .map(String::as_str)
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                let custom = ans
                    .and_then(|a| a.custom_text.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());

                lines.push(format!("- [{}] {} (id={})", q.header, q.question, q.id));
                match (labels.is_empty(), custom) {
                    (false, Some(note)) => {
                        lines.push(format!("  Selected: {}", labels.join(", ")));
                        lines.push(format!("  Custom details: {note}"));
                    }
                    (false, None) => {
                        lines.push(format!("  Selected: {}", labels.join(", ")));
                    }
                    (true, Some(note)) => {
                        lines.push(format!("  Custom answer: {note}"));
                    }
                    (true, None) => {
                        let fallback = q
                            .options
                            .first()
                            .map(|o| o.label.as_str())
                            .unwrap_or("recommended default");
                        lines.push(format!(
                            "  No explicit selection (use recommended default: {fallback})"
                        ));
                    }
                }
            }
            lines.push(
                "Proceed with these confirmed user decisions. Ask another focused follow-up only if an answer introduced a new critical ambiguity; otherwise finalize your analysis or implementation.".to_string(),
            );
            lines.join("\n")
        }
        UserQuestionResponse::Skipped => {
            "User skipped the clarification questionnaire and asked you to proceed immediately with your recommended options and best engineering judgment. State the chosen defaults clearly.".to_string()
        }
        UserQuestionResponse::SupersededByChat => {
            "User replied directly in the chat conversation instead of submitting the questionnaire card. Read the user's latest chat message in the next step and follow their instructions.".to_string()
        }
    }
}

/// Formats a post-restart / post-timeout questionnaire submission into a clean user-turn continuation prompt.
pub fn format_fallback_user_turn_prompt(
    questions: &[UserQuestionItem],
    response: &UserQuestionResponse,
) -> Option<String> {
    match response {
        UserQuestionResponse::Submitted { answers } => {
            let mut lines = Vec::new();
            if questions.is_empty() {
                for (qid, ans) in answers {
                    let mut parts = Vec::new();
                    if !ans.selected_labels.is_empty() {
                        parts.push(ans.selected_labels.join(", "));
                    }
                    if let Some(note) = ans.custom_text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        parts.push(note.to_string());
                    }
                    if !parts.is_empty() {
                        lines.push(format!("- {qid}: {}", parts.join(" — ")));
                    }
                }
            } else {
                for (idx, q) in questions.iter().enumerate() {
                    if let Some(ans) = lookup_answer(q, idx, answers) {
                        let mut parts = Vec::new();
                        if !ans.selected_labels.is_empty() {
                            parts.push(ans.selected_labels.join(", "));
                        }
                        if let Some(note) = ans.custom_text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                            parts.push(note.to_string());
                        }
                        if !parts.is_empty() {
                            lines.push(format!("- [{}] {}: {}", q.header, q.question, parts.join(" — ")));
                        }
                    }
                }
            }
            if lines.is_empty() {
                Some("请按推荐方案继续完成需求分析或实现。".to_string())
            } else {
                Some(format!("针对上述确认项的回复如下：\n{}", lines.join("\n")))
            }
        }
        UserQuestionResponse::Skipped => {
            Some("跳过待确认问题，请直接采用推荐默认方案继续。".to_string())
        }
        UserQuestionResponse::SupersededByChat => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn normalizes_aliases_dedupes_ids_and_strips_placeholder_other() {
        let raw = json!({
            "questions": [
                {
                    "question": "当导入工号重复时应如何处理？",
                    "is_multi_select": "false",
                    "options": [
                        { "label": "拒绝整批并返回行号明细 (推荐)", "description": "保证事务原子性，不产生半导入脏数据" },
                        { "label": "跳过重复行继续导入", "description": "仅导入新员工并在结果中列出跳过项" },
                        { "label": "其他", "description": "自定义策略" }
                    ]
                }
            ]
        });
        let items = parse_and_normalize_questions(&raw).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "q_1");
        assert!(!items[0].multi_select);
        assert_eq!(items[0].options.len(), 2);
        assert_eq!(items[0].options[0].label, "拒绝整批并返回行号明细 (推荐)");
    }

    #[test]
    fn formats_submitted_answers_with_selected_and_custom_notes() {
        let questions = vec![UserQuestionItem {
            id: "error_policy".to_string(),
            header: "异常系处理".to_string(),
            question: "下游库存接口超时时如何降级？".to_string(),
            multi_select: false,
            options: vec![
                UserQuestionOption {
                    label: "快速失败返回 503 (推荐)".to_string(),
                    description: "防止超卖".to_string(),
                },
                UserQuestionOption {
                    label: "异步排队重试".to_string(),
                    description: "最终一致".to_string(),
                },
            ],
        }];
        let mut answers = BTreeMap::new();
        answers.insert(
            "error_policy".to_string(),
            UserQuestionAnswer {
                selected_labels: vec!["快速失败返回 503 (推荐)".to_string()],
                custom_text: Some("超时阈值设为 3 秒，同时记录告警指标".to_string()),
            },
        );
        let formatted = format_tool_result(&questions, &UserQuestionResponse::Submitted { answers });
        assert!(formatted.contains("快速失败返回 503 (推荐)"));
        assert!(formatted.contains("超时阈值设为 3 秒"));
    }
}
