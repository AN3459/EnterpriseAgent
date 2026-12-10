//! Multi-tenant SQLite FTS5 + BM25 session search index powered by `xai-grok-session-search`.
//! Every query result is filtered through EnterpriseAgent RBAC visibility before returning to callers.

use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use serde::Serialize;
use xai_grok_session_search::fts::{SessionDoc, SessionSearchIndex};

#[derive(Debug, Clone, Serialize)]
pub struct SessionSearchHit {
    pub session_id: String,
    pub cwd: String,
    pub title: String,
    pub updated_at_unix: i64,
    pub score: f32,
    pub matched_fields: Vec<String>,
    pub snippet: Option<String>,
}

pub struct GatewaySessionSearch {
    db_path: PathBuf,
    index: Mutex<SessionSearchIndex>,
}

impl GatewaySessionSearch {
    pub fn open(data_dir: &Path) -> anyhow::Result<Self> {
        let db_path = data_dir.join("sessions").join("session_search.sqlite");
        let index = SessionSearchIndex::open_or_create(&db_path)?;
        Ok(Self {
            db_path,
            index: Mutex::new(index),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn upsert_session(
        &self,
        session_id: &str,
        cwd: &str,
        title: &str,
        updated_at_unix: i64,
        content: &str,
    ) -> anyhow::Result<()> {
        let content_hash = blake3::hash(content.as_bytes()).to_hex().to_string();
        let idx = self.index.lock();
        if idx
            .get_content_hash(session_id)
            .ok()
            .flatten()
            .as_deref()
            == Some(content_hash.as_str())
        {
            return Ok(());
        }
        let doc = SessionDoc {
            session_id: session_id.to_string(),
            cwd: cwd.to_string(),
            updated_at_unix,
            title: title.to_string(),
            content: content.to_string(),
            content_hash,
        };
        idx.upsert_doc(&doc)?;
        Ok(())
    }

    pub fn delete_session(&self, session_id: &str) -> anyhow::Result<()> {
        self.index.lock().delete_doc(session_id)?;
        Ok(())
    }

    /// Runs BM25 FTS5 search and applies caller RBAC visibility predicate `is_visible`.
    pub fn search_visible<F>(
        &self,
        query: &str,
        cwd: Option<&str>,
        limit: usize,
        mut is_visible: F,
    ) -> anyhow::Result<Vec<SessionSearchHit>>
    where
        F: FnMut(&str) -> bool,
    {
        let fetch_limit = limit.clamp(1, 100).saturating_mul(4).min(200);
        let res = self
            .index
            .lock()
            .query(query, cwd, fetch_limit, 0, true)?;
        let mut hits = Vec::new();
        for row in res.results {
            if !is_visible(&row.session_id) {
                continue;
            }
            hits.push(SessionSearchHit {
                session_id: row.session_id,
                cwd: row.cwd,
                title: row.title,
                updated_at_unix: row.updated_at_unix,
                score: row.score,
                matched_fields: row.matched_fields,
                snippet: row.snippet,
            });
            if hits.len() >= limit {
                break;
            }
        }
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts5_bm25_search_filters_strictly_by_rbac_visibility() {
        let dir = tempfile::tempdir().unwrap();
        let search = GatewaySessionSearch::open(dir.path()).unwrap();
        search
            .upsert_session(
                "sess_alice",
                "/repo/a",
                "Quarterly Budget Review",
                1700000000,
                "Analyze kubernetes cluster spend and Q4 budget variance",
            )
            .unwrap();
        search
            .upsert_session(
                "sess_bob",
                "/repo/b",
                "Secret Budget Notes",
                1700000010,
                "Confidential kubernetes budget discussion for Bob",
            )
            .unwrap();

        let alice_hits = search
            .search_visible("kubernetes budget", None, 10, |sid| sid == "sess_alice")
            .unwrap();
        assert_eq!(alice_hits.len(), 1);
        assert_eq!(alice_hits[0].session_id, "sess_alice");
    }
}
