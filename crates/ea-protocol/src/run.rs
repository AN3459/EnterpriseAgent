//! Business status is independent of the legacy model turn status.
use crate::TurnUsage;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Accepted,
    Queued,
    Running,
    WaitingApproval,
    WaitingInput,
    WaitingChild,
    RecoveryRequired,
    Verifying,
    NeedsReview,
    Completed,
    PartiallyCompleted,
    Failed,
    Cancelled,
    Interrupted,
    BudgetExceeded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunFailure {
    BudgetExceeded,
    Interrupted,
    TurnFailed,
    MissingVerification,
    ToolError,
    OutputTruncated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryKind {
    Engineering,
    Office,
    General,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineeringVerification {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_summary_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_commit: Option<String>,
    #[serde(default)]
    pub tests_executed: Vec<String>,
    pub tests_passed: bool,
    #[serde(default)]
    pub skipped_checks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_ref: Option<String>,
    #[serde(default)]
    pub pending_items: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfficeVerification {
    #[serde(default)]
    pub data_source_digests: Vec<String>,
    pub reconciliation_checked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconciliation_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience_scope: Option<String>,
    #[serde(default)]
    pub skipped_checks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationReport {
    pub kind: DeliveryKind,
    pub passed: bool,
    pub independent_evidence: bool,
    #[serde(default)]
    pub unexecuted_checks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engineering: Option<EngineeringVerification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub office: Option<OfficeVerification>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolEvidence {
    pub tool: String,
    pub input_digest: String,
    pub output_digest: String,
    pub reported_error: bool,
    pub modified_files: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category_hint: Option<String>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunEvidence {
    pub pool_wait_ms: u64,
    pub llm_decode_ms: u64,
    pub tool_io_ms: u64,
    pub reasoning_tokens: u64,
    pub turn_finished: bool,
    pub verified: bool,
    pub truncated: bool,
    pub usage: TurnUsage,
    pub turn_id: Option<String>,
    pub baseline_checkpoint: Option<String>,
    pub result_checkpoint: Option<String>,
    pub tools: Vec<ToolEvidence>,
    pub failure: Option<RunFailure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<VerificationReport>,
}
