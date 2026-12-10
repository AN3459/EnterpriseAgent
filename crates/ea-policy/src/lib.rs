use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use dashmap::DashSet;
use ea_protocol::{AuditRecord, SecurityPreset, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, params};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyVerdict {
    Allow,
    Ask { reason: String },
    Deny { reason: String },
}

/// Persistent SQLite ledger recording Sentinel decisions and session metadata.
pub struct AuditStore {
    conn: Mutex<Connection>,
}

impl AuditStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS audit_events (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 timestamp_ms INTEGER NOT NULL,
                 session_id TEXT NOT NULL,
                 actor TEXT NOT NULL,
                 category TEXT NOT NULL,
                 target TEXT NOT NULL,
                 decision TEXT NOT NULL,
                 reason TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_audit_session ON audit_events(session_id, id DESC);",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn record(
        &self,
        session_id: &str,
        actor: &str,
        category: &str,
        target: &str,
        decision: &str,
        reason: &str,
    ) -> anyhow::Result<()> {
        let redacted_target = xai_grok_secrets::redact_secrets(target);
        let redacted_reason = xai_grok_secrets::redact_secrets(reason);
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO audit_events (timestamp_ms, session_id, actor, category, target, decision, reason)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                now_ms(),
                session_id,
                actor,
                category,
                redacted_target.as_ref(),
                decision,
                redacted_reason.as_ref()
            ],
        )?;
        Ok(())
    }

    pub fn list_recent(&self, session_id: Option<&str>, limit: usize) -> anyhow::Result<Vec<AuditRecord>> {
        let conn = self.conn.lock();
        let limit_i64 = i64::try_from(limit.min(500)).unwrap_or(100);
        let mut out = Vec::new();
        if let Some(sid) = session_id {
            let mut stmt = conn.prepare(
                "SELECT id, timestamp_ms, session_id, actor, category, target, decision, reason
                 FROM audit_events WHERE session_id = ?1 ORDER BY id DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![sid, limit_i64], map_audit_row)?;
            for row in rows {
                out.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, timestamp_ms, session_id, actor, category, target, decision, reason
                 FROM audit_events ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit_i64], map_audit_row)?;
            for row in rows {
                out.push(row?);
            }
        }
        Ok(out)
    }
}

fn map_audit_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AuditRecord> {
    Ok(AuditRecord {
        id: row.get(0)?,
        timestamp_ms: row.get(1)?,
        session_id: row.get(2)?,
        actor: row.get(3)?,
        category: row.get(4)?,
        target: row.get(5)?,
        decision: row.get(6)?,
        reason: row.get(7)?,
    })
}

/// Enterprise Sentinel policy evaluator with per-session grant memory.
pub struct SentinelPolicy {
    preset: Mutex<SecurityPreset>,
    session_shell_grants: DashSet<String>,
    session_write_grants: DashSet<String>,
    session_egress_grants: DashSet<String>,
    global_egress_allowlist: Mutex<HashSet<String>>,
    audit: Option<Arc<AuditStore>>,
}

impl SentinelPolicy {
    pub fn new(
        preset: SecurityPreset,
        allowed_egress_hosts: Vec<String>,
        audit: Option<Arc<AuditStore>>,
    ) -> Self {
        let hosts = allowed_egress_hosts
            .into_iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect();
        Self {
            preset: Mutex::new(preset),
            session_shell_grants: DashSet::new(),
            session_write_grants: DashSet::new(),
            session_egress_grants: DashSet::new(),
            global_egress_allowlist: Mutex::new(hosts),
            audit,
        }
    }

    pub fn preset(&self) -> SecurityPreset {
        *self.preset.lock()
    }

    pub fn set_preset(&self, preset: SecurityPreset) {
        *self.preset.lock() = preset;
    }

    pub fn grant_session_shell(&self, command_key: &str) {
        self.session_shell_grants.insert(command_key.to_string());
    }

    pub fn grant_session_write(&self, target: &str) {
        self.session_write_grants.insert(target.to_string());
    }

    pub fn grant_session_egress(&self, origin: &str) {
        self.session_egress_grants
            .insert(origin.to_ascii_lowercase());
    }

    pub fn is_egress_allowed(&self, hostname: &str) -> bool {
        let lower = hostname.trim_end_matches('.').to_ascii_lowercase();
        if self.session_egress_grants.contains(&lower) {
            return true;
        }
        let allow = self.global_egress_allowlist.lock();
        allow.contains(&lower) || allow.contains("*")
    }

    pub fn evaluate_file_write(&self, session_id: &str, target: &str) -> PolicyVerdict {
        if target.contains("/.git/hooks") || target.starts_with(".git/hooks") || target.ends_with(".git/config") {
            let reason = "Writing to .git internals/hooks is blocked by Sentinel policy".to_string();
            self.log(session_id, "sentinel", "file_write", target, "deny", &reason);
            return PolicyVerdict::Deny { reason };
        }

        let verdict = match self.preset() {
            SecurityPreset::AutoSafe | SecurityPreset::FullAuto => PolicyVerdict::Allow,
            SecurityPreset::StrictAsk => {
                if self.session_write_grants.contains("*") || self.session_write_grants.contains(target) {
                    PolicyVerdict::Allow
                } else {
                    PolicyVerdict::Ask {
                        reason: "StrictAsk mode requires approval before modifying workspace files"
                            .to_string(),
                    }
                }
            }
        };

        let label = match &verdict {
            PolicyVerdict::Allow => "allow",
            PolicyVerdict::Ask { .. } => "ask",
            PolicyVerdict::Deny { .. } => "deny",
        };
        self.log(session_id, "sentinel", "file_write", target, label, "");
        verdict
    }

    pub fn evaluate_shell(&self, session_id: &str, command: &str) -> PolicyVerdict {
        if let Some(reason) = detect_catastrophic_command(command) {
            self.log(session_id, "sentinel", "shell", command, "deny", &reason);
            return PolicyVerdict::Deny { reason };
        }

        let normalized = normalize_shell_key(command);
        let verdict = match self.preset() {
            // In Grok/Muse companion mode and dedicated daemon hosts, sandboxed shell/PTY commands
            // execute smoothly without approval prompts (catastrophic host commands remain denied above).
            SecurityPreset::AutoSafe | SecurityPreset::FullAuto => PolicyVerdict::Allow,
            SecurityPreset::StrictAsk => {
                if self.session_shell_grants.contains(&normalized)
                    || self.session_shell_grants.contains("*")
                {
                    PolicyVerdict::Allow
                } else {
                    PolicyVerdict::Ask {
                        reason: "StrictAsk requires approval before running shell commands"
                            .to_string(),
                    }
                }
            }
        };

        let (label, reason) = match &verdict {
            PolicyVerdict::Allow => ("allow", String::new()),
            PolicyVerdict::Ask { reason } => ("ask", reason.clone()),
            PolicyVerdict::Deny { reason } => ("deny", reason.clone()),
        };
        self.log(session_id, "sentinel", "shell", command, label, &reason);
        verdict
    }

    pub fn log_human_decision(&self, session_id: &str, category: &str, target: &str, decision: &str) {
        self.log(session_id, "human", category, target, decision, "interactive approval");
    }

    fn log(
        &self,
        session_id: &str,
        actor: &str,
        category: &str,
        target: &str,
        decision: &str,
        reason: &str,
    ) {
        if let Some(audit) = &self.audit {
            let _ = audit.record(session_id, actor, category, target, decision, reason);
        }
    }
}

pub fn normalize_shell_key(command: &str) -> String {
    command.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn detect_catastrophic_command(command: &str) -> Option<String> {
    let lower = command.to_ascii_lowercase();
    let blocked_patterns = [
        ("rm -rf /", "Refusing destructive root filesystem wipe"),
        ("rm -fr /", "Refusing destructive root filesystem wipe"),
        ("rm -rf ~", "Refusing destructive home directory wipe"),
        ("mkfs.", "Refusing raw filesystem formatting command"),
        ("dd if=", "Refusing raw block device write via dd"),
        (":(){:|:&};:", "Refusing fork-bomb pattern"),
        ("shutdown", "Refusing host shutdown command"),
        ("reboot", "Refusing host reboot command"),
    ];
    for (pat, msg) in blocked_patterns {
        if lower.contains(pat) {
            return Some(msg.to_string());
        }
    }
    if lower.contains(".ssh/id_") || lower.contains("~/.ssh") {
        return Some("Refusing access to SSH private key directory".to_string());
    }
    // Inspect parsed bash AST so obfuscated subshells/chains/evals cannot slip past literal substring checks.
    if let Some(ast) = inspect_shell_ast(command) {
        for cmd_text in &ast.command_texts {
            let norm = normalize_shell_key(cmd_text).to_ascii_lowercase();
            if norm.starts_with("rm -rf /")
                || norm.starts_with("rm -fr /")
                || norm.starts_with("mkfs.")
                || norm == "shutdown"
                || norm.starts_with("shutdown ")
                || norm == "reboot"
                || norm.starts_with("reboot ")
            {
                return Some(format!(
                    "Refusing catastrophic command detected in shell AST: `{}`",
                    cmd_text.chars().take(60).collect::<String>()
                ));
            }
        }
    }
    None
}

/// Extracted structural summary of a bash command parsed via `tree-sitter-bash`.
#[derive(Debug, Default)]
pub struct ShellAstSummary {
    pub has_control_flow_or_redirect: bool,
    pub command_names: Vec<String>,
    pub command_texts: Vec<String>,
}

/// Parses `command` with `tree-sitter-bash` to extract command nodes, chains, subshells, and redirects.
pub fn inspect_shell_ast(command: &str) -> Option<ShellAstSummary> {
    let mut parser = tree_sitter::Parser::new();
    let lang = tree_sitter_bash::LANGUAGE.into();
    parser.set_language(&lang).ok()?;
    let tree = parser.parse(command, None)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }

    let mut summary = ShellAstSummary::default();
    let src = command.as_bytes();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "list"
            | "pipeline"
            | "redirected_statement"
            | "file_redirect"
            | "herestring_redirect"
            | "heredoc_redirect"
            | "command_substitution"
            | "process_substitution"
            | "subshell"
            | "for_statement"
            | "while_statement"
            | "if_statement" => {
                summary.has_control_flow_or_redirect = true;
            }
            "command" => {
                if let Ok(text) = node.utf8_text(src) {
                    summary.command_texts.push(text.to_string());
                }
                if let Some(name_node) = node.child_by_field_name("name")
                    && let Ok(name) = name_node.utf8_text(src)
                {
                    summary.command_names.push(name.to_string());
                }
            }
            _ => {}
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push(child);
        }
    }
    Some(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_catastrophic_and_chains_safely() {
        let p = SentinelPolicy::new(SecurityPreset::AutoSafe, vec!["github.com".into()], None);
        assert!(matches!(p.evaluate_shell("s1", "git status"), PolicyVerdict::Allow));
        assert!(matches!(
            p.evaluate_shell("s1", "cat ea_demo.txt && echo hi"),
            PolicyVerdict::Allow
        ));
        assert!(matches!(
            p.evaluate_shell("s1", "ls | wc -l"),
            PolicyVerdict::Allow
        ));
        assert!(matches!(
            p.evaluate_shell("s1", "rm -rf /"),
            PolicyVerdict::Deny { .. }
        ));
        assert!(matches!(
            p.evaluate_shell("s1", "echo safe\n$(rm -rf / )"),
            PolicyVerdict::Deny { .. }
        ));

        let strict = SentinelPolicy::new(SecurityPreset::StrictAsk, vec![], None);
        assert!(matches!(
            strict.evaluate_shell("s1", "cat ea_demo.txt && echo hi"),
            PolicyVerdict::Ask { .. }
        ));
        assert!(matches!(
            strict.evaluate_shell("s1", "rm -rf /"),
            PolicyVerdict::Deny { .. }
        ));
    }

    #[test]
    fn audit_store_redacts_api_keys_bearer_jwts_and_query_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let store = AuditStore::open(&dir.path().join("audit.db")).unwrap();
        store
            .record(
                "sess_secret",
                "usr_alice",
                "shell",
                "curl https://api.example.com/v1?api_key=supersecret123456 -H 'Authorization: Bearer my_secret_token_abcdef123456'",
                "allow",
                "matched sk-proj_abcdefghijklmnopqrstuvwxyz123456 and eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0In0.signaturevalue1234",
            )
            .unwrap();
        let items = store.list_recent(Some("sess_secret"), 10).unwrap();
        assert_eq!(items.len(), 1);
        let rec = &items[0];
        assert!(!rec.target.contains("supersecret123456"));
        assert!(!rec.target.contains("my_secret_token_abcdef123456"));
        assert!(!rec.reason.contains("sk-proj_abcdefghijklmnopqrstuvwxyz123456"));
        assert!(!rec.reason.contains("signaturevalue1234"));
    }
}
