//! Only semantic actions cross the model boundary. Authority is supplied separately.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
pub const TOOLS: [&str; 3] = ["computer_observe", "computer_act", "browser_task"];
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub target: String,
    pub op: String,
}
impl Intent {
    pub fn validate(&self, tool: &str) -> Result<()> {
        ensure!(
            !self.target.is_empty()
                && self.target.len() <= 64
                && self
                    .target
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
            "invalid_alias"
        );
        ensure!(
            match tool {
                "computer_observe" => self.op == "inspect",
                "computer_act" => matches!(self.op.as_str(), "edit_copy" | "export"),
                "browser_task" => matches!(self.op.as_str(), "read" | "download"),
                _ => false,
            },
            "invalid_operation"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Verified,
    Queued,
    StaleObservation,
    Interrupted,
    ApprovalRequired,
    HandoffRequired,
    Denied,
    Unavailable,
    UnknownEffect,
    Failed,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Grant {
    pub host: String,
    pub instance: String,
    pub generation: i64,
    pub epoch: i64,
    pub nonce: String,
    pub request: String,
    pub input: i64,
    pub expires: i64,
}
pub trait DesktopDriver {
    fn execute(&mut self, grant: &Grant, seq: i64, now: i64, action: &Intent) -> Status;
}
pub trait BrowserDriver {
    fn execute(&self, action: &Intent) -> Status;
}
#[derive(Default)]
pub struct FakeDesktop {
    pub active: Option<Grant>,
    pub calls: i64,
    seq: i64,
    epoch: i64,
}
impl DesktopDriver for FakeDesktop {
    fn execute(&mut self, g: &Grant, seq: i64, now: i64, _: &Intent) -> Status {
        if self.active.as_ref() != Some(g)
            || now >= g.expires
            || g.epoch < self.epoch
            || seq
                != if g.epoch == self.epoch {
                    self.seq + 1
                } else {
                    1
                }
            || seq > 6
        {
            return Status::Interrupted;
        }
        self.epoch = g.epoch;
        self.seq = seq;
        self.calls += 1;
        Status::Verified
    }
}
pub mod pilot;
