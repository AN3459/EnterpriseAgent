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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolEvidence {
    pub tool: String,
    pub input_digest: String,
    pub output_digest: String,
    pub reported_error: bool,
    pub modified_files: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunEvidence {
    pub turn_finished: bool,
    pub verified: bool,
    pub usage: TurnUsage,
    pub turn_id: Option<String>,
    pub baseline_checkpoint: Option<String>,
    pub result_checkpoint: Option<String>,
    pub tools: Vec<ToolEvidence>,
    pub failure: Option<RunFailure>,
}
