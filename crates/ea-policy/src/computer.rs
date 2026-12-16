//! Independent of the shell security preset. All mandatory scopes must match.
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Observe,
    Confirm,
    DedicatedAuto,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub scope: String,
    pub enabled: bool,
    pub mode: Mode,
    pub host: String,
    pub target: String,
    pub resource: String,
    pub identity: String,
    pub actions: Vec<String>,
    pub expires_ms: i64,
    pub max_steps: u32,
}
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Allow,
    Ask,
    Handoff,
    Deny,
}
#[derive(Debug, Serialize)]
pub struct Decision {
    pub verdict: Verdict,
    pub reason_code: &'static str,
    pub matched_rule_ids: Vec<String>,
    pub effective_revision: String,
    pub allowed_alternatives: Vec<String>,
}
pub struct Context<'a> {
    pub authorized: bool,
    pub delegated: bool,
    pub delegation_valid: bool,
    pub now: i64,
    pub steps: u32,
    pub required: &'a [String],
    pub rules: &'a [Rule],
    pub revision: String,
}
pub fn evaluate_computer_action(c: &Context, target: &str, effect: &str) -> Decision {
    let mut d = Decision {
        verdict: Verdict::Deny,
        reason_code: "unauthorized",
        matched_rule_ids: vec![],
        effective_revision: c.revision.clone(),
        allowed_alternatives: vec![],
    };
    if !c.authorized || c.delegated && !c.delegation_valid {
        return d;
    }
    d.reason_code = "missing_scope";
    if c.required.len() < 6 || c.rules.len() != c.required.len() {
        return d;
    }
    let base = &c.rules[0];
    if c.required[0] != "enterprise" || c.required[1] != format!("host:{}", base.host) {
        return d;
    }
    let mut ask = matches!(effect, "send" | "publish" | "delete" | "upload");
    for (key, r) in c.required.iter().zip(c.rules) {
        if &r.scope != key || key.is_empty() {
            return d;
        }
        d.reason_code = "scope_denied";
        if !r.enabled
            || r.target != target
            || r.host != base.host
            || r.resource != base.resource
            || r.identity != base.identity
            || r.identity.is_empty()
            || r.host.is_empty()
            || r.resource.is_empty()
            || r.expires_ms <= c.now
            || r.max_steps <= c.steps
            || !r.actions.iter().any(|a| a == effect)
        {
            return d;
        }
        d.matched_rule_ids.push(key.clone());
        if r.mode == Mode::Observe && !matches!(effect, "inspect" | "read") {
            return d;
        }
        ask |= r.mode == Mode::Confirm;
    }
    (d.verdict, d.reason_code) = match effect {
        "login" | "mfa" | "payment" => (Verdict::Handoff, "human_required"),
        "read" | "inspect" | "download" | "edit_copy" | "export" | "send" | "publish"
        | "delete" | "upload"
            if ask =>
        {
            (Verdict::Ask, "approval_required")
        }
        "read" | "inspect" | "download" | "edit_copy" | "export" => {
            (Verdict::Allow, "within_scope")
        }
        _ => (Verdict::Deny, "unsupported_effect"),
    };
    d
}

impl Rule {
    /// A delegated editor may remove capabilities, but never redirect them,
    /// extend a grant or remove an existing confirmation requirement.
    pub fn restricts(&self, old: &Self) -> bool {
        let rank = |mode| match mode {
            Mode::Observe => 0,
            Mode::Confirm => 1,
            Mode::DedicatedAuto => 2,
        };
        self.scope == old.scope
            && self.target == old.target
            && self.resource == old.resource
            && self.identity == old.identity
            && self.host == old.host
            && (!self.enabled || old.enabled)
            && rank(self.mode) <= rank(old.mode)
            && self.expires_ms <= old.expires_ms
            && self.max_steps <= old.max_steps
            && self.actions.iter().all(|a| old.actions.contains(a))
            && !(old.mode == Mode::Confirm && self.mode == Mode::Observe)
    }
}
