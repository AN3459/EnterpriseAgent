use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use ea_protocol::{ProviderConfig, ProviderKind};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::LlmClient;
use crate::think_split::ThinkTagSplitter;
use crate::types::{LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk, ToolCallSpec, ToolDefinition};

pub struct OpenAiCompatClient {
    client: reqwest::Client,
}

impl Default for OpenAiCompatClient {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAiCompatClient {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            // Large local prefill on Mac Studio Qwen 3.8 Next can take time before first token.
            .read_timeout(Duration::from_secs(300))
            .build()
            .expect("reqwest client");
        Self { client }
    }
}

/// Builds the JSON payload sent to `/chat/completions`, enforcing DeepSeek's
/// multi-turn `reasoning_content` requirement whenever `tools` are present.
pub fn build_chat_completions_payload(
    config: &ProviderConfig,
    messages: &[LlmMessage],
    tools: &[ToolDefinition],
    stream: bool,
) -> Value {
    let has_tools = !tools.is_empty();
    let serialized_messages: Vec<Value> = messages
        .iter()
        .map(|msg| match msg {
            LlmMessage::System { content } => json!({
                "role": "system",
                "content": content,
            }),
            LlmMessage::User { content } => json!({
                "role": "user",
                "content": content,
            }),
            LlmMessage::Assistant {
                content,
                reasoning_content,
                tool_calls,
            } => {
                let mut obj = serde_json::Map::new();
                obj.insert("role".to_string(), Value::String("assistant".to_string()));
                obj.insert("content".to_string(), Value::String(content.clone()));

                // CRITICAL for DeepSeek thinking/reasoner models:
                // When tools are enabled, EVERY previous assistant turn MUST include `reasoning_content`.
                if has_tools || reasoning_content.is_some() {
                    obj.insert(
                        "reasoning_content".to_string(),
                        Value::String(reasoning_content.clone().unwrap_or_default()),
                    );
                }

                if !tool_calls.is_empty() {
                    let calls: Vec<Value> = tool_calls
                        .iter()
                        .map(|tc| {
                            json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": tc.arguments,
                                }
                            })
                        })
                        .collect();
                    obj.insert("tool_calls".to_string(), Value::Array(calls));
                }
                Value::Object(obj)
            }
            LlmMessage::Tool {
                tool_call_id,
                name,
                content,
            } => json!({
                "role": "tool",
                "tool_call_id": tool_call_id,
                "name": name,
                "content": content,
            }),
        })
        .collect();

    let mut body = serde_json::Map::new();
    body.insert("model".to_string(), Value::String(config.model.clone()));
    body.insert("messages".to_string(), Value::Array(serialized_messages));
    body.insert("stream".to_string(), Value::Bool(stream));
    body.insert(
        "max_tokens".to_string(),
        Value::Number(serde_json::Number::from(config.max_output_tokens)),
    );
    if stream {
        body.insert(
            "stream_options".to_string(),
            json!({ "include_usage": true }),
        );
    }
    if let Some(temp) = config.temperature
        && !config.model.contains("reasoner")
        && let Some(num) = serde_json::Number::from_f64(f64::from(temp))
    {
        body.insert("temperature".to_string(), Value::Number(num));
    }
    if has_tools {
        let serialized_tools: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect();
        body.insert("tools".to_string(), Value::Array(serialized_tools));
    }

    Value::Object(body)
}

#[derive(Default)]
struct PartialToolCall {
    id: String,
    name: String,
    arguments: String,
}

#[async_trait]
impl LlmClient for OpenAiCompatClient {
    async fn complete_streaming(
        &self,
        config: &ProviderConfig,
        messages: &[LlmMessage],
        tools: &[ToolDefinition],
        chunk_tx: mpsc::UnboundedSender<StreamChunk>,
        cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let api_key = config
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if config.kind == ProviderKind::DeepSeek && api_key.is_none() {
            return Err(LlmError::MissingApiKey(
                "DeepSeek (set api_key in GUI Settings or DEEPSEEK_API_KEY env)".to_string(),
            ));
        }

        let endpoint = format!("{}/chat/completions", config.base_url.trim_end_matches('/'));
        let payload = build_chat_completions_payload(config, messages, tools, true);

        let mut req = self.client.post(&endpoint).json(&payload);
        if let Some(key) = api_key {
            req = req.bearer_auth(key);
        }

        let response = tokio::select! {
            _ = cancel.cancelled() => return Err(LlmError::Cancelled),
            resp = req.send() => resp.map_err(|e| LlmError::Transport(e.to_string()))?,
        };

        let status = response.status();
        if !status.is_success() {
            let body = response
                .text()
                .await
                .unwrap_or_else(|_| "<unreadable error body>".to_string());
            return Err(LlmError::Http {
                status: status.as_u16(),
                body,
            });
        }

        let mut sse = response.bytes_stream().eventsource();
        let mut full_content = String::new();
        let mut full_reasoning = String::new();
        let mut tool_calls: BTreeMap<usize, PartialToolCall> = BTreeMap::new();
        let mut usage = LlmUsage::default();
        let mut think_splitter = ThinkTagSplitter::new();

        loop {
            let next_event = tokio::select! {
                _ = cancel.cancelled() => return Err(LlmError::Cancelled),
                ev = sse.next() => ev,
            };
            let Some(ev) = next_event else {
                break;
            };
            let ev = ev.map_err(|e| LlmError::Transport(format!("SSE error: {e}")))?;
            let data = ev.data.trim();
            if data == "[DONE]" {
                break;
            }
            if data.is_empty() {
                continue;
            }

            let val: Value = serde_json::from_str(data)
                .map_err(|e| LlmError::Protocol(format!("invalid SSE JSON chunk: {e}")))?;

            if let Some(u) = val.get("usage").filter(|u| u.is_object()) {
                usage.prompt_tokens = u
                    .get("prompt_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(usage.prompt_tokens);
                usage.completion_tokens = u
                    .get("completion_tokens")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(usage.completion_tokens);
                // DeepSeek reports `prompt_cache_hit_tokens`; OpenAI-compat uses `prompt_tokens_details.cached_tokens`.
                if let Some(hit) = u.get("prompt_cache_hit_tokens").and_then(|v| v.as_u64()) {
                    usage.cached_tokens = hit;
                } else if let Some(hit) = u
                    .get("prompt_tokens_details")
                    .and_then(|d| d.get("cached_tokens"))
                    .and_then(|v| v.as_u64())
                {
                    usage.cached_tokens = hit;
                }
            }

            let Some(choice) = val.get("choices").and_then(|c| c.get(0)) else {
                continue;
            };
            let Some(delta) = choice.get("delta") else {
                continue;
            };

            if let Some(rc) = delta.get("reasoning_content").and_then(|v| v.as_str())
                && !rc.is_empty()
            {
                full_reasoning.push_str(rc);
                let _ = chunk_tx.send(StreamChunk::Reasoning(rc.to_string()));
            }

            if let Some(txt) = delta.get("content").and_then(|v| v.as_str())
                && !txt.is_empty()
            {
                let (r_parts, t_parts) = think_splitter.push(txt);
                for r in r_parts {
                    full_reasoning.push_str(&r);
                    let _ = chunk_tx.send(StreamChunk::Reasoning(r));
                }
                for t in t_parts {
                    full_content.push_str(&t);
                    let _ = chunk_tx.send(StreamChunk::Text(t));
                }
            }

            if let Some(tc_arr) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                for tc in tc_arr {
                    let idx = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    let entry = tool_calls.entry(idx).or_default();
                    if let Some(id) = tc.get("id").and_then(|v| v.as_str())
                        && !id.is_empty()
                    {
                        entry.id = id.to_string();
                    }
                    if let Some(func) = tc.get("function") {
                        if let Some(name) = func.get("name").and_then(|v| v.as_str()) {
                            entry.name.push_str(name);
                        }
                        if let Some(args) = func.get("arguments").and_then(|v| v.as_str()) {
                            entry.arguments.push_str(args);
                        }
                    }
                }
            }
        }

        let (r_tail, t_tail) = think_splitter.finish();
        for r in r_tail {
            full_reasoning.push_str(&r);
            let _ = chunk_tx.send(StreamChunk::Reasoning(r));
        }
        for t in t_tail {
            full_content.push_str(&t);
            let _ = chunk_tx.send(StreamChunk::Text(t));
        }

        let finalized_calls: Vec<ToolCallSpec> = tool_calls
            .into_values()
            .enumerate()
            .map(|(fallback_idx, tc)| ToolCallSpec {
                id: if tc.id.is_empty() {
                    format!("call_{fallback_idx}")
                } else {
                    tc.id
                },
                name: tc.name,
                arguments: if tc.arguments.trim().is_empty() {
                    "{}".to_string()
                } else {
                    tc.arguments
                },
            })
            .collect();

        Ok(LlmResponse {
            content: full_content,
            reasoning_content: if full_reasoning.is_empty() {
                None
            } else {
                Some(full_reasoning)
            },
            tool_calls: finalized_calls,
            usage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_reasoning_content_on_every_assistant_turn_when_tools_present() {
        let cfg = ProviderConfig::deepseek_default();
        let messages = vec![
            LlmMessage::System {
                content: "sys".into(),
            },
            LlmMessage::User {
                content: "hi".into(),
            },
            LlmMessage::Assistant {
                content: "first reply".into(),
                reasoning_content: None,
                tool_calls: vec![],
            },
            LlmMessage::Assistant {
                content: "".into(),
                reasoning_content: Some("need to inspect dir".into()),
                tool_calls: vec![ToolCallSpec {
                    id: "call_1".into(),
                    name: "list_dir".into(),
                    arguments: "{}".into(),
                }],
            },
            LlmMessage::Tool {
                tool_call_id: "call_1".into(),
                name: "list_dir".into(),
                content: "README.md".into(),
            },
        ];
        let tools = vec![ToolDefinition {
            name: "list_dir".into(),
            description: "list".into(),
            parameters: json!({"type": "object"}),
        }];

        let payload = build_chat_completions_payload(&cfg, &messages, &tools, true);
        let arr = payload["messages"].as_array().unwrap();
        assert_eq!(arr[2]["reasoning_content"], "");
        assert_eq!(arr[3]["reasoning_content"], "need to inspect dir");
        assert_eq!(arr[3]["tool_calls"][0]["id"], "call_1");
    }
}
