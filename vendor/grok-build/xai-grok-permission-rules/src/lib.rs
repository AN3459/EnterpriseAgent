//! Decoupled Grok permission rule engine (zero `~/.grok` implicit IO, zero single-user config coupling).

#![allow(dead_code, unused_imports)]
#![deny(clippy::indexing_slicing)]

pub mod bash_command_splitting;
pub mod bash_permission_script;
pub mod domain;
pub mod env_risk;
pub mod exec_risk;
pub mod gate_preflight;
pub mod git_content_filters;
pub mod policy;
pub mod reasons;
pub mod repo;
pub mod rules;
pub mod shell_access;
pub mod source_identity;
pub mod types;
pub mod util;

#[cfg(test)]
mod test_support;
#[cfg(test)]
pub(crate) use test_support::{ENV_TEST_LOCK, TestEnvGuard, capturing_warn_logs};
