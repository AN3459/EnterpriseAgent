//! Team Bot shared-learning review queue.
//!
//! Collaborators can propose memories/skills, but proposals stay dormant until an Owner/Manager
//! approves them. This closes the "unreviewed teammate poisons shared memory" governance hole.

use std::path::Path;

use ea_protocol::{TeamReviewItem, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ReviewProposal {
    pub agent_id: String,
    pub kind: String,
    pub key_or_name: String,
    pub summary: String,
    pub proposed_content: String,
    pub tags: Vec<String>,
    pub proposer_id: Option<String>,
    pub proposer_name: Option<String>,
    pub source_session_id: Option<String>,
}

pub struct TeamReviewStore {
    conn: Mutex<Connection>,
}

impl TeamReviewStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS team_review_items (
                 id TEXT PRIMARY KEY,
                 agent_id TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 status TEXT NOT NULL DEFAULT 'pending',
                 key_or_name TEXT NOT NULL,
                 summary TEXT NOT NULL DEFAULT '',
                 proposed_content TEXT NOT NULL,
                 tags_json TEXT NOT NULL DEFAULT '[]',
                 proposer_id TEXT,
                 proposer_name TEXT,
                 source_session_id TEXT,
                 reviewer_id TEXT,
                 reviewer_name TEXT,
                 review_note TEXT,
                 created_at_ms INTEGER NOT NULL,
                 reviewed_at_ms INTEGER
             );
             CREATE INDEX IF NOT EXISTS idx_team_reviews_agent_status
                 ON team_review_items(agent_id, status, created_at_ms DESC);",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn create(&self, proposal: ReviewProposal) -> anyhow::Result<TeamReviewItem> {
        if !matches!(proposal.kind.as_str(), "memory" | "skill" | "soul") {
            anyhow::bail!("review kind must be `memory`, `skill`, or `soul`");
        }
        if proposal.key_or_name.trim().is_empty() || proposal.proposed_content.trim().is_empty() {
            anyhow::bail!("review key/name and content are required");
        }
        let pending: i64 = self.conn.lock().query_row(
            "SELECT COUNT(*) FROM team_review_items WHERE agent_id = ?1 AND status = 'pending'",
            params![proposal.agent_id],
            |r| r.get(0),
        )?;
        if pending >= 100 {
            anyhow::bail!("pending review queue is full (limit 100)");
        }
        let now = now_ms();
        let rec = TeamReviewItem {
            id: format!("rev_{}", &Uuid::new_v4().to_string()[..12]),
            agent_id: proposal.agent_id,
            kind: proposal.kind,
            status: "pending".to_string(),
            key_or_name: proposal.key_or_name.trim().to_string(),
            summary: proposal.summary.trim().to_string(),
            proposed_content: proposal.proposed_content.trim().to_string(),
            tags: proposal.tags,
            proposer_id: proposal.proposer_id,
            proposer_name: proposal.proposer_name,
            source_session_id: proposal.source_session_id,
            reviewer_id: None,
            reviewer_name: None,
            review_note: None,
            created_at_ms: now,
            reviewed_at_ms: None,
        };
        let tags_json = serde_json::to_string(&rec.tags)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO team_review_items (
                 id, agent_id, kind, status, key_or_name, summary, proposed_content, tags_json,
                 proposer_id, proposer_name, source_session_id, reviewer_id, reviewer_name,
                 review_note, created_at_ms, reviewed_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL, NULL, NULL, ?12, NULL)",
            params![
                rec.id,
                rec.agent_id,
                rec.kind,
                rec.status,
                rec.key_or_name,
                rec.summary,
                rec.proposed_content,
                tags_json,
                rec.proposer_id,
                rec.proposer_name,
                rec.source_session_id,
                rec.created_at_ms,
            ],
        )?;
        Ok(rec)
    }

    pub fn get(&self, id: &str) -> anyhow::Result<Option<TeamReviewItem>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, agent_id, kind, status, key_or_name, summary, proposed_content, tags_json,
                    proposer_id, proposer_name, source_session_id, reviewer_id, reviewer_name,
                    review_note, created_at_ms, reviewed_at_ms
             FROM team_review_items WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map(params![id], Self::row_to_item)?;
        Ok(rows.next().transpose()?)
    }

    pub fn list(&self, agent_id: &str, status: Option<&str>) -> anyhow::Result<Vec<TeamReviewItem>> {
        let conn = self.conn.lock();
        let mut out = Vec::new();
        if let Some(status) = status {
            let mut stmt = conn.prepare(
                "SELECT id, agent_id, kind, status, key_or_name, summary, proposed_content, tags_json,
                        proposer_id, proposer_name, source_session_id, reviewer_id, reviewer_name,
                        review_note, created_at_ms, reviewed_at_ms
                 FROM team_review_items WHERE agent_id = ?1 AND status = ?2
                 ORDER BY created_at_ms DESC",
            )?;
            for row in stmt.query_map(params![agent_id, status], Self::row_to_item)? {
                out.push(row?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, agent_id, kind, status, key_or_name, summary, proposed_content, tags_json,
                        proposer_id, proposer_name, source_session_id, reviewer_id, reviewer_name,
                        review_note, created_at_ms, reviewed_at_ms
                 FROM team_review_items WHERE agent_id = ?1 ORDER BY created_at_ms DESC",
            )?;
            for row in stmt.query_map(params![agent_id], Self::row_to_item)? {
                out.push(row?);
            }
        }
        Ok(out)
    }

    pub fn resolve(
        &self,
        id: &str,
        approve: bool,
        reviewer_id: &str,
        reviewer_name: &str,
        note: Option<&str>,
    ) -> anyhow::Result<Option<TeamReviewItem>> {
        let Some(existing) = self.get(id)? else {
            return Ok(None);
        };
        if existing.status != "pending" {
            anyhow::bail!("review item is already {}", existing.status);
        }
        let status = if approve { "approved" } else { "rejected" };
        let now = now_ms();
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE team_review_items SET status = ?1, reviewer_id = ?2, reviewer_name = ?3,
                        review_note = ?4, reviewed_at_ms = ?5 WHERE id = ?6",
                params![status, reviewer_id, reviewer_name, note, now, id],
            )?;
        }
        self.get(id)
    }

    fn row_to_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<TeamReviewItem> {
        let tags_json: String = row.get(7)?;
        Ok(TeamReviewItem {
            id: row.get(0)?,
            agent_id: row.get(1)?,
            kind: row.get(2)?,
            status: row.get(3)?,
            key_or_name: row.get(4)?,
            summary: row.get(5)?,
            proposed_content: row.get(6)?,
            tags: serde_json::from_str(&tags_json).unwrap_or_default(),
            proposer_id: row.get(8)?,
            proposer_name: row.get(9)?,
            source_session_id: row.get(10)?,
            reviewer_id: row.get(11)?,
            reviewer_name: row.get(12)?,
            review_note: row.get(13)?,
            created_at_ms: row.get(14)?,
            reviewed_at_ms: row.get(15)?,
        })
    }
}
