use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

mod run;
pub use run::{
    DeliveryKind, EngineeringVerification, OfficeVerification, RunEvidence, RunFailure, RunState,
    ToolEvidence, VerificationReport,
};

pub use xai_grok_workspace_types as workspace_wire;
pub use xai_prompt_queue as prompt_queue_wire;
pub use xai_tool_protocol as tool_protocol_wire;
pub use xai_tool_types as tool_types_wire;

/// Execution mode for a session. In `Plan` mode, all mutating tools are blocked
/// in code while preserving the static prompt/tool prefix for KV cache hits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentMode {
    Plan,
    #[default]
    Execute,
}

/// Enterprise Sentinel security preset controlling approval gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SecurityPreset {
    /// Workspace file edits, sandboxed shell commands, and interactive PTY commands run
    /// automatically (catastrophic host-destructive patterns stay denied); unknown network
    /// egress origins pause for approval.
    #[default]
    AutoSafe,
    /// Every file edit, patch, shell command, and network origin pauses for approval.
    StrictAsk,
    /// All workspace-sandboxed actions run automatically; catastrophic patterns remain denied.
    FullAuto,
}

/// Supported model provider backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// DeepSeek API (`deepseek-reasoner` / `deepseek-chat`) with mandatory
    /// `reasoning_content` multi-turn preservation.
    #[default]
    DeepSeek,
    /// OpenAI-compatible LAN/local endpoint (e.g. Mac Studio running Qwen 3.8 Next via MLX/vLLM/SGLang).
    OpenAiCompat,
    /// Offline deterministic mock provider for E2E verification & zero-key UI testing.
    Mock,
}

/// Runtime model provider configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    pub base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    pub model: String,
    pub context_window: u64,
    pub max_output_tokens: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self::deepseek_default()
    }
}

impl ProviderConfig {
    /// Default DeepSeek cloud configuration (`deepseek-reasoner` with 128K context).
    pub fn deepseek_default() -> Self {
        Self {
            kind: ProviderKind::DeepSeek,
            base_url: "https://api.deepseek.com/v1".to_string(),
            api_key: std::env::var("DEEPSEEK_API_KEY")
                .ok()
                .filter(|v| !v.trim().is_empty()),
            model: "deepseek-reasoner".to_string(),
            context_window: 128_000,
            max_output_tokens: 8_192,
            temperature: None,
        }
    }

    /// Template for Mac Studio mother-ship running Qwen 3.8 Next locally over LAN.
    pub fn mac_studio_qwen_template() -> Self {
        Self {
            kind: ProviderKind::OpenAiCompat,
            base_url: "http://mac-studio.local:8000/v1".to_string(),
            api_key: None,
            model: "qwen3.8-next".to_string(),
            context_window: 262_144,
            max_output_tokens: 8_192,
            temperature: Some(0.2),
        }
    }

    /// Offline deterministic mock provider.
    pub fn mock_default() -> Self {
        Self {
            kind: ProviderKind::Mock,
            base_url: "mock://local".to_string(),
            api_key: None,
            model: "ea-mock-coder".to_string(),
            context_window: 128_000,
            max_output_tokens: 4_096,
            temperature: Some(0.0),
        }
    }

    /// Returns a redacted copy safe to expose to UI/API clients (masks raw API key).
    pub fn redacted(&self) -> Self {
        let mut copy = self.clone();
        copy.api_key = self.api_key.as_ref().map(|k| {
            let trimmed = k.trim();
            if trimmed.len() <= 8 {
                "***".to_string()
            } else {
                format!("{}...{}", &trimmed[..4], &trimmed[trimmed.len() - 4..])
            }
        });
        copy
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentMode {
    #[default]
    Legacy,
    Enterprise,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EnterpriseConfig {
    pub mode: DeploymentMode,
    pub personal_agent_enabled: bool,
    pub personal_routines_enabled: bool,
    pub personal_connectors_enabled: bool,
    pub team_bot_enabled: bool,
    pub group_chat_enabled: bool,
    pub group_boro_enabled: bool,
    pub cloud_fallback_enabled: bool,
}

impl Default for EnterpriseConfig {
    fn default() -> Self {
        Self {
            mode: DeploymentMode::Legacy,
            personal_agent_enabled: true,
            personal_routines_enabled: true,
            personal_connectors_enabled: true,
            team_bot_enabled: true,
            group_chat_enabled: true,
            group_boro_enabled: true,
            cloud_fallback_enabled: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InferenceConfig {
    pub automatic_compaction: bool,
    pub conversation_memory_writes: bool,
    /// Learn durable personal preferences from authenticated private conversations.
    pub automatic_personal_memory: bool,
    pub max_task_segments:u32,
    pub max_in_flight: u32,
    /// Host build slots shared by verification worktrees.
    pub max_heavy_test_runners: u32,
    pub max_heavy_tasks_per_user: u32,
    pub max_subagents_per_task: u32,
    pub interactive_context_tokens: u32,
    pub task_context_tokens: u32,
    pub interactive_output_tokens: u32,
    pub task_output_tokens: u32,
    pub max_pending: u32,
    pub background_idle_only: bool,
    /// Explicit operator confirmation. Never copy credentials into a template.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mac_studio_preset: Option<ProviderConfig>,
}

impl Default for InferenceConfig {
    fn default() -> Self {
        Self {
            automatic_compaction: true,
            conversation_memory_writes: true,
            automatic_personal_memory: true,
            max_task_segments:1,
            max_in_flight: 1,
            max_heavy_test_runners: 1,
            max_heavy_tasks_per_user: 1,
            max_subagents_per_task: 1,
            interactive_context_tokens: 16384,
            task_context_tokens: 32768,
            interactive_output_tokens: 1024,
            task_output_tokens: 4096,
            max_pending: 64,
            background_idle_only: true,
            mac_studio_preset: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopConfig {
    pub enabled: bool,
    pub host_pool: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrowserConfig {
    pub enabled: bool,
    pub slots: usize,
}
impl Default for BrowserConfig {
    fn default() -> Self { Self { enabled:false, slots:2 } }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetMode {
    #[default]
    Off,
    Observe,
    Enforce,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CollaborationConfig {
    pub work_enabled: bool,
    pub budget_mode: BudgetMode,
    /// Zero selects the local pool default. Higher settings never widen physical capacity.
    pub max_active_work_items_per_root: u32,
    pub department_ids: Vec<String>,
}

/// Global daemon configuration persisted to `<data_dir>/config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default)]
    pub desktop: DesktopConfig,
    #[serde(default)]
    pub browser: BrowserConfig,
    #[serde(default)]
    pub enterprise: EnterpriseConfig,
    #[serde(default)]
    pub inference: InferenceConfig,
    #[serde(default)]
    pub collaboration: CollaborationConfig,
    pub provider: ProviderConfig,
    pub security: SecurityPreset,
    #[serde(default)]
    pub allowed_egress_hosts: Vec<String>,
    #[serde(default)]
    pub allow_private_egress_ips: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_webhook_url: Option<String>,
    /// Host directories on the daemon server scanned for selectable Git repositories / project workspaces.
    #[serde(default)]
    pub workspace_roots: Vec<PathBuf>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            desktop: DesktopConfig::default(),
            browser: BrowserConfig::default(),
            enterprise: EnterpriseConfig::default(),
            inference: InferenceConfig::default(),
            collaboration: CollaborationConfig::default(),
            provider: ProviderConfig::deepseek_default(),
            security: SecurityPreset::AutoSafe,
            allowed_egress_hosts: vec![
                "github.com".to_string(),
                "api.github.com".to_string(),
                "crates.io".to_string(),
                "static.crates.io".to_string(),
                "index.crates.io".to_string(),
                "registry.npmjs.org".to_string(),
                "pypi.org".to_string(),
                "api.osv.dev".to_string(),
            ],
            allow_private_egress_ips: false,
            notification_webhook_url: None,
            workspace_roots: Vec::new(),
        }
    }
}

/// Metadata describing an agent session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub session_id: String,
    pub title: String,
    pub cwd: PathBuf,
    pub mode: AgentMode,
    pub security: SecurityPreset,
    pub provider: ProviderConfig,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub last_seq: u64,
    /// Bound Agent archetype ID (`None` for legacy raw workspace sessions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// Cached archetype classification (`personal` or `team_bot`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_kind: Option<AgentKind>,
    /// Enterprise principal ID of the user who initiated this thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_id: Option<String>,
    /// Display name of the calling employee.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_display_name: Option<String>,
    /// Original repository directory when the session runs inside an isolated Team Bot worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_repo_cwd: Option<PathBuf>,
    /// Parent conversation session for task-thread child sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub department_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_purpose: Option<String>,
    /// Owning task-thread id when this session was spawned by a Task Thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// Tool template version pinned for this session's immutable Block 0 schema.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_template_version: Option<String>,
    /// blake3 hash over `(model, template_version, tools_schema, system_prompt)`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_schema_hash: Option<String>,
    /// Gateway tool policy revision active when this session was created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_policy_revision: Option<i64>,
    /// Explicit tool IDs exposed in this session's immutable Block 0 schema (`None` = legacy full).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_tool_ids: Option<Vec<String>>,
    /// Provisioned workspace classification for this session (`document_dir`, `managed_git_repo`, etc.).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_kind: Option<WorkspaceKind>,
    /// Initialized or pinned baseline Git commit SHA (when `git_initialized` is `Some(true)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_sha: Option<String>,
    /// Dedicated branch name provisioned for a task worktree or authorized project copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_branch: Option<String>,
    /// Whether the session workspace contains an initialized local Git repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_initialized: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DepartmentView {
    pub id: String,
    pub name: String,
    pub owner_principal_id: String,
    pub leader_agent_id: Option<String>,
    pub status: String,
    pub revision: i64,
    pub can_manage: bool,
    pub members: Vec<DepartmentMembership>,
    pub bots: Vec<DepartmentBotView>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DepartmentMembership {
    pub principal_id: String,
    pub role: String,
    pub status: String,
    pub is_primary: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DepartmentBotView {
    pub agent_id: String,
    pub job_code: String,
    pub status: String,
    pub is_leader: bool,
}

/// Checkpoints produced by the Shadow Git engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointRecord {
    pub checkpoint_id: String,
    pub session_id: String,
    pub label: String,
    pub files_changed: Vec<String>,
    pub created_at_ms: i64,
}

/// Audit event persisted by Enterprise Sentinel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditRecord {
    pub id: i64,
    pub timestamp_ms: i64,
    pub session_id: String,
    pub actor: String,
    pub category: String,
    pub target: String,
    pub decision: String,
    pub reason: String,
}

/// Outbound command envelope from any GUI / Bot / CLI into the Daemon (Submission Queue).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Submission {
    pub id: String,
    pub session_id: String,
    pub op: Op,
}

/// Message author / speaker identity carried on group and cross-bot turns & events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageAuthor {
    Human {
        principal_id: String,
        display_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        employee_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role_title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        department: Option<String>,
    },
    Agent {
        agent_id: String,
        handle: String,
        name: String,
    },
}

impl MessageAuthor {
    /// Builds the canonical server-side identity stamp from an authenticated directory principal.
    pub fn from_principal(principal: &PrincipalRecord) -> Self {
        let opt = |value: &str| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        Self::Human {
            principal_id: principal.id.clone(),
            display_name: principal.display_name.clone(),
            employee_id: opt(&principal.employee_id),
            role_title: opt(&principal.role_title),
            department: opt(&principal.department),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GroupTurnRole {
    #[serde(rename = "primary")]
    PrimaryActor,
    #[serde(rename = "advisory")]
    Advisory,
}

/// Real-time per-member activity status broadcasted in group chat rooms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupMemberActivity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<GroupTurnRole>,
    pub agent_id: String,
    pub handle: String,
    pub name: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// File attachment uploaded for a session turn and persisted across rollout replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentRef {
    pub attachment_id: String,
    pub session_id: String,
    pub filename: String,
    pub mime_type: String,
    pub byte_size: u64,
    /// Host path under `<data_dir>/sessions/<session_id>/attachments/`.
    pub storage_path: String,
    /// Legacy workspace-relative copy retained only for backward-compatible rollout deserialization.
    /// New uploads always store bytes under `storage_path` and set this to `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_rel_path: Option<String>,
    /// Classified UI category, including spreadsheet and presentation.
    pub kind: String,
    pub created_at_ms: i64,
    /// Number of sheets or slides when the attachment has a readable Office directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub office_count: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingAttachmentSpec {
    pub attachment_id: String,
    pub filename: String,
    pub mime_type: String,
    #[serde(default)]
    pub byte_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_digest: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionInputState {
    Received,
    Attached,
    Consumed,
    Completed,
    Rejected,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputAttachmentState {
    Uploading,
    Ready,
    Failed,
    Removed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    #[default]
    Auto,
    Btw,
    Steer,
    Queue,
    InterruptAndSend,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Op {
    CreateSession {
        title: Option<String>,
        cwd: PathBuf,
        mode: AgentMode,
    },
    ConfigureSession {
        mode: Option<AgentMode>,
        security: Option<SecurityPreset>,
        provider: Option<ProviderConfig>,
    },
    UserTurn {
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<MessageAuthor>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        mentioned_agent_ids: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to_seq: Option<u64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<AttachmentRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_turn_id: Option<String>,
        /// Clean human-facing bubble text when `prompt` contains verbose import instructions.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_text: Option<String>,
        /// `user` | `template_import` | `memory_import` | `kickstart`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initiator: Option<String>,
        /// Busy-state delivery routing hint (`auto` | `btw` | `steer` | `queue` | `interrupt_and_send`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delivery_mode: Option<DeliveryMode>,
        /// Optional proactive message ID when replying to / resuming a Leader proactive message.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        in_reply_to_message_id: Option<String>,
        /// Client composer stream identifier for ordered continuous chat.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_stream_id: Option<String>,
        /// Monotonic per-stream client sequence number.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_seq: Option<u64>,
        /// Attachment slots reserved for background upload without blocking subsequent text turns.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pending_attachments: Vec<PendingAttachmentSpec>,
    },
    /// Idempotent notification that a previously reserved attachment finished uploading, failed, or was removed.
    AttachmentReady {
        client_turn_id: String,
        attachment_id: String,
        state: InputAttachmentState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attachment: Option<AttachmentRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Steer {
        message: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<AttachmentRef>,
    },
    /// Fast read-only `/btw` side question bypassing the work queue without interrupting active turns.
    SideQuestion {
        question: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<AttachmentRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<MessageAuthor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_turn_id: Option<String>,
    },
    ApprovalDecision {
        approval_id: String,
        decision: DecisionKind,
    },
    /// User response (selected options, custom free-form input, or skip) to an `ask_user_question` prompt.
    AnswerUserQuestion {
        request_id: String,
        response: UserQuestionResponse,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answered_by: Option<MessageAuthor>,
    },
    Interrupt,
    UndoToCheckpoint {
        checkpoint_id: String,
    },
    CompactNow,
    /// Internal daemon-only proactive assistant delivery; external `/submit` must reject it.
    DeliverProactiveMessage {
        title: String,
        markdown_body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report_session_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proactive_meta: Option<ProactiveMessageMeta>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProactiveMessageMeta {
    pub message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_key: Option<String>,
    #[serde(default)]
    pub reply_required: bool,
    pub action_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub department_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub item_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DecisionKind {
    ApproveOnce,
    AllowForSession,
    Deny {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserQuestionOption {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserQuestionItem {
    pub id: String,
    #[serde(default)]
    pub header: String,
    pub question: String,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default)]
    pub options: Vec<UserQuestionOption>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserQuestionAnswer {
    #[serde(default)]
    pub selected_labels: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum UserQuestionResponse {
    Submitted {
        #[serde(default)]
        answers: std::collections::BTreeMap<String, UserQuestionAnswer>,
    },
    Skipped,
    SupersededByChat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalCategory {
    ShellCommand,
    FileWrite,
    NetworkEgress,
    ConnectorWrite,
    ComputerAction,
}

/// Summary of an active or unmerged teammate session operating against the same Git repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerTaskSummary {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_handle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_display_name: Option<String>,
    pub isolated_worktree: bool,
    /// `"running"` | `"waiting_approval"` | `"completed_unmerged"`
    pub status: String,
    pub prompt_summary: String,
    #[serde(default)]
    pub touched_files: Vec<String>,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnUsage {
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub budget:Option<BudgetSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_step: Option<StepUsage>,
    #[serde(default)]
    pub calls: u64,
    #[serde(default)]
    pub missing_usage_calls: u64,
    #[serde(default)]
    pub missing_cache_calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
    pub estimated_context_pct: u8,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub effective_window: Option<u64>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub estimated_input: Option<u64>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub reserved_output: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TurnEndStatus {
    Completed,
    Interrupted,
    Failed { error: String },
}

/// Inbound reactive event emitted by the Daemon to all subscribed clients (Event Queue).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub timestamp_ms: i64,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub msg: EventMsg,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventMsg {
    AssistantAttachmentDelivered {
        attachment: AttachmentRef,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
    },
    SessionConfigured {
        session: SessionMeta,
    },
    InputAccepted {
        client_turn_id: String,
        session_id: String,
        server_seq: u64,
        state: SessionInputState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason_code: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_stream_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_seq: Option<u64>,
        #[serde(default)]
        prompt: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<AttachmentRef>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pending_attachments: Vec<PendingAttachmentSpec>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<MessageAuthor>,
    },
    InputRejected {
        client_turn_id: String,
        session_id: String,
        reason_code: String,
        message: String,
    },
    InputConsumed {
        client_turn_id: String,
        session_id: String,
        server_seq: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<String>,
        #[serde(default)]
        step: u32,
    },
    InputAttachmentUpdated {
        client_turn_id: String,
        session_id: String,
        attachment_id: String,
        state: InputAttachmentState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attachment: Option<AttachmentRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    TurnStarted {
        turn_id: String,
        user_prompt: String,
        mode: AgentMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<MessageAuthor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        mentioned_agent_ids: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<AttachmentRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_turn_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        initiator: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duplicate_task: Option<TeamBotDuplicateTask>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proactive_meta: Option<ProactiveMessageMeta>,
    },
    TurnQueued {
        queue_id: String,
        position: usize,
        active_caller_name: String,
        active_prompt_summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        user_prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<AttachmentRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<MessageAuthor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_turn_id: Option<String>,
    },
    TurnDequeued {
        queue_id: String,
        reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_turn_id: Option<String>,
    },
    SteerApplied {
        message: String,
    },
    SideQuestionStarted {
        question_id: String,
        question: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<MessageAuthor>,
    },
    SideQuestionAnswered {
        question_id: String,
        question: String,
        answer: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
    },
    ReasoningDelta {
        delta: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
    },
    TextDelta {
        delta: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
    },
    ToolCallStarted {
        call_id: String,
        tool_name: String,
        args_summary: String,
        is_mutating: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
    },
    ToolOutputDelta {
        call_id: String,
        stream: String,
        chunk: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
    },
    FileDiffApplied {
        call_id: String,
        path: String,
        unified_diff: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
    },
    ApprovalRequired {
        approval_id: String,
        category: ApprovalCategory,
        title: String,
        detail: String,
        command_or_origin: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
        /// Set to `"group-chat"` inside composite group chat rooms to forbid persistent session grants.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        standing_grant_disabled_reason: Option<String>,
        /// Human principal whose turn triggered this approval (used for group-room approver attribution).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        requested_by: Option<String>,
    },
    ApprovalResolved {
        approval_id: String,
        decision: DecisionKind,
    },
    UserQuestionRequired {
        request_id: String,
        call_id: String,
        questions: Vec<UserQuestionItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        requested_by: Option<String>,
    },
    UserQuestionResolved {
        request_id: String,
        response: UserQuestionResponse,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answered_by: Option<MessageAuthor>,
    },
    GroupTurnStateChanged {
        #[serde(default)]
        active_members: Vec<GroupMemberActivity>,
    },
    /// Per-member settlement result for a group turn (`pass` suppresses acknowledgement bubbles).
    GroupMemberSettlement {
        agent_id: String,
        handle: String,
        name: String,
        /// `pass` | `completed` | `failed` | `cancelled`
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Lightweight cache-invalidation broadcast. Never carries memory text.
    AgentStateChanged {
        agent_id: String,
        families: Vec<String>,
        changed_at_ms: i64,
    },
    CheckpointCreated {
        checkpoint_id: String,
        label: String,
        files_changed: Vec<String>,
        created_at_ms: i64,
    },
    CheckpointRestored {
        checkpoint_id: String,
        files_restored: usize,
    },
    ContextCompacted {
        before_tokens: u64,
        after_tokens: u64,
        summary: String,
    },
    SubagentUpdate {
        subagent_id: String,
        role: String,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    RepoPeerActivity {
        repo_cwd: PathBuf,
        #[serde(default)]
        peers: Vec<PeerTaskSummary>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        overlap_hint: Option<String>,
    },
    TurnCompleted {
        turn_id: String,
        usage: TurnUsage,
        #[serde(flatten)]
        end: TurnEndStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speaker: Option<MessageAuthor>,
    },
    Error {
        message: String,
    },
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// ===========================================================================
// Muse & Grok Bot / Grok Build Extensions (MCP, Routines, Memory, Skills, Hooks)
// ===========================================================================

pub const MCP_SECRET_MASK: &str = "••••••••";

pub fn mask_mcp_secret(secret: &str) -> String {
    if secret.is_empty() || secret.starts_with(MCP_SECRET_MASK) {
        return secret.to_string();
    }
    let suffix = if secret.chars().count() >= 8 {
        secret.chars().skip(secret.chars().count() - 4).collect::<String>()
    } else {
        String::new()
    };
    format!("{MCP_SECRET_MASK}{suffix}")
}

pub fn default_graph_base_url() -> String {
    "https://graph.microsoft.com/v1.0".into()
}

pub fn default_ms_login_base_url() -> String {
    "https://login.microsoftonline.com".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum OutlookAuthConfig {
    #[serde(rename = "delegated_oauth", alias = "delegated_o_auth")]
    DelegatedOAuth {
        tenant_id: String,
        client_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        access_token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refresh_token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expires_at_ms: Option<i64>,
    },
    ClientCredentials {
        tenant_id: String,
        client_id: String,
        client_secret: String,
        mailbox_email: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "transport", rename_all = "snake_case")]
pub enum McpTransportSpec {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
    BuiltinOutlook {
        #[serde(default = "default_graph_base_url")]
        graph_base_url: String,
        #[serde(default = "default_ms_login_base_url")]
        authority_base_url: String,
        #[serde(default)]
        account_email: String,
        #[serde(default)]
        account_display_name: String,
        pub_auth: OutlookAuthConfig,
        #[serde(default)]
        require_write_approval: bool,
    },
    BuiltinGitea {
        base_url: String,
        access_token: String,
        #[serde(default)]
        default_owner: String,
        #[serde(default)]
        account_login: String,
        #[serde(default)]
        account_email: String,
        #[serde(default)]
        require_write_approval: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerRecord {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_agent_id: Option<String>,
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub owner_department_id:Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_identity: Option<String>,
    pub name: String,
    pub enabled: bool,
    pub spec: McpTransportSpec,
    pub created_at_ms: i64,
}

impl McpTransportSpec {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Stdio { .. } => "stdio",
            Self::Http { .. } => "http",
            Self::BuiltinOutlook { .. } => "builtin_outlook",
            Self::BuiltinGitea { .. } => "builtin_gitea",
        }
    }

    fn visit_secrets(&mut self, mut visit: impl FnMut(&str, &mut String)) {
        match self {
            Self::Stdio { args, env, .. } => {
                for (key, value) in env { visit(&format!("env.{key}"), value); }
                let mut next_is_secret = false;
                for (index, arg) in args.iter_mut().enumerate() {
                    if let Some((flag, value)) = arg.split_once('=')
                        && flag.starts_with('-') && secret_key(flag)
                    {
                        let mut value = value.to_owned();
                        visit(&format!("args.{index}"), &mut value);
                        *arg = format!("{flag}={value}");
                        next_is_secret = false;
                    } else {
                        let flag = arg.starts_with('-') && secret_key(arg);
                        if next_is_secret || arg.starts_with(MCP_SECRET_MASK) || url_has_credentials(arg) {
                            visit(&format!("args.{index}"), arg);
                        }
                        next_is_secret = flag;
                    }
                }
            }
            Self::Http { url, headers } => {
                for (key, value) in headers { visit(&format!("headers.{key}"), value); }
                visit_url_query(url, &mut visit);
            }
            Self::BuiltinOutlook { pub_auth, .. } => match pub_auth {
                OutlookAuthConfig::DelegatedOAuth { access_token, refresh_token, .. } => {
                    if let Some(token) = access_token { visit("access_token", token); }
                    if let Some(token) = refresh_token { visit("refresh_token", token); }
                }
                OutlookAuthConfig::ClientCredentials { client_secret, .. } => {
                    visit("client_secret", client_secret);
                }
            },
            Self::BuiltinGitea { access_token, .. } => visit("access_token", access_token),
        }
    }

    pub fn redact_secrets(&self) -> Self {
        let mut spec = self.clone();
        spec.visit_secrets(|_, value| *value = mask_mcp_secret(value));
        spec
    }

    pub fn sensitive_field_names(&self) -> Vec<String> {
        let mut fields = Vec::new();
        self.clone().visit_secrets(|key, _| fields.push(key.to_owned()));
        fields
    }

    pub fn secret_values(&self) -> Vec<String> {
        let mut secrets = Vec::new();
        self.clone().visit_secrets(|_, value| {
            if !value.is_empty() {
                secrets.push(value.clone());
                if let Some((scheme, token)) = value.split_once(' ')
                    && ["bearer", "basic", "token"].iter().any(|s| scheme.eq_ignore_ascii_case(s))
                    && !token.is_empty()
                {
                    secrets.push(token.to_owned());
                }
            }
        });
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
        secrets.dedup();
        secrets
    }

    /// Restore placeholders only from the same record and credential destination.
    pub fn restore_masked_secrets(&mut self, previous: Option<&Self>) -> bool {
        let mut old_fields = BTreeMap::new();
        if let Some(old) = previous.filter(|old| self.same_credential_destination(old)) {
            old.clone().visit_secrets(|key, value| {
                old_fields.insert(key.to_owned(), value.clone());
            });
        }
        let mut restored = true;
        self.visit_secrets(|key, value| {
            if value.starts_with(MCP_SECRET_MASK) {
                if let Some(old) = old_fields.get(key) {
                    value.clone_from(old);
                } else {
                    restored = false;
                }
            }
        });
        restored
    }

    pub fn same_credential_destination(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Stdio { command, args, .. }, Self::Stdio { command: old, args: old_args, .. }) =>
                command == old && (args == old_args || self.redact_secrets().stdio_args() == other.redact_secrets().stdio_args()),
            (Self::Http { url, .. }, Self::Http { url: old, .. }) => {
                let masked = |source: &str| {
                    let mut url = source.to_owned();
                    visit_url_query(&mut url, &mut |_, value| *value = mask_mcp_secret(value));
                    url
                };
                url == old || masked(url) == masked(old)
            },
            (Self::BuiltinGitea { base_url, .. }, Self::BuiltinGitea { base_url: old, .. }) =>
                base_url == old,
            (Self::BuiltinOutlook { graph_base_url, authority_base_url, pub_auth, .. },
             Self::BuiltinOutlook { graph_base_url: old_graph, authority_base_url: old_authority, pub_auth: old_auth, .. }) =>
                (graph_base_url, authority_base_url) == (old_graph, old_authority) &&
                    match (pub_auth, old_auth) {
                        (OutlookAuthConfig::DelegatedOAuth { tenant_id, client_id, .. },
                         OutlookAuthConfig::DelegatedOAuth { tenant_id: t, client_id: c, .. }) =>
                            (tenant_id, client_id) == (t, c),
                        (OutlookAuthConfig::ClientCredentials { tenant_id, client_id, mailbox_email, .. },
                         OutlookAuthConfig::ClientCredentials { tenant_id: t, client_id: c, mailbox_email: m, .. }) =>
                            (tenant_id, client_id, mailbox_email) == (t, c, m),
                        _ => false,
                    },
            _ => false,
        }
    }
    fn stdio_args(&self) -> &[String] {
        match self {
            Self::Stdio { args, .. } => args,
            _ => &[],
        }
    }

}

fn secret_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["token", "secret", "password", "auth", "credential", "dsn", "api_key", "api-key", "apikey", "access_key", "access-key"]
        .iter().any(|part| key.contains(part))
        || matches!(key.trim_start_matches('-'), "key" | "sig" | "signature")
}

fn url_has_credentials(value: &str) -> bool {
    url::Url::parse(value).is_ok_and(|url| url.password().is_some()
        || url.query_pairs().any(|(key, _)| secret_key(&key)))
}

fn visit_url_query(value: &mut String, visit: &mut impl FnMut(&str, &mut String)) {
    let Ok(mut url) = url::Url::parse(value) else { return; };
    let mut query: Vec<_> = url.query_pairs().into_owned().collect();
    let mut changed = false;
    for (index, (key, value)) in query.iter_mut().enumerate() {
        if secret_key(key) {
            changed = true;
            visit(&format!("url.query.{index}.{key}"), value);
        }
    }
    if changed {
        url.query_pairs_mut().clear().extend_pairs(query);
        *value = url.into();
    }
}

#[derive(Clone,Debug,PartialEq,Eq,Hash,Serialize,Deserialize)]
#[serde(tag="kind",content="id",rename_all="snake_case")]
pub enum ConnectorOwner{
    Global,
    Agent(String),
    Department(String),
}
impl McpServerRecord {
    pub fn owner(&self)->Option<ConnectorOwner>{
        match (&self.owner_agent_id,&self.owner_department_id){
            (None,None)=>Some(ConnectorOwner::Global),
            (Some(id),None) if !id.trim().is_empty()=>Some(ConnectorOwner::Agent(id.clone())),
            (None,Some(id)) if !id.trim().is_empty()=>Some(ConnectorOwner::Department(id.clone())),
            _=>None,
        }
    }

    pub fn redacted(&self) -> Self {
        Self { spec: self.spec.redact_secrets(), ..self.clone() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolBrief {
    pub name: String,
    pub qualified_name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerStatus {
    pub server: McpServerRecord,
    pub connected: bool,
    pub tools: Vec<McpToolBrief>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_timeout_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_timeout_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_status: Option<String>,
}

/// Live health diagnostic report returned by `POST /api/mcp/servers/:id/doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpDoctorReport {
    pub server_id: String,
    pub server_name: String,
    pub ok: bool,
    pub latency_ms: u64,
    pub transport: String,
    pub tool_count: usize,
    pub oauth_status: String,
    pub detail: String,
    pub checked_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RoutineTrigger {
    Cron { expr: String },
    Interval { seconds: u64 },
    Once { run_at_ms: i64 },
    Webhook,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineRecord {
    pub id: String,
    pub name: String,
    pub cwd: PathBuf,
    pub prompt: String,
    pub mode: AgentMode,
    pub trigger: RoutineTrigger,
    pub webhook_secret: String,
    pub enabled: bool,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<String>,
    /// Optional agent profile ID owning or running this routine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// Enterprise principal who created this routine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_as_display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_as_is_viewer: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer_can_trigger: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer_can_toggle: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer_can_delete: Option<bool>,
    /// Originating interactive session for proactive delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_session_id: Option<String>,
    /// Whether routine completion should produce desktop/in-app notifications.
    #[serde(default = "default_true")]
    pub notify_on_complete: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    Global,
    #[default]
    Workspace,
    /// Shared operational memory scoped to a specific Personal Bot or Team Bot.
    Agent,
    /// Per-employee private collaboration memory (`principal_id` + optional `agent_id`).
    User,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryTier {
    /// Core identity, standing instructions, and evergreen preferences.
    Profile,
    /// Standard learned facts and observations.
    #[default]
    Log,
    /// Chronological seeded or dated event records preserving `learned_at_ms`.
    Journal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryRecord {
    pub id: String,
    pub scope: MemoryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_cwd: Option<String>,
    /// Associated agent ID when `scope == MemoryScope::Agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// Principal ID of the user who wrote or promoted the memory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_id: Option<String>,
    pub key: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub tier: MemoryTier,
    #[serde(default)]
    pub learned_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRecord {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub description: String,
    pub scope: String,
    pub path: String,
    pub instructions: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_job_codes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_tools: Vec<String>,
    #[serde(default)]
    pub revoked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillDocument {
    pub name: String,
    pub title: String,
    pub description: String,
    pub instructions: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookRuleRecord {
    pub id: String,
    pub name: String,
    pub event: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_matcher: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    pub enabled: bool,
    pub created_at_ms: i64,
}

// ===========================================================================
// Stage C: Tool Governance, Profile Revisions & Context Token Accounting
// ===========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSelectionMode {
    #[default]
    Inherit,
    Explicit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolRiskLevel {
    ReadOnly,
    Network,
    WorkspaceWrite,
    ShellExec,
    ExternalAction,
    Governance,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCatalogEntry {
    pub id: String,
    pub group_id: String,
    pub label_key: String,
    pub description_key: String,
    pub risk: ToolRiskLevel,
    pub requires_approval_hint: String,
    pub schema_bytes: usize,
    pub estimated_tokens: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paired_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sub_tools: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolProfileRevision {
    pub profile_id: String,
    pub department_id: Option<String>,
    pub job_code: String,
    pub name: String,
    pub version: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_revision: Option<i64>,
    pub selection_mode: ToolSelectionMode,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub denied_tools: Vec<String>,
    pub updated_by: String,
    #[serde(default)]
    pub change_reason: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolBinding {
    pub agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub department_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    pub profile_version: i64,
    pub selection_mode: ToolSelectionMode,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub denied_tools: Vec<String>,
    pub revision: i64,
    pub updated_by: String,
    #[serde(default)]
    pub change_reason: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectiveToolItem {
    pub tool_id: String,
    pub exposed_to_model: bool,
    pub callable_now: bool,
    pub approval_owner: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDependencyWarning {
    pub code: String,
    pub message_key: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub affected_skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_add_tool: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffectiveTools {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    pub template_version: String,
    pub schema_hash: String,
    pub policy_revision: i64,
    pub live_policy_revision: i64,
    #[serde(default)]
    pub pinned_tools: Vec<String>,
    #[serde(default)]
    pub live_allowed_tools: Vec<String>,
    #[serde(default)]
    pub revoked_since_session_start: Vec<String>,
    #[serde(default)]
    pub items: Vec<EffectiveToolItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPromptBreakdown {
    pub tool_definitions_tokens: u64,
    pub static_prompt_tokens: u64,
    pub skills_prompt_tokens: u64,
    pub history_tokens: u64,
    pub token_estimator: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolProfilePreviewRequest {
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub department_id: Option<String>,
    #[serde(default)]
    pub job_code: Option<String>,
    #[serde(default)]
    pub selection_mode: ToolSelectionMode,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub denied_tools: Vec<String>,
    #[serde(default)]
    pub skill_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolProfilePreviewResponse {
    pub provider_kind: ProviderKind,
    pub model: String,
    pub template_version: String,
    pub schema_hash: String,
    pub current_tool_count: usize,
    pub proposed_tool_count: usize,
    pub current_schema_bytes: usize,
    pub proposed_schema_bytes: usize,
    pub delta_schema_bytes: i64,
    pub current_estimated_tokens: u64,
    pub proposed_estimated_tokens: u64,
    pub delta_estimated_tokens: i64,
    pub breakdown: ToolPromptBreakdown,
    #[serde(default)]
    pub resolved_allowed_tools: Vec<String>,
    #[serde(default)]
    pub items: Vec<EffectiveToolItem>,
    #[serde(default)]
    pub warnings: Vec<ToolDependencyWarning>,
    pub affected_session_count: usize,
    #[serde(default)]
    pub effective_timing_note_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolEnvMigrationEntry {
    pub agent_id: String,
    pub existing_binding_revision: Option<i64>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolEnvMigrationPreview {
    pub env_var_set: bool,
    pub raw_value: String,
    pub entries: Vec<ToolEnvMigrationEntry>,
    pub applied_at_ms: Option<i64>,
}


// ===========================================================================
// Dual Enterprise Agent Archetypes (Personal Assistant & Team Digital Employee)
// ===========================================================================

/// Authorization tier assigned to an enterprise employee principal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SystemRole {
    /// Full platform administrator: models, daemon settings, MCP, hooks, principals, and all bots.
    SystemAdmin,
    /// Team Bot & Skill administrator: can tune Team Bot parameters/prompts/security/skills, but cannot alter model endpoints or daemon settings.
    TeamBotAdmin,
    /// Standard employee: can converse with Boro, authorized Team Bots & Groups, and manage personal conversations.
    #[default]
    Member,
}

impl SystemRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SystemAdmin => "system_admin",
            Self::TeamBotAdmin => "team_bot_admin",
            Self::Member => "member",
        }
    }

    pub fn from_db_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "system_admin" | "admin" | "platform_admin" => Self::SystemAdmin,
            "team_bot_admin" | "bot_admin" => Self::TeamBotAdmin,
            _ => Self::Member,
        }
    }

    pub fn can_configure_system(&self) -> bool {
        matches!(self, Self::SystemAdmin)
    }

    pub fn can_manage_team_bots(&self) -> bool {
        matches!(self, Self::SystemAdmin | Self::TeamBotAdmin)
    }

    pub fn can_manage_skills(&self) -> bool {
        matches!(self, Self::SystemAdmin | Self::TeamBotAdmin)
    }
}

/// Enterprise employee/principal identity stored in SQLite or external HR directory,
/// injected into Block 1 session context and enforced by RBAC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrincipalRecord {
    pub id: String,
    #[serde(default)]
    pub employee_id: String,
    pub display_name: String,
    pub email: String,
    pub role_title: String,
    #[serde(default)]
    pub department: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub manager_name: String,
    #[serde(default)]
    pub system_role: SystemRole,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BulkUserConflictMode {
    Skip,
    Update,
}

// Request types intentionally omit Debug because a sheet can contain cleartext passwords.
#[derive(Clone, Serialize, Deserialize)]
pub struct BulkImportUserRow {
    pub row_number: usize,
    pub id: Option<String>,
    pub employee_id: String,
    pub display_name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub department: String,
    #[serde(default)]
    pub role_title: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub manager_name: String,
    pub system_role: Option<SystemRole>,
    pub password: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct BulkImportUsersRequest {
    pub rows: Vec<BulkImportUserRow>,
    pub on_conflict: BulkUserConflictMode,
    pub default_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BulkImportRowFailure {
    pub row_number: usize,
    pub employee_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BulkImportUsersResult {
    pub created_count: usize,
    pub updated_count: usize,
    pub skipped_count: usize,
    pub failures: Vec<BulkImportRowFailure>,
}

/// Effective RBAC capabilities computed authoritatively for a logged-in principal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AuthCapabilities {
    pub can_configure_system: bool,
    pub can_manage_team_bots: bool,
    pub can_manage_skills: bool,
    #[serde(default)]
    pub managed_team_bot_ids: Vec<String>,
}

/// Authenticated login session payload returned by `/api/auth/login` and `/api/auth/me`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSessionInfo {
    pub session_token: String,
    pub principal: PrincipalRecord,
    pub capabilities: AuthCapabilities,
    pub remember_me: bool,
    pub issued_at_ms: i64,
    pub expires_at_ms: i64,
    pub source: String,
}

/// Per-agent MCP server visibility & invocation inheritance policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum McpInheritance {
    /// Inherit all globally configured & connected MCP servers.
    #[default]
    All,
    /// Isolate agent completely from all MCP servers.
    None,
    /// Allow only named/identified MCP servers.
    Named {
        #[serde(default)]
        servers: Vec<String>,
    },
    /// Inherit all MCP servers except the specified exclusions.
    Except {
        #[serde(default)]
        servers: Vec<String>,
    },
}

impl McpInheritance {
    /// Checks whether a server identified by `server_id` or `server_name` is permitted.
    pub fn allows(&self, server_id: &str, server_name: &str) -> bool {
        let matches_entry = |entry: &str| {
            let e = entry.trim();
            !e.is_empty() && (e.eq_ignore_ascii_case(server_id) || e.eq_ignore_ascii_case(server_name))
        };
        match self {
            Self::All => true,
            Self::None => false,
            Self::Named { servers } => servers.iter().any(|s| matches_entry(s)),
            Self::Except { servers } => !servers.iter().any(|s| matches_entry(s)),
        }
    }
}

fn default_true() -> bool {
    true
}

/// Visibility tier governing who can discover and use a published Team Bot / Group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BotVisibility {
    /// Visible only to owner and explicit managers.
    Private,
    /// Visible only to principals/departments listed in `access_grants` (when `published == true`).
    Restricted,
    /// Visible to principals in the owner's department (plus explicit grants) when published.
    Department,
    /// Visible to all authenticated enterprise employees when published (default Team Bot).
    #[default]
    Organization,
}

/// Four-tier Team Bot access role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotAccessRole {
    Owner,
    Manager,
    Collaborator,
    Viewer,
}

/// Subject kind for a fine-grained Team Bot access grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantSubjectKind {
    User,
    Department,
    Organization,
}

/// Fine-grained visible/read/write grant for a Team Bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotAccessGrant {
    pub subject_kind: GrantSubjectKind,
    /// Principal ID, exact department name, or `"*"` for Organization.
    pub subject_id: String,
    pub role: BotAccessRole,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollaborationProgress {
    pub work_id: String,
    pub owner: Option<String>,
    pub input_revision: i64,
    pub state: String,
    pub reason: Option<String>,
}

/// Projected task-thread view returned by `/api/agents/{id}/tasks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentTaskView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collaboration: Option<CollaborationProgress>,
    pub task_id: String,
    pub agent_id: String,
    pub owner_principal_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    pub thread_session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_entry_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_quote: Option<String>,
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_at_ms: Option<i64>,
    pub last_read_seq: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at_ms: Option<i64>,
    /// `blocked` | `in_progress` | `idle` | `done`
    pub runtime_state: String,
    pub unread_count: u64,
}

/// Lightweight live record of a running/recent subagent for the background-work capsule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentRecord {
    pub subagent_id: String,
    pub role: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub started_at_ms: i64,
    pub fresh_until_ms: i64,
}

/// Cross-Bot async delivery view for the background-work capsule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsyncBotTaskView {
    pub delivery_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_agent_id: Option<String>,
    pub target_agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_id: Option<String>,
    pub mode: String,
    pub status: String,
    pub prompt_summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamBotQueueStatus {
    Running,
    WaitingApproval,
    Queued,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamBotQueueItemView {
    pub queue_id: String,
    pub agent_id: String,
    pub session_id: String,
    pub caller_id: String,
    pub caller_display_name: String,
    pub caller_employee_id: Option<String>,
    pub prompt_summary: String,
    pub status: TeamBotQueueStatus,
    pub position: usize,
    pub current_step: Option<String>,
    pub enqueued_at_ms: i64,
    pub started_at_ms: Option<i64>,
    pub can_cancel: bool,
}

/// Safe cross-employee metadata for a duplicate reply in the submitter's own transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamBotDuplicateTask {
    pub caller_name: String,
    pub prompt_summary: String,
    pub status: TeamBotQueueStatus,
    pub position: usize,
    pub subscribed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamBotCompletedTaskSummary {
    pub queue_id: String,
    pub caller_display_name: String,
    pub prompt_summary: String,
    pub status: String,
    pub finished_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamBotQueueSnapshot {
    #[serde(default)]
    pub waiting_count: usize,
    pub shared_workspace_cwd: String,
    pub active: Option<TeamBotQueueItemView>,
    pub queued: Vec<TeamBotQueueItemView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_completed: Vec<TeamBotCompletedTaskSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_operations: Vec<String>,
}

/// Aggregated background work snapshot for a Bot/Team Bot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentWorkSnapshot {
    pub agent_id: String,
    pub tasks: Vec<AgentTaskView>,
    pub subagents: Vec<SubagentRecord>,
    pub async_tasks: Vec<AsyncBotTaskView>,
    pub routines: Vec<RoutineRecord>,
    pub generated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<TeamBotQueueSnapshot>,
}

/// Pending/approved Team Bot shared-learning proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamReviewItem {
    pub id: String,
    pub agent_id: String,
    /// `memory` | `skill` | `soul`
    pub kind: String,
    /// `pending` | `approved` | `rejected`
    pub status: String,
    pub key_or_name: String,
    pub summary: String,
    pub proposed_content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposer_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_note: Option<String>,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateRoutine {
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub cron: Option<String>,
    #[serde(default)]
    pub interval_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateMemory {
    pub key: String,
    pub content: String,
    #[serde(default)]
    pub tier: MemoryTier,
}

/// Built-in or custom bot role recipe used by CreateFromTemplate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotTemplateRecipe {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    pub instructions: String,
    #[serde(default)]
    pub suggested_prompts: Vec<String>,
    #[serde(default)]
    pub skill_names: Vec<String>,
    #[serde(default)]
    pub mcp_server_ids: Vec<String>,
    #[serde(default)]
    pub routines: Vec<TemplateRoutine>,
    #[serde(default)]
    pub memories: Vec<TemplateMemory>,
    #[serde(default)]
    pub trusted: bool,
    #[serde(default)]
    pub tags: Vec<String>,
}

/// Authoritative runtime governance policy controlling whether a session may mutate
/// persistent bot memory (`MEMORY.md`) or persona (`SOUL.md`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum MemoryWritePolicy {
    #[default]
    PersonalOwner,
    GroupBoro {
        group_id: String,
        scope_agent_id: String,
    },
    TeamBotAdminCoaching {
        agent_id: String,
    },
    LockedReadOnly,
}

impl MemoryWritePolicy {
    pub fn allows_memory_write(&self) -> bool {
        !matches!(self, Self::LockedReadOnly)
    }

    pub fn allows_soul_or_skill_write(&self) -> bool {
        matches!(
            self,
            Self::PersonalOwner | Self::TeamBotAdminCoaching { .. }
        )
    }

    pub fn allows_compaction_flush(&self) -> bool {
        !matches!(self, Self::LockedReadOnly)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminUserSummary {
    pub principal: PrincipalRecord,
    pub managed_bot_ids: Vec<String>,
    pub managed_group_ids: Vec<String>,
    pub approver_agent_ids: Vec<String>,
    pub joined_group_ids: Vec<String>,
    pub has_personal_boro: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminPersonalBotSummary {
    pub id: String,
    pub name: String,
    pub owner_id: String,
    pub owner_display_name: String,
    pub owner_department: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AdminSystemStats {
    pub total_users: usize,
    pub system_admin_count: usize,
    pub team_bot_admin_count: usize,
    pub bot_scoped_manager_count: usize,
    pub total_team_bots: usize,
    pub published_team_bots: usize,
    pub total_groups: usize,
    pub total_personal_bots: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminSystemOverview {
    pub users: Vec<AdminUserSummary>,
    pub virtual_employees: Vec<AgentProfile>,
    pub groups: Vec<AgentProfile>,
    pub personal_bots: Vec<AdminPersonalBotSummary>,
    pub stats: AdminSystemStats,
    pub generated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotMarkdownDocView {
    pub agent_id: String,
    /// `soul` | `memory`
    pub doc_kind: String,
    /// `SOUL.md` | `MEMORY.md`
    pub filename: String,
    pub subtitle: String,
    pub markdown: String,
    pub preview_excerpt: String,
    pub entry_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_version: Option<u64>,
    pub can_edit: bool,
    pub governance_hint: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NotificationPriority {
    #[default]
    Info,
    Success,
    Warning,
    Urgent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationRecord {
    pub id: String,
    pub recipient_principal_id: String,
    /// `reminder` | `routine_report` | `approval_required` | `turn_completed` | `team_bot_task_status` | `system`
    pub kind: String,
    pub priority: NotificationPriority,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proactive_message_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UserPushEvent {
    Connected {
        principal_id: String,
        unread_count: usize,
    },
    NotificationCreated {
        notification: NotificationRecord,
        unread_count: usize,
    },
    NotificationsSynced {
        unread_count: usize,
    },
    AgentStateChanged {
        agent_id: String,
        families: Vec<String>,
        changed_at_ms: i64,
    },
    PermissionsUpdated {
        principal_id: String,
        reason: String,
        updated_at_ms: i64,
    },
}

/// Versioned deterministic/LLM prose summary over a Bot's approved memory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamContextSummaryView {
    pub agent_id: String,
    pub memory_version: u64,
    pub generated_at_ms: i64,
    pub prose: String,
    pub summary_model: String,
    pub approved_fact_count: usize,
    pub pending_review_count: usize,
}

/// Profile + dated Log/Journal folder projection for the memories workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryFolderView {
    pub agent_id: String,
    pub profile: Vec<MemoryRecord>,
    /// `YYYY-MM-DD` -> ordered log/journal entries.
    pub logs: BTreeMap<String, Vec<MemoryRecord>>,
}

/// Per-Bot Slack/Teams channel installation state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelInstallation {
    pub id: String,
    pub agent_id: String,
    /// `slack` | `teams`
    pub provider: String,
    pub workspace_or_tenant_id: String,
    pub workspace_name: String,
    /// `not_connected` | `pending_admin_approval` | `connected` | `update_required` | `error`
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_token_secret_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<String>,
    pub updated_at_ms: i64,
}

/// External IM identity mapping to an enterprise principal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelIdentityLink {
    pub provider: String,
    pub external_user_id: String,
    pub principal_id: String,
    pub updated_at_ms: i64,
}

/// Normalized inbound Slack/Teams event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelInboundEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_id: Option<String>,
    pub workspace_id: String,
    pub external_user_id: String,
    /// `dm` | `channel`
    pub channel_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_thread_id: Option<String>,
    pub text: String,
}

/// Generated Markdown/HTML/JSON/CSV artifact shared by a group room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupSharedArtifact {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub byte_size: u64,
    pub updated_at_ms: i64,
}

/// Top-level Agent category matching Muse (Personal), Team Bot (Digital Employee), or
/// Group Chat Room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    /// 1:1 personal assistant bound to an owner's private memory and schedules.
    #[default]
    Personal,
    /// Shared organization digital employee with locked blueprint, service credentials,
    /// per-session worktree isolation, and manager/approver governance.
    TeamBot,
    /// Composite multi-bot & multi-human group chat collaboration room with a Primary Lead Bot.
    Group,
}

/// Persistent blueprint defining either a Personal Assistant, Team Bot, or Group Chat Room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentProfile {
    pub id: String,
    pub kind: AgentKind,
    pub name: String,
    pub handle: String,
    pub description: String,
    pub instructions: String,
    pub avatar_shape: String,
    pub avatar_color: String,
    pub owner_id: String,
    pub owner_display_name: String,
    #[serde(default)]
    pub owner_department: String,
    #[serde(default)]
    pub managers: Vec<String>,
    pub published: bool,
    #[serde(default)]
    pub default_mode: AgentMode,
    #[serde(default)]
    pub default_security: SecurityPreset,
    /// When true, each session spawns in its own isolated Git worktree / clone so concurrent
    /// employees never collide or mutate the shared main checkout directly.
    #[serde(default)]
    pub isolate_worktree: bool,
    /// Team Bot workspace binding. Absence selects the daemon-managed per-bot directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_workspace_cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_account_label: Option<String>,
    #[serde(default)]
    pub skill_names: Vec<String>,
    #[serde(default)]
    pub mcp_server_ids: Vec<String>,
    #[serde(default)]
    pub mcp_inheritance: McpInheritance,
    #[serde(default = "default_true")]
    pub allow_bot_collaboration: bool,
    #[serde(default)]
    pub allow_collaborator_routines: bool,
    #[serde(default)]
    pub approver_ids: Vec<String>,
    #[serde(default)]
    pub suggested_prompts: Vec<String>,
    #[serde(default)]
    pub is_group: bool,
    #[serde(default)]
    pub member_agent_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_agent_id: Option<String>,
    #[serde(default)]
    pub human_member_ids: Vec<String>,
    #[serde(default)]
    pub visibility: BotVisibility,
    #[serde(default)]
    pub access_grants: Vec<BotAccessGrant>,
    #[serde(default = "default_true")]
    pub allow_member_add_bot: bool,
    /// Job title displayed on profile cards and injected into `<agent_identity>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Functional role tag (e.g. secops, sre, backend, product).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Literal-preserved onboarding / template creator context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub creator_context: Option<String>,
    /// Source template ID when provisioned via CreateFromTemplate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template_id: Option<String>,
    /// Whether server-side or template_import setup completed.
    #[serde(default)]
    pub setup_completed: bool,
    /// True when the server atomically provisioned the whole template (no client replay needed).
    #[serde(default)]
    pub setup_handled_by_server: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer_is_owner: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer_can_manage: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer_role: Option<BotAccessRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub running_session_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub awaiting_session_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_group_room_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_publish_receipt: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl AgentProfile {
    /// Normalizes legacy rows: Personal agents are always private, regardless of serde defaults.
    pub fn normalize_visibility(&mut self) {
        if self.kind == AgentKind::Personal {
            self.visibility = BotVisibility::Private;
        }
    }

    fn grant_role_for(&self, principal: &PrincipalRecord) -> Option<BotAccessRole> {
        // Personal grant wins over department, which wins over organization-wide grants.
        let mut dept_match: Option<BotAccessRole> = None;
        let mut org_match: Option<BotAccessRole> = None;
        for grant in &self.access_grants {
            match grant.subject_kind {
                GrantSubjectKind::User
                    if grant.subject_id.trim().eq_ignore_ascii_case(&principal.id) =>
                {
                    return Some(grant.role);
                }
                GrantSubjectKind::Department
                    if !principal.department.trim().is_empty()
                        && grant
                            .subject_id
                            .trim()
                            .eq_ignore_ascii_case(&principal.department) =>
                {
                    dept_match = Some(grant.role);
                }
                GrantSubjectKind::Organization => {
                    org_match = Some(grant.role);
                }
                _ => {}
            }
        }
        dept_match.or(org_match)
    }

    /// Computes the effective access role for a principal, honoring ownership, management,
    /// explicit grants, publication state and visibility tier.
    pub fn effective_role_for(&self, principal: &PrincipalRecord) -> Option<BotAccessRole> {
        if self.kind == AgentKind::Personal {
            return (principal.id == self.owner_id).then_some(BotAccessRole::Owner);
        }
        if principal.id == self.owner_id {
            return Some(BotAccessRole::Owner);
        }
        if principal.system_role == SystemRole::SystemAdmin
            || self.can_manage_by(principal)
            || matches!(self.grant_role_for(principal), Some(BotAccessRole::Manager))
        {
            return Some(BotAccessRole::Manager);
        }
        if let Some(role) = self.grant_role_for(principal) {
            return Some(role);
        }
        match self.kind {
            AgentKind::Personal => None,
            AgentKind::Group => {
                if self.human_member_ids.iter().any(|h| h == &principal.id) {
                    Some(BotAccessRole::Collaborator)
                } else if self.published && self.visibility == BotVisibility::Organization {
                    Some(BotAccessRole::Collaborator)
                } else {
                    None
                }
            }
            AgentKind::TeamBot => {
                if !self.published {
                    return None;
                }
                match self.visibility {
                    BotVisibility::Organization if self.published => Some(BotAccessRole::Collaborator),
                    BotVisibility::Department
                        if self.published
                            && !principal.department.trim().is_empty()
                            && principal
                                .department
                                .trim()
                                .eq_ignore_ascii_case(self.owner_department.trim()) =>
                    {
                        Some(BotAccessRole::Collaborator)
                    }
                    _ => None,
                }
            }
        }
    }

    /// Principal-aware visibility check (department and restricted grants included).
    pub fn is_visible_to_principal(&self, principal: &PrincipalRecord) -> bool {
        self.effective_role_for(principal).is_some()
    }

    /// Effective MCP inheritance policy, honoring legacy `mcp_server_ids` allowlists when set.
    pub fn effective_mcp_inheritance(&self) -> McpInheritance {
        if matches!(self.mcp_inheritance, McpInheritance::All) && !self.mcp_server_ids.is_empty() {
            McpInheritance::Named {
                servers: self.mcp_server_ids.clone(),
            }
        } else {
            self.mcp_inheritance.clone()
        }
    }
    /// Only the owner or listed managers may modify a Team Bot or Group Room.
    pub fn can_manage(&self, principal_id: &str) -> bool {
        self.owner_id == principal_id || self.managers.iter().any(|m| m == principal_id)
    }

    /// Role-aware management check honoring `SystemRole` (`SystemAdmin` & `TeamBotAdmin`) in addition to per-bot managers.
    pub fn can_manage_by(&self, principal: &PrincipalRecord) -> bool {
        // Personal assistants are always private, even from System Administrators.
        if self.kind == AgentKind::Personal {
            return self.owner_id == principal.id;
        }
        if principal.system_role.can_configure_system() {
            return true;
        }
        match self.kind {
            AgentKind::TeamBot => {
                principal.system_role == SystemRole::TeamBotAdmin
                    || self.owner_id == principal.id
                    || self.managers.iter().any(|m| m == &principal.id)
            }
            AgentKind::Personal => self.owner_id == principal.id,
            AgentKind::Group => {
                principal.system_role == SystemRole::TeamBotAdmin
                    || self.owner_id == principal.id
                    || self.managers.iter().any(|m| m == &principal.id)
            }
        }
    }

    /// Managing a bot or its workspace does not grant permission to teach it.
    pub fn can_edit_memory_by(&self, principal: &PrincipalRecord) -> bool {
        match self.kind {
            AgentKind::Personal => principal.id == self.owner_id,
            AgentKind::TeamBot => principal.system_role.can_manage_team_bots(),
            AgentKind::Group => self.can_manage_by(principal),
        }
    }

    /// Determines whether `principal_id` is authorized to approve gated Sentinel operations.
    pub fn can_approve(&self, principal_id: &str) -> bool {
        if self.kind == AgentKind::Personal {
            return self.owner_id == principal_id;
        }
        if self.kind == AgentKind::Group {
            if self.approver_ids.is_empty() {
                return self.can_manage(principal_id)
                    || self.human_member_ids.iter().any(|h| h == principal_id);
            }
            return self.can_manage(principal_id)
                || self.approver_ids.iter().any(|a| a == principal_id);
        }
        if self.approver_ids.is_empty() {
            return self.can_manage(principal_id);
        }
        self.owner_id == principal_id
            || self.managers.iter().any(|m| m == principal_id)
            || self.approver_ids.iter().any(|a| a == principal_id)
    }

    /// Personal bots are private; Team Bots & Groups are visible when published, manageable, or listed in human members.
    pub fn is_visible_to(&self, principal_id: &str) -> bool {
        match self.kind {
            AgentKind::Personal => self.owner_id == principal_id,
            AgentKind::TeamBot => self.published || self.can_manage(principal_id),
            AgentKind::Group => {
                self.published
                    || self.can_manage(principal_id)
                    || self.human_member_ids.iter().any(|h| h == principal_id)
            }
        }
    }
}

/// Redacted view of a host-side bot secret / service account header (`secret_value` never leaves host).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSecretView {
    pub id: String,
    pub agent_id: String,
    pub name: String,
    pub description: String,
    pub target_host: String,
    pub header_name: String,
    pub redacted_preview: String,
    pub updated_at_ms: i64,
}

/// Constructed by trusted server code from a task, never deserialized from model input.
#[derive(Clone,Debug,Serialize)]
pub struct ExecutionContext {
    pub request_id:String,
    pub department_id:String,
    pub agent_id:String,
    pub task_id:String,
    pub project_id:String,
    pub source:String,
    pub delegation_id:Option<String>,
    pub connector_id:String,
    pub grant_id:String,
    pub action:String,
    pub resource:String,
}

/// Server-enforced workspace classification for Team Bots and sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceKind {
    DocumentDir,
    ManagedGitRepo,
    AuthorizedProjectCopy,
    LegacyShared,
}

impl WorkspaceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::DocumentDir => "document_dir",
            Self::ManagedGitRepo => "managed_git_repo",
            Self::AuthorizedProjectCopy => "authorized_project_copy",
            Self::LegacyShared => "legacy_shared",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "document_dir" | "document" => Some(Self::DocumentDir),
            "managed_git_repo" | "managed_git" | "git" => Some(Self::ManagedGitRepo),
            "authorized_project_copy" | "project_copy" => Some(Self::AuthorizedProjectCopy),
            "legacy_shared" | "shared" => Some(Self::LegacyShared),
            _ => None,
        }
    }

    pub fn is_engineering_job(job_code: &str) -> bool {
        let j = job_code.trim().to_ascii_lowercase();
        matches!(
            j.as_str(),
            "dev" | "qa" | "backend" | "frontend" | "fullstack" | "secops" | "release" | "sre" | "engineer"
        ) || j.starts_with("dev_")
            || j.starts_with("dev-")
            || j.starts_with("qa_")
            || j.starts_with("qa-")
    }

    pub fn default_for_job(job_code: &str, workspace_policy: &str) -> Self {
        if workspace_policy.eq_ignore_ascii_case("shared") {
            return Self::LegacyShared;
        }
        if Self::is_engineering_job(job_code) {
            Self::ManagedGitRepo
        } else {
            Self::DocumentDir
        }
    }

    pub fn to_workspace_policy(&self) -> &'static str {
        match self {
            Self::LegacyShared => "shared",
            Self::DocumentDir | Self::ManagedGitRepo | Self::AuthorizedProjectCopy => "isolated",
        }
    }
}

/// Persistent workspace configuration attached to a department/team bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotWorkspaceConfig {
    pub agent_id: String,
    pub workspace_kind: WorkspaceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_baseline_ref: Option<String>,
    pub author_name: String,
    pub author_email: String,
    pub allow_remote_git: bool,
    pub updated_at_ms: i64,
    pub updated_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceDiagnosticCheck {
    pub id: String,
    pub label: String,
    pub status: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceDiagnosticReport {
    pub checked_at_ms: i64,
    pub workspace_kind: WorkspaceKind,
    pub mode: String,
    pub sandbox_enforced: bool,
    pub git_initialized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_email: Option<String>,
    pub overall_status: String,
    pub checks: Vec<WorkspaceDiagnosticCheck>,
    pub copyable_report: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectMemberView {
    pub principal_id: String,
    pub role: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DepartmentProjectView {
    pub id: String,
    pub department_id: String,
    pub name: String,
    pub root_path: String,
    pub write_policy: String,
    pub allowed_bots: Vec<String>,
    pub members: Vec<ProjectMemberView>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectFileChange {
    pub relative_path: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_digest: Option<String>,
    pub conflict: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectChangeSetPreview {
    pub session_id: String,
    pub project_id: String,
    pub project_name: String,
    pub write_policy: String,
    pub can_publish: bool,
    pub has_conflicts: bool,
    pub changes: Vec<ProjectFileChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPublishSelection {
    pub relative_path: String,
    #[serde(default)]
    pub expected_root_digest: Option<String>,
    #[serde(default)]
    pub expected_copy_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectPublishResult {
    pub published_count: usize,
    pub published_paths: Vec<String>,
    pub skipped_paths: Vec<String>,
    pub baseline_updated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyWorkspaceMigrationPreview {
    pub agent_id: String,
    pub legacy_path_label: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub sample_files: Vec<String>,
    pub has_git_dir: bool,
    pub active_session_count: usize,
    pub can_migrate: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyWorkspaceMigrationResult {
    pub agent_id: String,
    pub target_workspace_kind: WorkspaceKind,
    pub copied_files: usize,
    pub backup_id: String,
    pub switched: bool,
    pub legacy_preserved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitRemoteApprovalView {
    pub id: String,
    pub session_id: String,
    pub agent_id: String,
    pub department_id: String,
    pub requester_id: String,
    pub job_code: String,
    pub repo: String,
    pub target_ref: String,
    pub baseline_sha: String,
    pub commit_sha: String,
    pub diff_summary: String,
    pub status: String,
    pub expires_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumed_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BotMessageKind {
    Notice,
    Question,
    Reply,
    #[default]
    Delegation,
    Result,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DisputeKind {
    EvidenceMismatch,
    SpecAmbiguity,
    PolicyBlock,
}

impl BotMessageKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Notice => "notice",
            Self::Question => "question",
            Self::Reply => "reply",
            Self::Delegation => "delegation",
            Self::Result => "result",
        }
    }

    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "notice" => Some(Self::Notice),
            "question" => Some(Self::Question),
            "reply" => Some(Self::Reply),
            "delegation" => Some(Self::Delegation),
            "result" => Some(Self::Result),
            _ => None,
        }
    }

    pub fn triggers_turn(&self) -> bool {
        matches!(self, Self::Question | Self::Reply | Self::Delegation)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedArtifactRef {
    pub entry_id: String,
    pub path: String,
    pub version: i64,
    pub digest: String,
    pub byte_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotConversationMemberView {
    pub agent_id: String,
    pub job_code: String,
    pub role: String,
    pub joined_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_at_ms: Option<i64>,
    pub visible_from_seq: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotConversationMessageView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispute_kind: Option<DisputeKind>,
    pub message_id: String,
    pub conversation_id: String,
    pub seq: i64,
    pub sender_type: String,
    pub sender_id: String,
    pub sender_job_code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<String>,
    pub kind: BotMessageKind,
    pub body: String,
    #[serde(default)]
    pub artifacts: Vec<SharedArtifactRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_key: Option<String>,
    pub status: String,
    pub created_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotDeliveryReceiptView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_state: Option<RunState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_retry: Option<bool>,
    pub delivery_id: String,
    pub message_id: String,
    pub conversation_id: String,
    pub target_agent_id: String,
    pub target_job_code: String,
    pub status: String,
    pub attempts: i64,
    pub max_attempts: i64,
    pub lease_epoch: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotConversationView {
    pub conversation_id: String,
    pub department_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_run_id: Option<String>,
    pub title: String,
    pub status: String,
    pub next_seq: i64,
    #[serde(default)]
    pub members: Vec<BotConversationMemberView>,
    pub message_count: i64,
    pub budget_used: i64,
    pub budget_limit: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotConversationDetailView {
    pub conversation: BotConversationView,
    pub messages: Vec<BotConversationMessageView>,
    pub deliveries: Vec<BotDeliveryReceiptView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotCollabPolicyView {
    pub department_id: String,
    pub source_job_code: String,
    pub target_job_code: String,
    pub allowed: bool,
    pub allow_service_trigger: bool,
    pub max_turns_per_task: i64,
    pub max_depth: i64,
    pub max_fanout: i64,
    pub max_tokens_per_task: i64,
    pub updated_at_ms: i64,
    pub updated_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedEntryView {
    pub entry_id: String,
    pub department_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub logical_path: String,
    pub latest_version: i64,
    pub latest_digest: String,
    pub byte_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    pub publisher_id: String,
    pub revoked: bool,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedVersionView {
    pub entry_id: String,
    pub version: i64,
    pub logical_path: String,
    pub digest: String,
    pub byte_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_run_id: Option<String>,
    pub publisher_id: String,
    pub revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedReadResponse {
    pub entry_id: String,
    pub logical_path: String,
    pub version: i64,
    pub digest: String,
    pub byte_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    pub content: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedSharedSpecView {
    pub entry_id: String,
    pub path: String,
    pub version: i64,
    pub digest: String,
    #[serde(default)]
    pub byte_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub sections: Vec<String>,
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
    #[serde(default)]
    pub pinned_by: String,
    #[serde(default)]
    pub pinned_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdPipelineGateStageView {
    pub stage_id: String,
    pub job_code: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub verified_evidence: bool,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub findings: Vec<String>,
    #[serde(default)]
    pub tokens_used: u64,
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PipelineTelemetry {
    pub setup_ms: u64,
    pub pool_wait_ms: u64,
    pub tool_io_ms: u64,
    pub llm_decode_ms: u64,
    pub verification_token_share_pct: Option<u64>,
    pub kv_cache_hit_pct: Option<u64>,
    pub reasoning_token_share_pct: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdPipelineRunView {
    #[serde(default)]
    pub telemetry: PipelineTelemetry,
    pub pipeline_id: String,
    pub workflow_run_id: String,
    pub department_id: String,
    pub trigger_source: String,
    pub repo: String,
    pub branch: String,
    pub target_commit_sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_number: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_spec: Option<PinnedSharedSpecView>,
    pub verdict: String,
    pub workflow_state: String,
    pub gitea_sync_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gitea_review_event: Option<String>,
    #[serde(default)]
    pub stages: Vec<RdPipelineGateStageView>,
    pub requester_id: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdDepartmentStatusView {
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub department_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub department_name: Option<String>,
    pub workflow_definition_id: String,
    pub workflow_registered: bool,
    pub webhook_configured: bool,
    #[serde(default)]
    pub active_jobs: Vec<String>,
    #[serde(default)]
    pub pinned_specs: Vec<PinnedSharedSpecView>,
    #[serde(default)]
    pub recent_runs: Vec<RdPipelineRunView>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BudgetSnapshot {
    #[serde(default)]
    pub previous_calls: u32,
    #[serde(default)]
    pub previous_generated: u64,
    #[serde(default)]
    pub summary_calls: u32,
    pub segment:u32,
    pub segment_limit:u32,
    pub calls:u32,
    pub generated:u64,
    pub unresolved:u64,
    pub compression:u64,
}
