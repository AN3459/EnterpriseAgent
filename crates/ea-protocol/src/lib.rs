use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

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
    /// Read tools and workspace edits are allowed; mutating/network shell commands
    /// and unknown network origins pause for approval.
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

/// Global daemon configuration persisted to `<data_dir>/config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DaemonConfig {
    pub provider: ProviderConfig,
    pub security: SecurityPreset,
    #[serde(default)]
    pub allowed_egress_hosts: Vec<String>,
    #[serde(default)]
    pub allow_private_egress_ips: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notification_webhook_url: Option<String>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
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
    },
    Steer {
        message: String,
    },
    ApprovalDecision {
        approval_id: String,
        decision: DecisionKind,
    },
    Interrupt,
    UndoToCheckpoint {
        checkpoint_id: String,
    },
    CompactNow,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalCategory {
    ShellCommand,
    FileWrite,
    NetworkEgress,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
    pub estimated_context_pct: u8,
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
    SessionConfigured {
        session: SessionMeta,
    },
    TurnStarted {
        turn_id: String,
        user_prompt: String,
        mode: AgentMode,
    },
    SteerApplied {
        message: String,
    },
    ReasoningDelta {
        delta: String,
    },
    TextDelta {
        delta: String,
    },
    ToolCallStarted {
        call_id: String,
        tool_name: String,
        args_summary: String,
        is_mutating: bool,
    },
    ToolOutputDelta {
        call_id: String,
        stream: String,
        chunk: String,
    },
    FileDiffApplied {
        call_id: String,
        path: String,
        unified_diff: String,
    },
    ApprovalRequired {
        approval_id: String,
        category: ApprovalCategory,
        title: String,
        detail: String,
        command_or_origin: String,
    },
    ApprovalResolved {
        approval_id: String,
        decision: DecisionKind,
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
    TurnCompleted {
        turn_id: String,
        usage: TurnUsage,
        #[serde(flatten)]
        end: TurnEndStatus,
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerRecord {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub spec: McpTransportSpec,
    pub created_at_ms: i64,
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    Global,
    #[default]
    Workspace,
    /// Shared operational memory scoped to a specific Personal Bot or Team Bot.
    Agent,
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
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRecord {
    pub name: String,
    pub description: String,
    pub scope: String,
    pub path: String,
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
// Dual Enterprise Agent Archetypes (Personal Assistant & Team Digital Employee)
// ===========================================================================

/// Enterprise user/principal identity used for Team Bot ownership, manager RBAC,
/// and approval escalation routing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrincipalRecord {
    pub id: String,
    pub display_name: String,
    pub email: String,
    pub role_title: String,
}

/// Top-level Agent category matching Muse (Personal) vs Grok Team Bot (Digital Employee).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentKind {
    /// 1:1 personal assistant bound to an owner's private memory and schedules.
    #[default]
    Personal,
    /// Shared organization digital employee with locked blueprint, service credentials,
    /// per-session worktree isolation, and manager/approver governance.
    TeamBot,
}

/// Persistent blueprint defining either a Personal Assistant or a Team Bot digital employee.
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_account_label: Option<String>,
    #[serde(default)]
    pub skill_names: Vec<String>,
    #[serde(default)]
    pub mcp_server_ids: Vec<String>,
    #[serde(default)]
    pub allow_collaborator_routines: bool,
    #[serde(default)]
    pub approver_ids: Vec<String>,
    #[serde(default)]
    pub suggested_prompts: Vec<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl AgentProfile {
    /// Only the owner or listed managers may modify a Team Bot's blueprint, secrets, or membership.
    pub fn can_manage(&self, principal_id: &str) -> bool {
        self.owner_id == principal_id || self.managers.iter().any(|m| m == principal_id)
    }

    /// Determines whether `principal_id` is authorized to approve gated Sentinel operations.
    pub fn can_approve(&self, principal_id: &str) -> bool {
        if self.kind == AgentKind::Personal {
            return self.owner_id == principal_id;
        }
        if self.approver_ids.is_empty() {
            return self.can_manage(principal_id);
        }
        self.owner_id == principal_id
            || self.managers.iter().any(|m| m == principal_id)
            || self.approver_ids.iter().any(|a| a == principal_id)
    }

    /// Personal bots are private to their owner; Team Bots are visible when published or manageable.
    pub fn is_visible_to(&self, principal_id: &str) -> bool {
        match self.kind {
            AgentKind::Personal => self.owner_id == principal_id,
            AgentKind::TeamBot => self.published || self.can_manage(principal_id),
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
