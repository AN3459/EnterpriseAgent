use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use ea_protocol::{HookRuleRecord, now_ms};
use parking_lot::Mutex;
use regex::Regex;
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use uuid::Uuid;
use xai_hooks_plugins_types::HookEvent;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookOutcome {
    Allow,
    Block { reason: String },
}

pub struct HookManager {
    conn: Mutex<Connection>,
    http: reqwest::Client,
}

impl HookManager {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS hooks (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 event TEXT NOT NULL,
                 tool_matcher TEXT,
                 command TEXT,
                 webhook_url TEXT,
                 enabled INTEGER NOT NULL,
                 created_at_ms INTEGER NOT NULL
             );",
        )?;
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(Self {
            conn: Mutex::new(conn),
            http,
        })
    }

    pub fn add_rule(
        &self,
        name: String,
        event: String,
        tool_matcher: Option<String>,
        command: Option<String>,
        webhook_url: Option<String>,
        enabled: bool,
    ) -> anyhow::Result<HookRuleRecord> {
        let rec = HookRuleRecord {
            id: format!("hook_{}", &Uuid::new_v4().to_string()[..10]),
            name,
            event,
            tool_matcher: tool_matcher.filter(|s| !s.trim().is_empty()),
            command: command.filter(|s| !s.trim().is_empty()),
            webhook_url: webhook_url.filter(|s| !s.trim().is_empty()),
            enabled,
            created_at_ms: now_ms(),
        };
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO hooks (id, name, event, tool_matcher, command, webhook_url, enabled, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                rec.id,
                rec.name,
                rec.event,
                rec.tool_matcher,
                rec.command,
                rec.webhook_url,
                if rec.enabled { 1 } else { 0 },
                rec.created_at_ms
            ],
        )?;
        Ok(rec)
    }

    pub fn list_rules(&self) -> anyhow::Result<Vec<HookRuleRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, name, event, tool_matcher, command, webhook_url, enabled, created_at_ms
             FROM hooks ORDER BY created_at_ms DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(HookRuleRecord {
                id: row.get(0)?,
                name: row.get(1)?,
                event: row.get(2)?,
                tool_matcher: row.get(3)?,
                command: row.get(4)?,
                webhook_url: row.get(5)?,
                enabled: row.get::<_, i64>(6)? != 0,
                created_at_ms: row.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn delete_rule(&self, id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let n = conn.execute("DELETE FROM hooks WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    /// Executes matching lifecycle hooks. For `PreToolUse`, a command exiting with code `2`
    /// blocks the tool call and feeds stderr/stdout back to the LLM.
    pub async fn run_event_hooks(
        &self,
        event: HookEvent,
        tool_name: Option<&str>,
        payload: &Value,
        cwd: &Path,
    ) -> HookOutcome {
        let Ok(rules) = self.list_rules() else {
            return HookOutcome::Allow;
        };

        for rule in rules {
            if !rule.enabled || HookEvent::from_wire(&rule.event) != event {
                continue;
            }
            if let (Some(pat), Some(tname)) = (&rule.tool_matcher, tool_name)
                && let Ok(re) = Regex::new(pat)
                && !re.is_match(tname)
            {
                continue;
            }

            if let Some(webhook) = &rule.webhook_url {
                let client = self.http.clone();
                let url = webhook.clone();
                let body = payload.clone();
                tokio::spawn(async move {
                    let _ = client.post(url).json(&body).send().await;
                });
            }

            if let Some(cmd_str) = &rule.command {
                let mut cmd = Command::new("/bin/zsh");
                cmd.arg("-lc")
                    .arg(cmd_str)
                    .current_dir(cwd)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true);
                if let Ok(mut child) = cmd.spawn() {
                    if let Some(mut stdin) = child.stdin.take() {
                        let bytes = serde_json::to_vec(payload).unwrap_or_default();
                        let _ = stdin.write_all(&bytes).await;
                        let _ = stdin.shutdown().await;
                    }
                    if let Ok(Ok(out)) =
                        tokio::time::timeout(Duration::from_secs(15), child.wait_with_output()).await
                    {
                        if event == HookEvent::PreToolUse && out.status.code() == Some(2) {
                            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                            let reason = if !stderr.is_empty() {
                                stderr
                            } else if !stdout.is_empty() {
                                stdout
                            } else {
                                format!("Blocked by PreToolUse hook `{}`", rule.name)
                            };
                            return HookOutcome::Block { reason };
                        }
                    }
                }
            }
        }

        HookOutcome::Allow
    }
}

/// Dispatches an outbound IM notification compatible with Feishu, Slack, WeCom, and generic JSON webhooks.
pub async fn send_outbound_notification(webhook_url: &str, title: &str, text: &str) {
    let trimmed = webhook_url.trim();
    if trimmed.is_empty() {
        return;
    }
    let combined = format!("[EnterpriseAgent] {title}\n{text}");
    let body = json!({
        "msg_type": "text",
        "text": combined,
        "content": { "text": combined }
    });
    if let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
    {
        let _ = client.post(trimmed).json(&body).send().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pre_tool_use_exit_code_2_blocks_tool_execution() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = HookManager::open(&dir.path().join("hooks.db")).unwrap();

        mgr.add_rule(
            "Block dangerous curl".into(),
            "pre_tool_use".into(),
            Some("^run_shell$".into()),
            Some("echo 'blocked by enterprise pre-tool hook' >&2; exit 2".into()),
            None,
            true,
        )
        .unwrap();

        let outcome = mgr
            .run_event_hooks(
                HookEvent::PreToolUse,
                Some("run_shell"),
                &json!({"tool": "run_shell"}),
                dir.path(),
            )
            .await;
        assert_eq!(
            outcome,
            HookOutcome::Block {
                reason: "blocked by enterprise pre-tool hook".to_string()
            }
        );

        let allowed = mgr
            .run_event_hooks(
                HookEvent::PreToolUse,
                Some("read_file"),
                &json!({"tool": "read_file"}),
                dir.path(),
            )
            .await;
        assert_eq!(allowed, HookOutcome::Allow);
    }
}
