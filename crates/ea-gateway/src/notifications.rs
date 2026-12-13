//! Persistent per-employee notification inbox.

use std::path::Path;

use ea_protocol::{NotificationPriority, NotificationRecord, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use uuid::Uuid;

pub struct NotificationStore {
    conn: Mutex<Connection>,
}

impl NotificationStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS notifications (
                 id TEXT PRIMARY KEY,
                 recipient_principal_id TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 priority TEXT NOT NULL DEFAULT 'info',
                 title TEXT NOT NULL,
                 body TEXT NOT NULL,
                 agent_id TEXT,
                 agent_name TEXT,
                 target_session_id TEXT,
                 report_session_id TEXT,
                 routine_id TEXT,
                 proactive_message_id TEXT,
                 run_id TEXT,
                 read_at_ms INTEGER,
                 created_at_ms INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_notifications_recipient
                 ON notifications(recipient_principal_id, created_at_ms DESC);",
        )?;
        for col in ["proactive_message_id", "run_id"] {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('notifications') WHERE name=?1)",
                    [col],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if !exists {
                conn.execute(&format!("ALTER TABLE notifications ADD COLUMN {col} TEXT"), [])?;
            }
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert(
        &self,
        recipient_principal_id: &str,
        kind: &str,
        priority: NotificationPriority,
        title: &str,
        body: &str,
        agent_id: Option<&str>,
        agent_name: Option<&str>,
        target_session_id: Option<&str>,
        report_session_id: Option<&str>,
        routine_id: Option<&str>,
    ) -> anyhow::Result<NotificationRecord> {
        self.insert_with_proactive(
            recipient_principal_id,
            kind,
            priority,
            title,
            body,
            agent_id,
            agent_name,
            target_session_id,
            report_session_id,
            routine_id,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_with_proactive(
        &self,
        recipient_principal_id: &str,
        kind: &str,
        priority: NotificationPriority,
        title: &str,
        body: &str,
        agent_id: Option<&str>,
        agent_name: Option<&str>,
        target_session_id: Option<&str>,
        report_session_id: Option<&str>,
        routine_id: Option<&str>,
        proactive_message_id: Option<&str>,
        run_id: Option<&str>,
    ) -> anyhow::Result<NotificationRecord> {
        let clean_title = xai_grok_secrets::redact_secrets(title);
        let clean_body = xai_grok_secrets::redact_secrets(body);
        let rec = NotificationRecord {
            id: format!("ntf_{}", &Uuid::new_v4().to_string()[..12]),
            recipient_principal_id: recipient_principal_id.to_string(),
            kind: kind.to_string(),
            priority,
            title: clean_title.chars().take(200).collect(),
            body: clean_body.chars().take(2000).collect(),
            agent_id: agent_id.map(ToString::to_string),
            agent_name: agent_name.map(ToString::to_string),
            target_session_id: target_session_id.map(ToString::to_string),
            report_session_id: report_session_id.map(ToString::to_string),
            routine_id: routine_id.map(ToString::to_string),
            proactive_message_id: proactive_message_id.map(ToString::to_string),
            run_id: run_id.map(ToString::to_string),
            read_at_ms: None,
            created_at_ms: now_ms(),
        };
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO notifications (
               id, recipient_principal_id, kind, priority, title, body, agent_id, agent_name,
               target_session_id, report_session_id, routine_id, proactive_message_id, run_id,
               read_at_ms, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, NULL, ?14)",
            params![
                rec.id,
                rec.recipient_principal_id,
                rec.kind,
                priority_str(rec.priority),
                rec.title,
                rec.body,
                rec.agent_id,
                rec.agent_name,
                rec.target_session_id,
                rec.report_session_id,
                rec.routine_id,
                rec.proactive_message_id,
                rec.run_id,
                rec.created_at_ms,
            ],
        )?;
        // Keep a bounded, useful inbox per employee.
        conn.execute(
            "DELETE FROM notifications WHERE recipient_principal_id = ?1 AND id NOT IN (
               SELECT id FROM notifications WHERE recipient_principal_id = ?1
               ORDER BY created_at_ms DESC LIMIT 500
             )",
            params![rec.recipient_principal_id],
        )?;
        Ok(rec)
    }

    pub fn list_for_principal(
        &self,
        principal_id: &str,
        unread_only: bool,
        limit: usize,
    ) -> anyhow::Result<Vec<NotificationRecord>> {
        let conn = self.conn.lock();
        let limit = i64::try_from(limit.clamp(1, 200)).unwrap_or(50);
        let mut out = Vec::new();
        if unread_only {
            let mut stmt = conn.prepare(
                "SELECT id, recipient_principal_id, kind, priority, title, body, agent_id,
                        agent_name, target_session_id, report_session_id, routine_id,
                        proactive_message_id, run_id, read_at_ms, created_at_ms
                 FROM notifications WHERE recipient_principal_id = ?1 AND read_at_ms IS NULL
                 ORDER BY created_at_ms DESC LIMIT ?2",
            )?;
            for row in stmt.query_map(params![principal_id, limit], map_row)? {
                out.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, recipient_principal_id, kind, priority, title, body, agent_id,
                        agent_name, target_session_id, report_session_id, routine_id,
                        proactive_message_id, run_id, read_at_ms, created_at_ms
                 FROM notifications WHERE recipient_principal_id = ?1
                 ORDER BY created_at_ms DESC LIMIT ?2",
            )?;
            for row in stmt.query_map(params![principal_id, limit], map_row)? {
                out.push(row?);
            }
        }
        Ok(out)
    }

    pub fn count_unread(&self, principal_id: &str) -> usize {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT COUNT(*) FROM notifications WHERE recipient_principal_id = ?1 AND read_at_ms IS NULL",
            params![principal_id],
            |row| row.get::<_, i64>(0),
        )
        .ok()
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
    }

    pub fn mark_read(&self, principal_id: &str, id: &str) -> anyhow::Result<usize> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE notifications SET read_at_ms = COALESCE(read_at_ms, ?1)
                 WHERE id = ?2 AND recipient_principal_id = ?3",
                params![now_ms(), id, principal_id],
            )?;
        }
        Ok(self.count_unread(principal_id))
    }

    pub fn mark_all_read(&self, principal_id: &str) -> anyhow::Result<usize> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE notifications SET read_at_ms = ?1
                 WHERE recipient_principal_id = ?2 AND read_at_ms IS NULL",
                params![now_ms(), principal_id],
            )?;
        }
        Ok(0)
    }

    pub fn clear_read(&self, principal_id: &str) -> anyhow::Result<usize> {
        let conn = self.conn.lock();
        let n = conn.execute(
            "DELETE FROM notifications WHERE recipient_principal_id = ?1 AND read_at_ms IS NOT NULL",
            params![principal_id],
        )?;
        Ok(n)
    }
}

fn priority_str(priority: NotificationPriority) -> &'static str {
    match priority {
        NotificationPriority::Info => "info",
        NotificationPriority::Success => "success",
        NotificationPriority::Warning => "warning",
        NotificationPriority::Urgent => "urgent",
    }
}

fn parse_priority(value: &str) -> NotificationPriority {
    match value {
        "success" => NotificationPriority::Success,
        "warning" => NotificationPriority::Warning,
        "urgent" => NotificationPriority::Urgent,
        _ => NotificationPriority::Info,
    }
}

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<NotificationRecord> {
    Ok(NotificationRecord {
        id: row.get(0)?,
        recipient_principal_id: row.get(1)?,
        kind: row.get(2)?,
        priority: parse_priority(&row.get::<_, String>(3)?),
        title: row.get(4)?,
        body: row.get(5)?,
        agent_id: row.get(6).ok().flatten(),
        agent_name: row.get(7).ok().flatten(),
        target_session_id: row.get(8).ok().flatten(),
        report_session_id: row.get(9).ok().flatten(),
        routine_id: row.get(10).ok().flatten(),
        proactive_message_id: row.get(11).ok().flatten(),
        run_id: row.get(12).ok().flatten(),
        read_at_ms: row.get(13).ok().flatten(),
        created_at_ms: row.get(14)?,
    })
}

/// Builds the gateway notification callback injected into every session tool environment.
pub fn notification_sink(
    state: std::sync::Weak<crate::GatewayState>,
) -> ea_core::tools::NotificationSinkFn {
    std::sync::Arc::new(move |req: ea_core::tools::NotifySinkRequest| {
        let Some(state) = state.upgrade() else {
            return;
        };
        let agent = req
            .agent_id
            .as_deref()
            .and_then(|id| state.agent_store.get(id).ok().flatten());
        let recipient = if !req.caller_id.trim().is_empty() {
            req.caller_id.clone()
        } else {
            agent
                .as_ref()
                .map(|a| a.owner_id.clone())
                .unwrap_or_else(|| "usr_alice".to_string())
        };
        let agent_name = agent.as_ref().map(|a| a.name.clone());
        let target_session = if req.session_id.is_empty() {
            None
        } else if req.session_id.starts_with("rtw_") || req.session_id.starts_with("[Routine]") {
            crate::resolve_main_chat_session(&state, req.agent_id.as_deref(), &recipient)
        } else {
            Some(req.session_id.to_string())
        };
        let priority = match req.priority.as_str() {
            "success" => NotificationPriority::Success,
            "warning" => NotificationPriority::Warning,
            "urgent" => NotificationPriority::Urgent,
            _ => NotificationPriority::Info,
        };
        let _ = state.create_user_notification(
            &recipient,
            "reminder",
            priority,
            &req.title,
            &req.body,
            req.agent_id.as_deref(),
            agent_name.as_deref(),
            target_session.as_deref(),
            None,
            None,
        );
    })
}

/// Builds the gateway approval notifier. It fans out to the requester and every authorized approver.
pub fn approval_notifier(
    state: std::sync::Weak<crate::GatewayState>,
) -> ea_core::tools::ApprovalNotifyFn {
    std::sync::Arc::new(move |notice: ea_core::tools::ApprovalNotice| {
        let Some(state) = state.upgrade() else {
            return;
        };
        let agent = notice
            .agent_id
            .as_deref()
            .and_then(|id| state.agent_store.get(id).ok().flatten());
        let mut recipients = Vec::new();
        let Ok(meta) = state.session_store.get(&notice.session_id) else { return };
        if let Some(meta) = meta && meta.department_id.is_some()
        {
            let Some(profile) = agent.as_ref() else { return };
            if state.executions.register_approval(&notice, profile, &meta).is_err() {
                if let Some(handle) = state.sessions.get(&notice.session_id) {
                    handle.shutdown();
                }
                return;
            }
            if let Some(owner) = meta.caller_id.as_deref()
                && profile.can_approve(owner) && state.department_access(&meta, owner)
            {
                recipients.push(owner.to_owned());
            }
        } else {
            if let Some(requester) = notice.requester_id.as_deref() {
                recipients.push(requester.to_string());
            }
            if let Some(agent) = &agent {
                recipients.push(agent.owner_id.clone());
                recipients.extend(agent.approver_ids.iter().cloned());
                recipients.extend(agent.managers.iter().cloned());
            }
            recipients.sort();
            recipients.dedup();
            if recipients.is_empty() {
                recipients.push("usr_alice".to_string());
            }
        }
        let agent_name = agent.as_ref().map(|a| a.name.as_str());
        let body = if notice.detail.trim().is_empty() {
            format!("Approval `{}` is waiting for your decision.", notice.approval_id)
        } else {
            notice.detail.clone()
        };
        let kind = if notice.category == ea_protocol::ApprovalCategory::ConnectorWrite {
            "connector_approval_required"
        } else {
            "approval_required"
        };
        for recipient in recipients {
            let _ = state.create_user_notification(
                &recipient,
                kind,
                NotificationPriority::Urgent,
                &format!("Approval required: {}", notice.title),
                &body,
                notice.agent_id.as_deref(),
                agent_name,
                Some(&notice.session_id),
                None,
                None,
            );
        }
    })
}

/// Callback used by core memory mutations to invalidate docs and summaries in real time.
pub fn memory_change_notifier(
    state: std::sync::Weak<crate::GatewayState>,
) -> std::sync::Arc<dyn Fn(&str) + Send + Sync> {
    std::sync::Arc::new(move |agent_id: &str| {
        if let Some(state) = state.upgrade() {
            state.notify_agent_state_changed(
                agent_id,
                &["memoryFacts", "teamSummary", "memoryDoc"],
            );
        }
    })
}

/// Generic state invalidation bridge used by core tools and background workers.
pub fn state_change_notifier(
    state: std::sync::Weak<crate::GatewayState>,
) -> ea_core::tools::StateChangeNotifierFn {
    std::sync::Arc::new(move |agent_id: &str, families: &[&str]| {
        if let Some(state) = state.upgrade() {
            state.notify_agent_state_changed(agent_id, families);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_store_redacts_secrets_in_title_and_body() {
        let dir = tempfile::tempdir().unwrap();
        let store = NotificationStore::open(&dir.path().join("ntf.db")).unwrap();
        let rec = store
            .insert(
                "usr_alice",
                "info",
                NotificationPriority::Info,
                "Alert password=topsecretpassword99",
                "Webhook failed with token sk-test_abcdefghijklmnopqrstuvwxyz0123 and https://hooks.example.com/cb?token=verysecretparam",
                None,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        assert!(!rec.title.contains("topsecretpassword99"));
        assert!(!rec.body.contains("sk-test_abcdefghijklmnopqrstuvwxyz0123"));
        assert!(!rec.body.contains("verysecretparam"));
    }
}
