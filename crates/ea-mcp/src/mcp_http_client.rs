//! Streamable HTTP client wrapper implementing `rmcp::transport::streamable_http_client::StreamableHttpClient`
//! with exponential backoff on rapid SSE stream disconnects and optional bearer token injection.
//! Note: `rmcp` and `reqwest 0.13` are strictly quarantined inside `ea-mcp`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::stream::BoxStream;
use http::{HeaderName, HeaderValue};
use parking_lot::Mutex;
use rmcp::model::ClientJsonRpcMessage;
use rmcp::transport::streamable_http_client::{
    StreamableHttpClient, StreamableHttpError, StreamableHttpPostResponse,
};
use sse_stream::{Error as SseError, Sse};

const STABLE_STREAM_THRESHOLD: Duration = Duration::from_secs(2);
const BASE_DELAY: Duration = Duration::from_millis(500);
const MAX_DELAY: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
struct BackoffState {
    last_established: Option<Instant>,
    consecutive_rapid: u32,
}

impl BackoffState {
    fn next_delay(&mut self, now: Instant) -> Option<Duration> {
        let rapid = self
            .last_established
            .is_some_and(|t| now.duration_since(t) < STABLE_STREAM_THRESHOLD);
        if rapid {
            self.consecutive_rapid = self.consecutive_rapid.saturating_add(1);
        } else {
            self.consecutive_rapid = 0;
        }
        if self.consecutive_rapid < 2 {
            return None;
        }
        let exp = self.consecutive_rapid.saturating_sub(2).min(6);
        Some((BASE_DELAY * 2u32.pow(exp)).min(MAX_DELAY))
    }

    fn mark_established(&mut self, at: Instant) {
        self.last_established = Some(at);
    }
}

/// Wraps a `reqwest::Client` (`0.13`) to enforce custom headers, bearer tokens, and SSE backoff.
#[derive(Clone)]
pub struct McpHttpClient {
    inner: reqwest::Client,
    server_name: Arc<str>,
    extra_headers: Arc<HashMap<HeaderName, HeaderValue>>,
    bearer_token: Option<Arc<str>>,
    backoff: Arc<Mutex<BackoffState>>,
}

impl McpHttpClient {
    pub fn new(
        inner: reqwest::Client,
        server_name: impl Into<Arc<str>>,
        extra_headers: HashMap<HeaderName, HeaderValue>,
        bearer_token: Option<String>,
    ) -> Self {
        Self {
            inner,
            server_name: server_name.into(),
            extra_headers: Arc::new(extra_headers),
            bearer_token: bearer_token.map(|s| s.into()),
            backoff: Arc::new(Mutex::new(BackoffState::default())),
        }
    }

    fn merge_headers(
        &self,
        mut custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> HashMap<HeaderName, HeaderValue> {
        for (k, v) in self.extra_headers.iter() {
            custom_headers.entry(k.clone()).or_insert_with(|| v.clone());
        }
        custom_headers
    }

    fn effective_auth(&self, auth_token: Option<String>) -> Option<String> {
        auth_token.or_else(|| self.bearer_token.as_ref().map(|s| s.to_string()))
    }
}

impl StreamableHttpClient for McpHttpClient {
    type Error = reqwest::Error;

    async fn get_stream(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        auth_token: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<BoxStream<'static, Result<Sse, SseError>>, StreamableHttpError<Self::Error>> {
        let delay = { self.backoff.lock().next_delay(Instant::now()) };
        if let Some(delay) = delay {
            tracing::debug!(
                server = %self.server_name,
                delay_ms = delay.as_millis() as u64,
                "throttling MCP SSE reconnect"
            );
            tokio::time::sleep(delay).await;
        }
        let merged = self.merge_headers(custom_headers);
        let token = self.effective_auth(auth_token);
        let res = self
            .inner
            .get_stream(uri, session_id, last_event_id, token, merged)
            .await;
        if res.is_ok() {
            self.backoff.lock().mark_established(Instant::now());
        }
        res
    }

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_token: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<StreamableHttpPostResponse, StreamableHttpError<Self::Error>> {
        let merged = self.merge_headers(custom_headers);
        let token = self.effective_auth(auth_token);
        self.inner
            .post_message(uri, message, session_id, token, merged)
            .await
    }

    async fn delete_session(
        &self,
        uri: Arc<str>,
        session_id: Arc<str>,
        auth_token: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<(), StreamableHttpError<Self::Error>> {
        let merged = self.merge_headers(custom_headers);
        let token = self.effective_auth(auth_token);
        self.inner
            .delete_session(uri, session_id, token, merged)
            .await
    }
}
