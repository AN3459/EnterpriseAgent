use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use ea_protocol::{ProviderConfig, ProviderKind};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use xai_circuit_breaker::{
    BreakerConfig, CircuitBreakerRegistry, Outcome, default_failure_codes,
};
use xai_grok_auth::HttpAuth;
use xai_grok_sampler::retry::{
    RATE_LIMIT_RETRY_THRESHOLD, RetryDecision, classify_error, resolve_max_retries,
};
use xai_grok_sampling_types::SamplingError;

use crate::LlmClient;
use crate::think_split::ThinkTagSplitter;
use crate::types::{
    LlmError, LlmImageRef, LlmMessage, LlmResponse, LlmUsage, StreamChunk, ToolCallSpec,
    ToolDefinition,
};

const MAX_VISION_IMAGES: usize = 6;
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
// DeepSeek caps the JSON body at 48 MiB. Leave room for the base64 expansion and the text context.
const DEEPSEEK_IMAGE_BUDGET: u64 = 32 * 1024 * 1024;
const DEEPSEEK_FLASH: &str = "deepseek-flash";
const TEXT_ONLY_NOTE: &str = "\n\n<image_notice>This model endpoint only accepts text. The image pixels were not sent; use any accompanying descriptions or file metadata and explain the limitation if relevant.</image_notice>";

/// The two legacy Cloud aliases serialize to the same model. On a retry
/// after exhausted reasoning, request a direct answer from that model.
/// Never change endpoints, budgets or the configured model on a private host.
pub fn direct_response_config(provider: &ProviderConfig) -> ProviderConfig {
    let mut retry = provider.clone();
    if is_official_deepseek(provider)
        && matches!(provider.model.as_str(), "deepseek-reasoner" | DEEPSEEK_FLASH)
    {
        retry.model = "deepseek-chat".into();
    }
    retry
}

fn is_official_deepseek(config: &ProviderConfig) -> bool {
    config.kind == ProviderKind::DeepSeek
        && reqwest::Url::parse(&config.base_url).is_ok_and(|url| {
            url.scheme() == "https"
                && url.host_str() == Some("api.deepseek.com")
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && matches!(url.path().trim_end_matches('/'), "" | "/v1" | "/beta")
        })
}

fn allows_vision(kind: ProviderKind, model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    kind != ProviderKind::DeepSeek
        || matches!(model.as_str(), DEEPSEEK_FLASH | "deepseek-v4-flash")
        || model.contains("vl")
        || model.contains("vision")
}

fn encode_image(image: &LlmImageRef, remaining_bytes: u64) -> Option<(Value, u64)> {
    let limit = MAX_IMAGE_BYTES.min(remaining_bytes);
    let metadata = std::fs::symlink_metadata(&image.storage_path).ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut data = Vec::with_capacity(metadata.len() as usize);
    File::open(&image.storage_path)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut data)
        .ok()?;
    if (data.len() as u64) > limit {
        return None;
    }
    let (payload_bytes, mime) = if xai_grok_image::needs_endpoint_transcode(&data) {
        xai_grok_image::validate_image_bytes(&data).ok()?;
        let transcoded = xai_grok_image::transcode_to_endpoint_png(&data)?.ok()?;
        if (transcoded.len() as u64) > limit {
            return None;
        }
        (transcoded, "image/png")
    } else {
        if !xai_grok_image::image_structurally_complete(&data) {
            return None;
        }
        let (_w, _h, detected_mime) = xai_grok_image::validate_image_bytes(&data).ok()?;
        (data, detected_mime)
    };
    let encoded_len = payload_bytes.len() as u64;
    let url = format!("data:{mime};base64,{}", STANDARD.encode(payload_bytes));
    Some((
        json!({ "type": "image_url", "image_url": { "url": url } }),
        encoded_len,
    ))
}

fn shared_http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        xai_grok_extra_ca::build_reqwest_client(|b| {
            b.connect_timeout(Duration::from_secs(15))
                // Large local prefill on Mac Studio Qwen 3.8 Next can take time before first token.
                .read_timeout(Duration::from_secs(300))
        })
        .expect("reqwest client")
    })
}

struct BearerHttpAuth {
    token: Option<String>,
}

impl HttpAuth for BearerHttpAuth {
    fn apply(&self, builder: reqwest::RequestBuilder, _base_url: &str) -> reqwest::RequestBuilder {
        match self.token.as_deref() {
            Some(tok) => builder.bearer_auth(tok),
            None => builder,
        }
    }
}

/// Detects repeated text blocks in SSE output to halt runaway doom-loops cleanly.
struct LocalDoomLoopDetector {
    recent_lines: std::collections::VecDeque<String>,
    pending_line: String,
    triggered: bool,
}

impl LocalDoomLoopDetector {
    fn new() -> Self {
        Self {
            recent_lines: std::collections::VecDeque::with_capacity(8),
            pending_line: String::new(),
            triggered: false,
        }
    }

    fn push_delta(&mut self, delta: &str) -> bool {
        if self.triggered {
            return true;
        }
        for ch in delta.chars() {
            if ch == '\n' {
                let line = std::mem::take(&mut self.pending_line).trim().to_string();
                if line.len() >= 32 {
                    self.recent_lines.push_back(line);
                    if self.recent_lines.len() > 8 {
                        self.recent_lines.pop_front();
                    }
                    if self.recent_lines.len() >= 6 {
                        let tail = self.recent_lines.back();
                        let repeats = self
                            .recent_lines
                            .iter()
                            .rev()
                            .take(6)
                            .filter(|l| Some(*l) == tail)
                            .count();
                        if repeats >= 6 {
                            self.triggered = true;
                            return true;
                        }
                    }
                }
            } else {
                self.pending_line.push(ch);
            }
        }
        false
    }
}

pub struct OpenAiCompatClient {
    client: reqwest::Client,
    breakers: Arc<CircuitBreakerRegistry>,
    max_retries_override: Option<u32>,
}

impl Default for OpenAiCompatClient {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenAiCompatClient {
    pub fn new() -> Self {
        Self {
            client: shared_http_client().clone(),
            breakers: Arc::new(CircuitBreakerRegistry::new(BreakerConfig {
                failure_codes: default_failure_codes(),
                min_samples: 4,
                error_rate_threshold: 0.75,
                open_duration: Duration::from_secs(15),
                ..BreakerConfig::server()
            })),
            max_retries_override: None,
        }
    }

    pub fn with_breaker_and_retries(
        breaker_config: BreakerConfig,
        max_retries_override: Option<u32>,
    ) -> Self {
        Self {
            client: shared_http_client().clone(),
            breakers: Arc::new(CircuitBreakerRegistry::new(breaker_config)),
            max_retries_override,
        }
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
    build_chat_completions_payload_with_options(config, messages, tools, stream, true)
}

pub fn build_chat_completions_payload_with_options(
    config: &ProviderConfig,
    messages: &[LlmMessage],
    tools: &[ToolDefinition],
    stream: bool,
    include_vision: bool,
) -> Value {
    build_payload(config, messages, tools, stream, include_vision).0
}

fn build_payload(
    config: &ProviderConfig,
    messages: &[LlmMessage],
    tools: &[ToolDefinition],
    stream: bool,
    include_vision: bool,
) -> (Value, bool) {
    let official_deepseek = is_official_deepseek(config);
    // Normalize retired names only for DeepSeek Cloud. Private gateways may still serve them.
    let thinking = if official_deepseek {
        match config.model.as_str() {
            "deepseek-chat" => Some("disabled"),
            "deepseek-reasoner" => Some("enabled"),
            _ => None,
        }
    } else {
        None
    };
    let model = if thinking.is_some() {
        DEEPSEEK_FLASH
    } else {
        &config.model
    };
    let include_vision = include_vision && allows_vision(config.kind, model);
    let has_tools = !tools.is_empty();
    let image_note_at = (!include_vision)
        .then(|| {
            messages.iter().rposition(
                |msg| matches!(msg, LlmMessage::User { images, .. } if !images.is_empty()),
            )
        })
        .flatten();
    let mut remaining_images = if include_vision { MAX_VISION_IMAGES } else { 0 };
    let mut remaining_bytes = if official_deepseek {
        DEEPSEEK_IMAGE_BUDGET
    } else {
        u64::MAX
    };
    let mut serialized_messages: Vec<Value> = messages
        .iter()
        .enumerate()
        .rev()
        .map(|(index, msg)| match msg {
            LlmMessage::System { content } => json!({
                "role": "system",
                "content": content,
            }),
            LlmMessage::User { content, images } => {
                let mut parts = Vec::new();
                for image in images.iter().rev() {
                    if remaining_images == 0 {
                        break;
                    }
                    if let Some((part, bytes)) = encode_image(image, remaining_bytes) {
                        parts.push(part);
                        remaining_images -= 1;
                        remaining_bytes -= bytes;
                    }
                }
                let annotated;
                let content = if include_vision && index+1==messages.len() && !parts.is_empty() && parts.len()<images.len(){
                    annotated=format!("{content}\n<image_notice>Only {} of {} images available. Do not claim verification of omitted attachments.</image_notice>",parts.len(),images.len());
                    &annotated
                }else{content};
                let content = if !parts.is_empty() {
                    parts.push(json!({ "type": "text", "text": content }));
                    parts.reverse();
                    Value::Array(parts)
                } else if image_note_at == Some(index) {
                    Value::String(format!("{content}{TEXT_ONLY_NOTE}"))
                } else {
                    Value::String(content.clone())
                };
                json!({ "role": "user", "content": content })
            }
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
    serialized_messages.reverse();

    let mut body = serde_json::Map::new();
    body.insert("model".to_string(), Value::String(model.to_string()));
    if let Some(thinking) = thinking {
        body.insert("thinking".to_string(), json!({ "type": thinking }));
    }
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

    (
        Value::Object(body),
        include_vision && remaining_images < MAX_VISION_IMAGES,
    )
}

#[derive(Default)]
struct PartialToolCall {
    id: String,
    name: String,
    arguments: String,
}

#[async_trait]
impl LlmClient for OpenAiCompatClient {
    fn marks_attempts(&self) -> bool {
        true
    }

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
        let breaker = self.breakers.get(config.base_url.trim_end_matches('/'));
        let auth = BearerHttpAuth {
            token: api_key.map(ToOwned::to_owned),
        };
        let max_retries = self
            .max_retries_override
            .unwrap_or_else(|| resolve_max_retries(None).min(4));

        let mut include_vision = true;
        let mut attempt: u32 = 0;
        let response = loop {
            if let Some(ref cb) = breaker
                && let Err(open) = cb.check()
            {
                return Err(LlmError::Transport(format!(
                    "circuit breaker open for {}: {open}",
                    config.base_url
                )));
            }

            let (payload, has_images) =
                build_payload(config, messages, tools, true, include_vision);
            let req = auth.apply(self.client.post(&endpoint).json(&payload), &config.base_url);
            drop(payload);
            crate::accounting::sent()?;
            let send_res = tokio::select! {
                _ = cancel.cancelled() => return Err(LlmError::Cancelled),
                resp = req.send() => resp,
            };

            let response = match send_res {
                Ok(resp) => resp,
                Err(err) => {
                    let is_timeout = err.is_timeout();
                    let sampling_err = SamplingError::Http(err);
                    if let Some(ref cb) = breaker {
                        cb.record(Outcome::Failure);
                    }
                    match classify_error(
                        &sampling_err,
                        attempt,
                        max_retries,
                        RATE_LIMIT_RETRY_THRESHOLD,
                    ) {
                        RetryDecision::Retry { backoff }
                        | RetryDecision::RetryWithBackoff { backoff, .. }
                        | RetryDecision::RetryWithClientRebuild { backoff }
                            if attempt < max_retries && !is_timeout =>
                        {
                            attempt += 1;
                            let sleep_dur = backoff.min(Duration::from_secs(5));
                            tokio::select! {
                                _ = cancel.cancelled() => return Err(LlmError::Cancelled),
                                _ = tokio::time::sleep(sleep_dur) => continue,
                            }
                        }
                        _ => return Err(LlmError::Transport(sampling_err.to_string())),
                    }
                }
            };

            let status = response.status();
            if status.is_success() {
                break response;
            }
            if has_images && matches!(status.as_u16(), 400 | 422) {
                include_vision = false;
                continue;
            }

            let retry_after_secs = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok());
            let should_retry = response
                .headers()
                .get("x-should-retry")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<bool>().ok());
            let body = response
                .text()
                .await
                .unwrap_or_else(|_| "<unreadable error body>".to_string());
            let sampling_err = SamplingError::Api {
                status,
                message: body.clone(),
                model_metadata: None,
                retry_after_secs,
                should_retry,
                error_code: None,
            };
            if let Some(ref cb) = breaker
                && cb.is_failure_status(status.as_u16())
            {
                cb.record(Outcome::Failure);
            }
            match classify_error(
                &sampling_err,
                attempt,
                max_retries,
                max_retries.max(RATE_LIMIT_RETRY_THRESHOLD),
            ) {
                RetryDecision::RetryWithImageStrip if has_images => {
                    include_vision = false;
                    continue;
                }
                RetryDecision::Retry { backoff }
                | RetryDecision::RetryWithBackoff { backoff, .. }
                | RetryDecision::RetryWithClientRebuild { backoff }
                    if attempt < max_retries =>
                {
                    attempt += 1;
                    let sleep_dur = backoff.min(Duration::from_secs(5));
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(LlmError::Cancelled),
                        _ = tokio::time::sleep(sleep_dur) => continue,
                    }
                }
                _ => {
                    return Err(LlmError::Http {
                        status: status.as_u16(),
                        body,
                    });
                }
            }
        };

        let mut sse = response.bytes_stream().eventsource();
        let mut full_content = String::new();
        let mut full_reasoning = String::new();
        let mut tool_calls: BTreeMap<usize, PartialToolCall> = BTreeMap::new();
        let mut usage = LlmUsage::default();
        let mut think_splitter = ThinkTagSplitter::new();
        let mut doom_loop = LocalDoomLoopDetector::new();

        let mut done=false;
        let mut finish=None;
        loop {
            let next_event = tokio::select! {
                _ = cancel.cancelled() => return Err(LlmError::Cancelled),
                ev = sse.next() => ev,
            };
            let Some(ev) = next_event else {
                break;
            };
            let ev = ev.map_err(|e| {
                tracing::debug!(error = %e, "interrupted SSE stream");
                LlmError::Protocol("incomplete_stream".into())
            })?;
            let data = ev.data.trim();
            if data == "[DONE]" {
                done=true;
                break;
            }
            if data.is_empty() {
                continue;
            }

            let val: Value = serde_json::from_str(data)
                .map_err(|e| LlmError::Protocol(format!("invalid SSE JSON chunk: {e}")))?;

            if val.get("error").is_some_and(|error| !error.is_null()) {
                return Err(LlmError::Protocol("provider_stream_error".into()));
            }
            if let Some(u) = val.get("usage").filter(|u| u.is_object()) {
                crate::accounting::reported(u);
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
            if let Some(reason)=choice.get("finish_reason").and_then(Value::as_str){
                if finish.as_deref().is_some_and(|prior|prior!=reason){return Err(LlmError::Protocol("conflicting_finish".into()));}
                finish=Some(reason.to_owned());
            }
            let Some(delta) = choice.get("delta") else {
                continue;
            };

            if let Some(rc) = ["reasoning_content", "reasoning"].into_iter()
                .filter_map(|field| delta.get(field).and_then(Value::as_str))
                .find(|value| !value.is_empty())
            {
                full_reasoning.push_str(rc);
                crate::accounting::fragment(crate::accounting::Fragment::Reasoning, rc.len());
                let _ = chunk_tx.send(StreamChunk::Reasoning(rc.to_string()));
            }

            if let Some(txt) = delta.get("content").and_then(|v| v.as_str())
                && !txt.is_empty()
            {
                let (r_parts, t_parts) = think_splitter.push(txt);
                for r in r_parts {
                    full_reasoning.push_str(&r);
                    crate::accounting::fragment(crate::accounting::Fragment::Reasoning, r.len());
                    let _ = chunk_tx.send(StreamChunk::Reasoning(r));
                }
                for t in t_parts {
                    full_content.push_str(&t);
                    crate::accounting::fragment(crate::accounting::Fragment::Text, t.len());
                    let _ = chunk_tx.send(StreamChunk::Text(t.clone()));
                    if doom_loop.push_delta(&t) {
                        let note = "\n\n[Generation stopped: repetitive output loop detected.]";
                        full_content.push_str(note);
                        let _ = chunk_tx.send(StreamChunk::Text(note.to_string()));
                        break;
                    }
                }
                if doom_loop.triggered {
                    break;
                }
            }

            if let Some(tc_arr) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                for tc in tc_arr {
                    crate::accounting::fragment(crate::accounting::Fragment::Tool, tc.to_string().len());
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
            crate::accounting::fragment(crate::accounting::Fragment::Reasoning, r.len());
            let _ = chunk_tx.send(StreamChunk::Reasoning(r));
        }
        for t in t_tail {
            full_content.push_str(&t);
            crate::accounting::fragment(crate::accounting::Fragment::Text, t.len());
            let _ = chunk_tx.send(StreamChunk::Text(t));
        }

        match finish.as_deref() {
            Some("length") => return Err(LlmError::Protocol(if tool_calls.is_empty() {"output_truncated"} else {"tool_arguments_truncated"}.into())),
            Some("tool_calls") if tool_calls.is_empty()=>return Err(LlmError::Protocol("missing_tool_call".into())),
            Some("stop" | "tool_calls")=>{},
            None if done=>{},
            None=>return Err(LlmError::Protocol("incomplete_stream".into())),
            _=>return Err(LlmError::Protocol("generation_blocked".into())),
        }
        if doom_loop.triggered || tool_calls.values().any(|tc|tc.name.is_empty() || !serde_json::from_str::<Value>(&tc.arguments).is_ok_and(|args|args.is_object())) {
            return Err(LlmError::Protocol("invalid_generation".into()));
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
                arguments: tc.arguments,
            })
            .collect();

        if let Some(ref cb) = breaker {
            cb.record(Outcome::Success);
        }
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
    use std::path::Path;

    #[test]
    fn direct_retry_keeps_wire_model_and_respects_custom_gateways() {
        let mut config = ProviderConfig::deepseek_default();
        config.model = "deepseek-reasoner".into();
        let first = build_chat_completions_payload(&config, &[], &[], true);
        let retry = direct_response_config(&config);
        let second = build_chat_completions_payload(&retry, &[], &[], true);
        assert_eq!(first["model"], second["model"]);
        assert_eq!(first["thinking"]["type"], "enabled");
        assert_eq!(second["thinking"]["type"], "disabled");
        assert_eq!(first["max_tokens"], second["max_tokens"]);
        config.model = DEEPSEEK_FLASH.into();
        let direct = build_chat_completions_payload(&direct_response_config(&config), &[], &[], true);
        assert_eq!(direct["model"], DEEPSEEK_FLASH);
        assert_eq!(direct["thinking"]["type"], "disabled");
        config.model = "deepseek-reasoner".into();
        config.base_url = "https://private.example/v1".into();
        assert_eq!(direct_response_config(&config).model, config.model);
    }

    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

    fn png_attachment(path: &Path) -> LlmImageRef {
        std::fs::write(path, STANDARD.decode(PNG).unwrap()).unwrap();
        LlmImageRef {
            attachment_id: "att_pixel".into(),
            filename: "pixel.png".into(),
            mime_type: "image/png".into(),
            storage_path: path.to_string_lossy().into_owned(),
        }
    }

    #[test]
    fn vision_payload_preserves_text_requests_and_decodes_to_original_bytes() {
        let workspace = tempfile::tempdir().unwrap();
        let image = png_attachment(&workspace.path().join("pixel.png"));
        let prior: LlmMessage =
            serde_json::from_value(json!({"role": "user", "content": "old"})).unwrap();
        assert_eq!(
            serde_json::to_value(&prior).unwrap(),
            json!({"role": "user", "content": "old"})
        );
        let vision = LlmMessage::user_with_images("inspect", vec![image.clone()]);
        let persisted = serde_json::to_string(&vision).unwrap();
        assert!(persisted.contains("att_pixel"));
        assert!(!persisted.contains(PNG));

        let messages = [prior, vision];
        let mut provider = ProviderConfig::mock_default();
        provider.kind = ProviderKind::OpenAiCompat;
        let payload = build_chat_completions_payload(&provider, &messages, &[], true);
        assert_eq!(payload["messages"][0]["content"], "old");
        assert_eq!(
            payload["messages"][1]["content"],
            json!([
                { "type": "text", "text": "inspect" },
                { "type": "image_url", "image_url": { "url": format!("data:image/png;base64,{PNG}") } },
            ])
        );

        provider.kind = ProviderKind::DeepSeek;
        provider.model = "deepseek-reasoner".into();
        let payload = build_chat_completions_payload(&provider, &messages, &[], true);
        assert_eq!(payload["messages"][0]["content"], "old");
        assert_eq!(
            payload["messages"][1]["content"],
            format!("inspect{TEXT_ONLY_NOTE}")
        );
        provider.model = "deepseek-VL".into();
        let payload = build_chat_completions_payload(&provider, &messages, &[], true);
        assert!(payload["messages"][1]["content"].is_array());
    }

    #[test]
    fn official_legacy_deepseek_models_send_pixels_and_preserve_thinking_modes() {
        let workspace = tempfile::tempdir().unwrap();
        let messages = [
            LlmMessage::user_with_images(
                "这张图里有什么",
                vec![png_attachment(&workspace.path().join("pixel.png"))],
            ),
            LlmMessage::user("What about the colors?"),
        ];
        let mut provider = ProviderConfig::deepseek_default();
        for (legacy_model, thinking) in [
            ("deepseek-reasoner", "enabled"),
            ("deepseek-chat", "disabled"),
        ] {
            provider.model = legacy_model.into();
            let payload = build_chat_completions_payload(&provider, &messages, &[], true);
            assert_eq!(payload["model"], DEEPSEEK_FLASH);
            assert_eq!(payload["thinking"]["type"], thinking);
            assert_eq!(
                payload["messages"][0]["content"][1]["image_url"]["url"],
                format!("data:image/png;base64,{PNG}")
            );
            assert_eq!(payload["messages"][1]["content"], "What about the colors?");

            let fallback =
                build_chat_completions_payload_with_options(&provider, &messages, &[], true, false);
            assert_eq!(fallback["model"], DEEPSEEK_FLASH);
            assert_eq!(fallback["thinking"]["type"], thinking);
            assert!(
                fallback["messages"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains(TEXT_ONLY_NOTE)
            );
            let text_only = build_chat_completions_payload(&provider, &messages[1..], &[], true);
            assert_eq!(text_only["model"], DEEPSEEK_FLASH);
            assert_eq!(
                text_only["messages"][0]["content"],
                "What about the colors?"
            );
            assert_eq!(provider.model, legacy_model);
        }
        for model in [
            DEEPSEEK_FLASH,
            "deepseek-v4-flash",
            "deepseek-v4-flash-vision-exp",
            "deepseek-v4-pro",
        ] {
            provider.model = model.into();
            let payload = build_chat_completions_payload(&provider, &messages, &[], true);
            assert_eq!(payload["model"], model);
            assert!(payload.get("thinking").is_none());
            assert_eq!(
                payload["messages"][0]["content"].is_array(),
                model != "deepseek-v4-pro"
            );
        }
    }

    #[test]
    fn does_not_rewrite_legacy_model_ids_for_other_endpoints() {
        let mut provider = ProviderConfig::deepseek_default();
        let messages = [LlmMessage::user("hello")];
        for base_url in [
            "https://api.deepseek.com.example.test/v1",
            "https://api.deepseek.com@proxy.example.test/v1",
            "http://api.deepseek.com/v1",
            "https://api.deepseek.com:8443/v1",
            "http://localhost:8000/v1",
        ] {
            provider.base_url = base_url.into();
            let payload = build_chat_completions_payload(&provider, &messages, &[], false);
            assert_eq!(payload["model"], "deepseek-reasoner", "{base_url}");
            assert!(payload.get("thinking").is_none(), "{base_url}");
        }
        provider.base_url = "https://api.deepseek.com/".into();
        provider.kind = ProviderKind::OpenAiCompat;
        let payload = build_chat_completions_payload(&provider, &messages, &[], false);
        assert_eq!(payload["model"], "deepseek-reasoner");
    }

    #[test]
    fn official_inline_image_budget_prioritizes_the_latest_attachment() {
        let workspace = tempfile::tempdir().unwrap();
        let large_path = workspace.path().join("large.png");
        let image = png_attachment(&large_path);
        // Use a sparse file with a PNG header to exercise the byte budget without a large fixture.
        std::fs::OpenOptions::new()
            .write(true)
            .open(large_path)
            .unwrap()
            .set_len(DEEPSEEK_IMAGE_BUDGET / 2 + 1)
            .unwrap();
        let messages = [
            LlmMessage::user_with_images("older attachment", vec![image.clone()]),
            LlmMessage::user_with_images("newest attachment", vec![image]),
        ];
        let payload = build_chat_completions_payload(
            &ProviderConfig::deepseek_default(),
            &messages,
            &[],
            true,
        );
        assert_eq!(payload["messages"][0]["content"], "older attachment");
        assert!(payload["messages"][1]["content"].is_array());
    }

    #[test]
    fn keeps_only_the_six_latest_readable_images_in_order() {
        let workspace = tempfile::tempdir().unwrap();
        let image = png_attachment(&workspace.path().join("pixel.png"));
        let unreadable = LlmImageRef {
            storage_path: workspace
                .path()
                .join("missing.png")
                .to_string_lossy()
                .into_owned(),
            ..image.clone()
        };
        let oversized_path = workspace.path().join("oversized.png");
        File::create(&oversized_path)
            .unwrap()
            .set_len(MAX_IMAGE_BYTES + 1)
            .unwrap();
        let oversized = LlmImageRef {
            storage_path: oversized_path.to_string_lossy().into_owned(),
            ..image.clone()
        };

        let mut messages = (0..8)
            .map(|index| LlmMessage::user_with_images(format!("turn {index}"), vec![image.clone()]))
            .collect::<Vec<_>>();
        messages.push(LlmMessage::user_with_images(
            "missing",
            vec![unreadable, oversized],
        ));
        let payload =
            build_chat_completions_payload(&ProviderConfig::mock_default(), &messages, &[], true);
        let messages = payload["messages"].as_array().unwrap();
        assert_eq!(messages[0]["content"], "turn 0");
        assert_eq!(messages[1]["content"], "turn 1");
        assert_eq!(messages[2]["content"][0]["text"], "turn 2");
        assert_eq!(messages[7]["content"][0]["text"], "turn 7");
        assert_eq!(messages[8]["content"], "missing");
        assert_eq!(
            messages
                .iter()
                .filter(|item| item["content"].is_array())
                .count(),
            MAX_VISION_IMAGES
        );
    }

    #[test]
    fn preserves_reasoning_content_on_every_assistant_turn_when_tools_present() {
        let cfg = ProviderConfig::deepseek_default();
        let messages = vec![
            LlmMessage::System {
                content: "sys".into(),
            },
            LlmMessage::user("hi"),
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

    #[test]
    fn rejects_truncated_png_and_transcodes_bmp_to_png() {
        let workspace = tempfile::tempdir().unwrap();

        // 1. Truncated PNG stub must be rejected before hitting vision endpoint.
        let truncated_path = workspace.path().join("truncated.png");
        std::fs::write(&truncated_path, b"\x89PNG\r\n\x1a\n").unwrap();
        let truncated = LlmImageRef {
            attachment_id: "att_trunc".into(),
            filename: "truncated.png".into(),
            mime_type: "image/png".into(),
            storage_path: truncated_path.to_string_lossy().into_owned(),
        };
        assert!(encode_image(&truncated, MAX_IMAGE_BYTES).is_none());

        // 2. Valid 1x1 24-bit BMP must be validated and transparently transcoded to PNG.
        // 14-byte BITMAPFILEHEADER + 40-byte BITMAPINFOHEADER + 4-byte padded RGB row = 58 bytes.
        let bmp_bytes: Vec<u8> = vec![
            b'B', b'M', 58, 0, 0, 0, 0, 0, 0, 0, 54, 0, 0, 0, // File header
            40, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 24, 0, // Info header (1x1, 24bpp)
            0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // Sizes
            0x00, 0x80, 0xff, 0x00, // 1 BGR pixel + 1 pad byte
        ];
        let bmp_path = workspace.path().join("sample.bmp");
        std::fs::write(&bmp_path, bmp_bytes).unwrap();
        let bmp_ref = LlmImageRef {
            attachment_id: "att_bmp".into(),
            filename: "sample.bmp".into(),
            mime_type: "image/bmp".into(),
            storage_path: bmp_path.to_string_lossy().into_owned(),
        };
        let (encoded, _) = encode_image(&bmp_ref, MAX_IMAGE_BYTES).expect("bmp should transcode");
        let url = encoded["image_url"]["url"].as_str().unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
    }

    #[tokio::test]
    async fn inference_accounting_image_missing_usage_retries_transient_503_and_429_and_trips_circuit_breaker() {
        use axum::{
            Router,
            http::{HeaderMap, StatusCode},
            routing::post,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        // 1. Transient 503 then 429 Retry-After then SSE success
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_c = hits.clone();
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move || {
                let hits_c = hits_c.clone();
                async move {
                    let n = hits_c.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        let mut headers = HeaderMap::new();
                        headers.insert("x-should-retry", "true".parse().unwrap());
                        (
                            StatusCode::SERVICE_UNAVAILABLE,
                            headers,
                            "temporary overload".to_string(),
                        )
                    } else if n == 1 {
                        let mut headers = HeaderMap::new();
                        headers.insert("retry-after", "1".parse().unwrap());
                        (
                            StatusCode::TOO_MANY_REQUESTS,
                            headers,
                            "rate limited".to_string(),
                        )
                    } else {
                        let mut headers = HeaderMap::new();
                        headers.insert("content-type", "text/event-stream".parse().unwrap());
                        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"<think>plan</think>Recovered ok\"}}]}\n\ndata: [DONE]\n\n";
                        (StatusCode::OK, headers, sse.to_string())
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let client = OpenAiCompatClient::with_breaker_and_retries(
            BreakerConfig {
                failure_codes: default_failure_codes(),
                min_samples: 6,
                error_rate_threshold: 0.9,
                open_duration: Duration::from_secs(30),
                ..BreakerConfig::server()
            },
            Some(4),
        );
        let mut cfg = ProviderConfig::mock_default();
        cfg.kind = ProviderKind::OpenAiCompat;
        cfg.base_url = format!("http://{addr}/v1");
        let (tx, mut rx) = mpsc::unbounded_channel();
        let files = tempfile::tempdir().unwrap();
        let messages = [LlmMessage::user_with_images(
            "hello", vec![png_attachment(&files.path().join("sample.png"))],
        )];
        let run = crate::Run::new(crate::Purpose::Main);
        let client=crate::scheduler::ScheduledLlmClient::new(Arc::new(client),Default::default());
        let resp = run.scope(client.metered(
            crate::Purpose::Main, &cfg, &messages, &[], tx, CancellationToken::new(),
        )).await.unwrap();
        assert_eq!(client.snapshot().running,0);
        assert_eq!(run.total().calls, 1);
        assert_eq!(run.total().missing_usage_calls, 1);
        assert_eq!(run.total().last_step, None);
        assert_eq!(hits.load(Ordering::SeqCst), 3);
        assert_eq!(resp.content, "Recovered ok");
        assert_eq!(resp.reasoning_content.as_deref(), Some("plan"));
        let mut streamed_text = String::new();
        while let Ok(chunk) = rx.try_recv() {
            if let StreamChunk::Text(t) = chunk {
                streamed_text.push_str(&t);
            }
        }
        assert_eq!(streamed_text, "Recovered ok");

        // 2. Repeated 500s trip the per-endpoint circuit breaker and short-circuit immediately
        let fail_hits = Arc::new(AtomicUsize::new(0));
        let fail_hits_c = fail_hits.clone();
        let fail_app = Router::new().route(
            "/v1/chat/completions",
            post(move || {
                let fail_hits_c = fail_hits_c.clone();
                async move {
                    fail_hits_c.fetch_add(1, Ordering::SeqCst);
                    (StatusCode::INTERNAL_SERVER_ERROR, "upstream panic")
                }
            }),
        );
        let fail_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fail_addr = fail_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(fail_listener, fail_app).await.unwrap() });

        let trip_client = OpenAiCompatClient::with_breaker_and_retries(
            BreakerConfig {
                failure_codes: default_failure_codes(),
                min_samples: 2,
                error_rate_threshold: 0.5,
                open_duration: Duration::from_secs(30),
                ..BreakerConfig::server()
            },
            Some(0),
        );
        cfg.base_url = format!("http://{fail_addr}/v1");
        for _ in 0..2 {
            let (tx, _rx) = mpsc::unbounded_channel();
            let err = trip_client
                .complete_streaming(
                    &cfg,
                    &[LlmMessage::user("fail")],
                    &[],
                    tx,
                    CancellationToken::new(),
                )
                .await
                .unwrap_err();
            assert!(matches!(err, LlmError::Http { status: 500, .. }));
        }
        assert_eq!(fail_hits.load(Ordering::SeqCst), 2);

        // 3rd call is shed by open circuit breaker without hitting the HTTP server!
        let (tx, _rx) = mpsc::unbounded_channel();
        let shed_err = trip_client
            .complete_streaming(
                &cfg,
                &[LlmMessage::user("shed")],
                &[],
                tx,
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(matches!(shed_err, LlmError::Transport(ref msg) if msg.contains("circuit breaker open")));
        assert_eq!(fail_hits.load(Ordering::SeqCst), 2);
    }
}
