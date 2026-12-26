pub mod scheduler;
pub mod accounting;
pub use accounting::{InferenceContext, Purpose, Run};
pub mod mock;
pub mod openai_compat;
pub mod think_split;
pub mod types;

use std::sync::Arc;

use async_trait::async_trait;
use ea_protocol::{ProviderConfig, ProviderKind};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub use types::{
    LlmError, LlmImageRef, LlmMessage, LlmResponse, LlmUsage, StreamChunk, ToolCallSpec,
    ToolDefinition, raster_image_mime,
};

/// Provider-agnostic streaming completion interface.
#[async_trait]
pub trait LlmClient: Send + Sync {
    /// Network adapters must mark every physical attempt, including retries.
    fn marks_attempts(&self)->bool{false}
    fn automatic_compaction(&self) -> bool { true }
    fn automatic_personal_memory(&self) -> bool { true }
    fn conversation_memory_writes(&self) -> bool { true }
    fn max_task_segments(&self)->u32{1}
    fn effective_provider(&self, provider:&ProviderConfig, _messages:&[LlmMessage], _tools:&[ToolDefinition])->ProviderConfig {provider.clone()}
    fn context_limit(&self,provider:&ProviderConfig)->u64 { provider.context_window }

    async fn metered(
        &self,
        purpose: Purpose,
        config: &ProviderConfig,
        messages: &[LlmMessage],
        tools: &[ToolDefinition],
        chunk_tx: mpsc::UnboundedSender<StreamChunk>,
        cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        accounting::measure(purpose, messages, self.complete_streaming(config, messages, tools, chunk_tx, cancel)).await
    }

    async fn complete_streaming(
        &self,
        config: &ProviderConfig,
        messages: &[LlmMessage],
        tools: &[ToolDefinition],
        chunk_tx: mpsc::UnboundedSender<StreamChunk>,
        cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError>;
}

/// Dispatches to DeepSeek/OpenAI-compatible HTTP SSE or deterministic Mock provider.
pub struct RouterLlmClient {
    http: openai_compat::OpenAiCompatClient,
    mock: mock::MockLlmClient,
}

impl Default for RouterLlmClient {
    fn default() -> Self {
        Self::new()
    }
}

impl RouterLlmClient {
    pub fn new() -> Self {
        Self {
            http: openai_compat::OpenAiCompatClient::new(),
            mock: mock::MockLlmClient::new(),
        }
    }

    pub fn arc() -> Arc<dyn LlmClient> {
        Arc::new(Self::new())
    }
}

#[async_trait]
impl LlmClient for RouterLlmClient {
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
        match config.kind {
            ProviderKind::Mock => {
                accounting::sent()?;
                self.mock
                    .complete_streaming(config, messages, tools, chunk_tx, cancel)
                    .await.map(|result|{
                        accounting::reported(&serde_json::json!({"prompt_tokens":result.usage.prompt_tokens,"completion_tokens":result.usage.completion_tokens}));
                        result
                    })
            }
            ProviderKind::DeepSeek | ProviderKind::OpenAiCompat => {
                self.http
                    .complete_streaming(config, messages, tools, chunk_tx, cancel)
                    .await
            }
        }
    }
}
