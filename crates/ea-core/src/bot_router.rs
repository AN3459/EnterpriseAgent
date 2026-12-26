//! Cross-bot communication router contract, 4/32 quota circuit-breaker,
//! attachment validation, and `xai-message-delivery-core` lifecycle helpers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use ea_protocol::{BotMessageKind, SharedArtifactRef};
use tokio::sync::watch;

/// Maximum concurrent in-flight deliveries between a single `(sender, target)` bot pair.
pub const MAX_SENDER_TARGET_IN_FLIGHT: usize = 4;

/// Maximum total outbound `bot_send_prompt` dispatches per sender attempt/turn.
pub const MAX_ATTEMPT_OUTBOUND: usize = 32;

/// Attachment guardrails per `bot_send_prompt` call.
pub const MAX_BOT_ATTACHMENT_FILES: usize = 8;
pub const MAX_BOT_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BotPromptMode {
    FireAndForget,
    #[default]
    Blocking,
    Async,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BotBusyPolicy {
    #[default]
    Queue,
    Supersede,
    Reject,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotDirectoryEntry {
    pub agent_id: String,
    pub handle: String,
    pub name: String,
    pub kind: String,
    pub description: String,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotSendPromptRequest {
    pub sender_session_id: String,
    pub sender_agent_id: Option<String>,
    pub sender_attempt_id: String,
    pub caller_principal_id: String,
    pub sender_workspace_cwd: PathBuf,
    pub target_agent: String,
    pub prompt: String,
    pub mode: BotPromptMode,
    pub on_busy: BotBusyPolicy,
    pub paths: Vec<String>,
    pub timeout_secs: u64,
    /// When set, specialist progress & output also bubble into this composite group room session.
    pub room_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_step_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_job_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotMessageSendRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispute_kind: Option<ea_protocol::DisputeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload_ref: Option<serde_json::Value>,
    pub sender_session_id: String,
    pub sender_agent_id: Option<String>,
    pub sender_attempt_id: String,
    pub caller_principal_id: String,
    pub target: String,
    pub kind: BotMessageKind,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<String>,
    #[serde(default)]
    pub artifacts: Vec<SharedArtifactRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_version: Option<u8>,
    /// Explicit legacy thread opt-in. Static model tools cannot set this flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotMessageSendResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collab_root_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_kind: Option<String>,
    pub conversation_id: String,
    pub message_id: String,
    pub seq: i64,
    pub delivery_id: String,
    pub target_agent_id: String,
    pub target_job_code: String,
    pub status: String,
    pub deduplicated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotMessageReplyRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispute_kind: Option<ea_protocol::DisputeKind>,
    pub sender_session_id: String,
    pub sender_agent_id: Option<String>,
    pub sender_attempt_id: String,
    pub caller_principal_id: String,
    pub conversation_id: String,
    pub reply_to_message_id: String,
    pub kind: BotMessageKind,
    pub body: String,
    #[serde(default)]
    pub artifacts: Vec<SharedArtifactRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_version: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_run_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotThreadReadRequest {
    #[serde(default)]
    pub session_id: String,
    pub caller_principal_id: String,
    pub caller_agent_id: Option<String>,
    pub conversation_id: String,
    #[serde(default)]
    pub after_seq: Option<i64>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedPublishRequest {
    pub session_id: String,
    pub agent_id: Option<String>,
    pub caller_principal_id: String,
    pub root_run_id: Option<String>,
    pub logical_path: String,
    pub content: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default)]
    pub recipient_agent_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedListRequest {
    pub session_id: String,
    pub agent_id: Option<String>,
    pub caller_principal_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedReadRequest {
    pub session_id: String,
    pub agent_id: Option<String>,
    pub caller_principal_id: String,
    pub logical_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotSendPromptResult {
    pub accepted: bool,
    pub finished: bool,
    pub delivery_id: String,
    pub target_agent_id: String,
    pub target_handle: String,
    pub target_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotTurnResult {
    pub delivery_id: String,
    pub finished: bool,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotTranscriptEntry {
    pub seq: u64,
    pub timestamp_ms: i64,
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker: Option<String>,
    pub text: String,
}

#[derive(Debug, Error, Clone, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "PascalCase")]
pub enum BotRouterError {
    #[error("{reason_code}")]
    Conflict { reason_code: String },
    #[error("QuotaExceeded ({kind}): {detail} (current={current}, limit={limit})")]
    QuotaExceeded {
        kind: String,
        current: usize,
        limit: usize,
        detail: String,
    },
    #[error("TargetNotFound: {0}")]
    TargetNotFound(String),
    #[error("TargetBusy: {0}")]
    TargetBusy(String),
    #[error("AttachmentError: {0}")]
    AttachmentError(String),
    #[error("Unauthorized: {0}")]
    Unauthorized(String),
    #[error("Timeout: {0}")]
    Timeout(String),
    #[error("Internal: {0}")]
    Internal(String),
}

impl BotRouterError {
    pub fn to_tool_error_json(&self) -> String {
        match self {
            Self::Conflict { reason_code } => serde_json::json!({
                "error": "Conflict", "reason_code":reason_code
            }).to_string(),
            Self::QuotaExceeded {
                kind,
                current,
                limit,
                detail,
            } => serde_json::json!({
                "error": "QuotaExceeded",
                "kind": kind,
                "current": current,
                "limit": limit,
                "detail": detail,
            })
            .to_string(),
            other => serde_json::json!({
                "error": other.to_string(),
            })
            .to_string(),
        }
    }
}

/// Enforces `4` per `(sender, target)` in-flight and `32` total outbound messages per attempt.
#[derive(Default)]
pub struct BotQuotaTracker {
    state: Mutex<QuotaState>,
}

#[derive(Default)]
struct QuotaState {
    in_flight: HashMap<(String, String), usize>,
    attempt_total: HashMap<String, usize>,
}

/// RAII lease releasing an in-flight `(sender, target)` slot when the target turn finishes or drops.
pub struct BotQuotaLease {
    tracker: Arc<BotQuotaTracker>,
    sender_key: String,
    target_key: String,
    released: bool,
}

impl BotQuotaLease {
    pub fn release_now(&mut self) {
        if !self.released {
            self.released = true;
            let mut st = self.tracker.state.lock();
            if let Some(cnt) = st
                .in_flight
                .get_mut(&(self.sender_key.clone(), self.target_key.clone()))
            {
                *cnt = cnt.saturating_sub(1);
                if *cnt == 0 {
                    st.in_flight
                        .remove(&(self.sender_key.clone(), self.target_key.clone()));
                }
            }
        }
    }
}

impl Drop for BotQuotaLease {
    fn drop(&mut self) {
        self.release_now();
    }
}

impl BotQuotaTracker {
    pub fn try_acquire(
        self: &Arc<Self>,
        sender_id: &str,
        target_id: &str,
        attempt_id: &str,
    ) -> Result<BotQuotaLease, BotRouterError> {
        let mut st = self.state.lock();
        let attempt_count = *st.attempt_total.get(attempt_id).unwrap_or(&0);
        if attempt_count >= MAX_ATTEMPT_OUTBOUND {
            return Err(BotRouterError::QuotaExceeded {
                kind: "attempt_outbound".to_string(),
                current: attempt_count,
                limit: MAX_ATTEMPT_OUTBOUND,
                detail: format!(
                    "Turn `{attempt_id}` reached max {MAX_ATTEMPT_OUTBOUND} outbound bot messages"
                ),
            });
        }
        let pair_key = (sender_id.to_string(), target_id.to_string());
        let pair_count = *st.in_flight.get(&pair_key).unwrap_or(&0);
        if pair_count >= MAX_SENDER_TARGET_IN_FLIGHT {
            return Err(BotRouterError::QuotaExceeded {
                kind: "in_flight_per_target".to_string(),
                current: pair_count,
                limit: MAX_SENDER_TARGET_IN_FLIGHT,
                detail: format!(
                    "Sender `{sender_id}` already has {MAX_SENDER_TARGET_IN_FLIGHT} active requests to `{target_id}`"
                ),
            });
        }

        *st.in_flight.entry(pair_key).or_insert(0) += 1;
        *st.attempt_total.entry(attempt_id.to_string()).or_insert(0) += 1;

        Ok(BotQuotaLease {
            tracker: self.clone(),
            sender_key: sender_id.to_string(),
            target_key: target_id.to_string(),
            released: false,
        })
    }
}

/// Validates ≤ 8 paths and ≤ 25 MiB total, copying files safely into `target_attachments_dir`.
pub fn validate_and_copy_attachments(
    paths: &[String],
    sender_cwd: &Path,
    target_attachments_dir: &Path,
) -> Result<Vec<PathBuf>, BotRouterError> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    if paths.len() > MAX_BOT_ATTACHMENT_FILES {
        return Err(BotRouterError::AttachmentError(format!(
            "Too many attachment paths ({}, max {MAX_BOT_ATTACHMENT_FILES})",
            paths.len()
        )));
    }
    let mut total_bytes: u64 = 0;
    let mut sources: Vec<(PathBuf, String)> = Vec::with_capacity(paths.len());
    for raw in paths {
        let p = Path::new(raw);
        let candidate = if p.is_absolute() {
            p.to_path_buf()
        } else {
            sender_cwd.join(p)
        };
        let canon = dunce::canonicalize(&candidate).map_err(|e| {
            BotRouterError::AttachmentError(format!("Attachment `{raw}` unreadable: {e}"))
        })?;
        let meta = std::fs::metadata(&canon).map_err(|e| {
            BotRouterError::AttachmentError(format!("Attachment `{raw}` metadata failed: {e}"))
        })?;
        if !meta.is_file() {
            return Err(BotRouterError::AttachmentError(format!(
                "Attachment `{raw}` is not a regular file"
            )));
        }
        total_bytes = total_bytes.saturating_add(meta.len());
        if total_bytes > MAX_BOT_ATTACHMENT_BYTES {
            return Err(BotRouterError::AttachmentError(format!(
                "Combined attachments exceed 25 MiB limit ({total_bytes} bytes)"
            )));
        }
        let fname = canon
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "attachment.bin".to_string());
        sources.push((canon, fname));
    }

    std::fs::create_dir_all(target_attachments_dir).map_err(|e| {
        BotRouterError::AttachmentError(format!("Failed to create target attachments dir: {e}"))
    })?;
    let mut dests = Vec::with_capacity(sources.len());
    for (idx, (src, fname)) in sources.into_iter().enumerate() {
        let dst = target_attachments_dir.join(format!("{idx}_{fname}"));
        std::fs::copy(&src, &dst).map_err(|e| {
            BotRouterError::AttachmentError(format!("Failed copying attachment `{fname}`: {e}"))
        })?;
        dests.push(dst);
    }
    Ok(dests)
}

/// Shared watch state tracking a cross-bot delivery's terminal outcome for `bot_await_turn`.
pub struct TrackedDelivery {
    pub tx: watch::Sender<Option<BotTurnResult>>,
    pub rx: watch::Receiver<Option<BotTurnResult>>,
}

impl TrackedDelivery {
    pub fn new() -> Self {
        let (tx, rx) = watch::channel(None);
        Self { tx, rx }
    }
}

impl Default for TrackedDelivery {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
pub trait BotRouter: Send + Sync {
    async fn list_agents(
        &self,
        caller_principal_id: &str,
    ) -> Result<Vec<BotDirectoryEntry>, BotRouterError>;

    async fn search_agents(
        &self,
        caller_principal_id: &str,
        query: &str,
    ) -> Result<Vec<BotDirectoryEntry>, BotRouterError>;

    async fn send_prompt(
        &self,
        req: BotSendPromptRequest,
    ) -> Result<BotSendPromptResult, BotRouterError>;

    async fn await_turn(
        &self,
        caller_agent_id: &str,
        delivery_id: &str,
        timeout_secs: u64,
    ) -> Result<BotTurnResult, BotRouterError>;

    async fn get_transcript_tail(
        &self,
        caller_principal_id: &str,
        target_agent: &str,
        max_entries: usize,
    ) -> Result<Vec<BotTranscriptEntry>, BotRouterError>;

    async fn transcript_offbox(
        &self,
        caller_principal_id: &str,
        target_agent: &str,
        query: Option<String>,
        limit: usize,
    ) -> Result<Vec<BotTranscriptEntry>, BotRouterError>;

    async fn send_bot_message(
        &self,
        _req: BotMessageSendRequest,
    ) -> Result<BotMessageSendResult, BotRouterError> {
        Err(BotRouterError::Internal("bot_message_send not supported".into()))
    }

    async fn reply_bot_message(
        &self,
        _req: BotMessageReplyRequest,
    ) -> Result<BotMessageSendResult, BotRouterError> {
        Err(BotRouterError::Internal("bot_message_reply not supported".into()))
    }

    async fn read_bot_thread(
        &self,
        _req: BotThreadReadRequest,
    ) -> Result<ea_protocol::BotConversationDetailView, BotRouterError> {
        Err(BotRouterError::Internal("bot_thread_read not supported".into()))
    }

    async fn shared_publish(
        &self,
        _req: SharedPublishRequest,
    ) -> Result<SharedArtifactRef, BotRouterError> {
        Err(BotRouterError::Internal("shared_publish not supported".into()))
    }

    async fn shared_list(
        &self,
        _req: SharedListRequest,
    ) -> Result<Vec<ea_protocol::SharedEntryView>, BotRouterError> {
        Err(BotRouterError::Internal("shared_list not supported".into()))
    }

    async fn shared_read(
        &self,
        _req: SharedReadRequest,
    ) -> Result<ea_protocol::SharedReadResponse, BotRouterError> {
        Err(BotRouterError::Internal("shared_read not supported".into()))
    }
}
