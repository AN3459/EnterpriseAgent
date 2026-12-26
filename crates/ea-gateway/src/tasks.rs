//! Persistent Task Threads (`agent_tasks`) backing `/api/agents/{id}/tasks`.
//!
//! Task metadata is intentionally isolated by owner principal ID: two employees can start
//! independent task threads from the same group message without sharing unread/blocking state.

use std::path::Path;

use ea_protocol::{AgentTaskView, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTaskRecord {
    pub task_id: String,
    pub agent_id: String,
    pub owner_principal_id: String,
    pub parent_session_id: Option<String>,
    pub thread_session_id: String,
    pub source_entry_seq: Option<u64>,
    pub source_quote: Option<String>,
    pub title: String,
    pub status: String,
    pub pinned_at_ms: Option<i64>,
    pub last_read_seq: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub completed_at_ms: Option<i64>,
}

impl AgentTaskRecord {
    pub fn to_view(&self, runtime_state: &str, unread_count: u64) -> AgentTaskView {
        AgentTaskView {
            collaboration: None,
            task_id: self.task_id.clone(),
            agent_id: self.agent_id.clone(),
            owner_principal_id: self.owner_principal_id.clone(),
            parent_session_id: self.parent_session_id.clone(),
            thread_session_id: self.thread_session_id.clone(),
            source_entry_seq: self.source_entry_seq,
            source_quote: self.source_quote.clone(),
            title: self.title.clone(),
            status: self.status.clone(),
            pinned_at_ms: self.pinned_at_ms,
            last_read_seq: self.last_read_seq,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            completed_at_ms: self.completed_at_ms,
            runtime_state: runtime_state.to_string(),
            unread_count,
        }
    }
}

pub struct AgentTaskStore {
    conn: Mutex<Connection>,
}

impl AgentTaskStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS agent_tasks (
                 task_id TEXT PRIMARY KEY,
                 agent_id TEXT NOT NULL,
                 owner_principal_id TEXT NOT NULL,
                 parent_session_id TEXT,
                 thread_session_id TEXT NOT NULL UNIQUE,
                 source_entry_seq INTEGER,
                 source_quote TEXT,
                 title TEXT NOT NULL,
                 status TEXT NOT NULL DEFAULT 'open',
                 pinned_at_ms INTEGER,
                 last_read_seq INTEGER NOT NULL DEFAULT 0,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 completed_at_ms INTEGER
             );
             CREATE INDEX IF NOT EXISTS idx_agent_tasks_agent_owner
                 ON agent_tasks(agent_id, owner_principal_id, updated_at_ms DESC);",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create(
        &self,
        agent_id: &str,
        owner_principal_id: &str,
        parent_session_id: Option<&str>,
        thread_session_id: &str,
        source_entry_seq: Option<u64>,
        source_quote: Option<&str>,
        title: &str,
    ) -> anyhow::Result<AgentTaskRecord> {
        let now = now_ms();
        let rec = AgentTaskRecord {
            task_id: format!("task_{}", &Uuid::new_v4().to_string()[..12]),
            agent_id: agent_id.to_string(),
            owner_principal_id: owner_principal_id.to_string(),
            parent_session_id: parent_session_id.map(str::to_string),
            thread_session_id: thread_session_id.to_string(),
            source_entry_seq,
            source_quote: source_quote.map(str::to_string),
            title: title.trim().to_string(),
            status: "open".to_string(),
            pinned_at_ms: None,
            last_read_seq: 0,
            created_at_ms: now,
            updated_at_ms: now,
            completed_at_ms: None,
        };
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO agent_tasks (
                 task_id, agent_id, owner_principal_id, parent_session_id, thread_session_id,
                 source_entry_seq, source_quote, title, status, pinned_at_ms, last_read_seq,
                 created_at_ms, updated_at_ms, completed_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, 0, ?10, ?11, NULL)",
            params![
                rec.task_id,
                rec.agent_id,
                rec.owner_principal_id,
                rec.parent_session_id,
                rec.thread_session_id,
                rec.source_entry_seq.map(|v| i64::try_from(v).unwrap_or(i64::MAX)),
                rec.source_quote,
                rec.title,
                rec.status,
                rec.created_at_ms,
                rec.updated_at_ms,
            ],
        )?;
        Ok(rec)
    }

    pub fn get(&self, task_id: &str) -> anyhow::Result<Option<AgentTaskRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT task_id, agent_id, owner_principal_id, parent_session_id, thread_session_id,
                    source_entry_seq, source_quote, title, status, pinned_at_ms, last_read_seq,
                    created_at_ms, updated_at_ms, completed_at_ms
             FROM agent_tasks WHERE task_id = ?1",
        )?;
        let mut rows = stmt.query_map(params![task_id], Self::row_to_record)?;
        Ok(rows.next().transpose()?)
    }

    pub fn list_for_owner(
        &self,
        agent_id: &str,
        owner_principal_id: &str,
        include_recently_done: bool,
    ) -> anyhow::Result<Vec<AgentTaskRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT task_id, agent_id, owner_principal_id, parent_session_id, thread_session_id,
                    source_entry_seq, source_quote, title, status, pinned_at_ms, last_read_seq,
                    created_at_ms, updated_at_ms, completed_at_ms
             FROM agent_tasks WHERE agent_id = ?1 AND owner_principal_id = ?2
             ORDER BY (pinned_at_ms IS NULL), pinned_at_ms DESC, updated_at_ms DESC",
        )?;
        let rows = stmt.query_map(params![agent_id, owner_principal_id], Self::row_to_record)?;
        let cutoff = now_ms() - 3 * 24 * 3600 * 1000;
        let mut out = Vec::new();
        for r in rows {
            let rec = r?;
            if rec.status == "done" {
                if !include_recently_done {
                    continue;
                }
                if rec.pinned_at_ms.is_none()
                    && rec.completed_at_ms.is_none_or(|completed| completed < cutoff)
                {
                    continue;
                }
            }
            out.push(rec);
        }
        Ok(out)
    }

    pub fn update(
        &self,
        task_id: &str,
        status: Option<&str>,
        pinned: Option<bool>,
        last_read_seq: Option<u64>,
        title: Option<&str>,
    ) -> anyhow::Result<Option<AgentTaskRecord>> {
        let Some(existing) = self.get(task_id)? else {
            return Ok(None);
        };
        let now = now_ms();
        let new_status = match status {
            Some("done") => "done",
            Some("open") => "open",
            Some(_) => return Err(anyhow::anyhow!("status must be `open` or `done`")),
            None => existing.status.as_str(),
        };
        let completed_at_ms = if new_status == "done" {
            existing.completed_at_ms.or(Some(now))
        } else {
            None
        };
        let pinned_at_ms = match pinned {
            Some(true) => existing.pinned_at_ms.or(Some(now)),
            Some(false) => None,
            None => existing.pinned_at_ms,
        };
        let next_title = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or(existing.title.as_str());
        let next_read = last_read_seq.unwrap_or(existing.last_read_seq);
        let conn = self.conn.lock();
        conn.execute(
            "UPDATE agent_tasks SET status = ?1, pinned_at_ms = ?2, last_read_seq = ?3,
                    title = ?4, updated_at_ms = ?5, completed_at_ms = ?6 WHERE task_id = ?7",
            params![
                new_status,
                pinned_at_ms,
                i64::try_from(next_read).unwrap_or(i64::MAX),
                next_title,
                now,
                completed_at_ms,
                task_id,
            ],
        )?;
        drop(conn);
        self.get(task_id)
    }

    pub fn delete_for_thread_session(&self, session_id: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "DELETE FROM agent_tasks WHERE thread_session_id = ?1",
            params![session_id],
        );
        Ok(())
    }

    fn row_to_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentTaskRecord> {
        let source_seq: Option<i64> = row.get(5)?;
        let last_read: i64 = row.get(10)?;
        Ok(AgentTaskRecord {
            task_id: row.get(0)?,
            agent_id: row.get(1)?,
            owner_principal_id: row.get(2)?,
            parent_session_id: row.get(3)?,
            thread_session_id: row.get(4)?,
            source_entry_seq: source_seq.and_then(|v| u64::try_from(v).ok()),
            source_quote: row.get(6)?,
            title: row.get(7)?,
            status: row.get(8)?,
            pinned_at_ms: row.get(9)?,
            last_read_seq: u64::try_from(last_read).unwrap_or(0),
            created_at_ms: row.get(11)?,
            updated_at_ms: row.get(12)?,
            completed_at_ms: row.get(13)?,
        })
    }
}
