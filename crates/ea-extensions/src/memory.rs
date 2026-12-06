use std::path::Path;

use ea_protocol::{MemoryRecord, MemoryScope, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use uuid::Uuid;

pub struct MemoryStore {
    conn: Mutex<Connection>,
}

impl MemoryStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS memories (
                 id TEXT PRIMARY KEY,
                 scope TEXT NOT NULL,
                 workspace_cwd TEXT NOT NULL DEFAULT '',
                 agent_id TEXT NOT NULL DEFAULT '',
                 author_id TEXT NOT NULL DEFAULT '',
                 key TEXT NOT NULL,
                 content TEXT NOT NULL,
                 tags_json TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 UNIQUE(scope, workspace_cwd, key)
             );
             CREATE INDEX IF NOT EXISTS idx_memories_scope_ws ON memories(scope, workspace_cwd, updated_at_ms DESC);",
        )?;
        // Forward-compatible column migrations for existing databases.
        let _ = conn.execute("ALTER TABLE memories ADD COLUMN agent_id TEXT NOT NULL DEFAULT ''", []);
        let _ = conn.execute("ALTER TABLE memories ADD COLUMN author_id TEXT NOT NULL DEFAULT ''", []);
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn upsert(
        &self,
        scope: MemoryScope,
        workspace_cwd: Option<&Path>,
        key: &str,
        content: &str,
        tags: Vec<String>,
    ) -> anyhow::Result<MemoryRecord> {
        self.upsert_with_agent(scope, workspace_cwd, None, None, key, content, tags)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_with_agent(
        &self,
        scope: MemoryScope,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        author_id: Option<&str>,
        key: &str,
        content: &str,
        tags: Vec<String>,
    ) -> anyhow::Result<MemoryRecord> {
        let scope_str = match scope {
            MemoryScope::Global => "global",
            MemoryScope::Workspace => "workspace",
            MemoryScope::Agent => "agent",
        };
        let agent_id_str = agent_id.unwrap_or("").trim().to_string();
        let author_str = author_id.unwrap_or("").trim().to_string();
        let ws_canon = match (scope, workspace_cwd) {
            (MemoryScope::Agent, _) => format!("agent:{agent_id_str}"),
            (MemoryScope::Workspace, Some(p)) => dunce::canonicalize(p)
                .unwrap_or_else(|_| p.to_path_buf())
                .to_string_lossy()
                .to_string(),
            _ => String::new(),
        };
        let id = format!("mem_{}", &Uuid::new_v4().to_string()[..10]);
        let now = now_ms();
        let tags_json = serde_json::to_string(&tags)?;

        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO memories (id, scope, workspace_cwd, agent_id, author_id, key, content, tags_json, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(scope, workspace_cwd, key) DO UPDATE SET
               content = excluded.content,
               tags_json = excluded.tags_json,
               agent_id = excluded.agent_id,
               author_id = excluded.author_id,
               updated_at_ms = excluded.updated_at_ms",
            params![id, scope_str, ws_canon, agent_id_str, author_str, key, content, tags_json, now],
        )?;

        let saved_id: String = conn.query_row(
            "SELECT id FROM memories WHERE scope = ?1 AND workspace_cwd = ?2 AND key = ?3",
            params![scope_str, ws_canon, key],
            |r| r.get(0),
        )?;

        Ok(MemoryRecord {
            id: saved_id,
            scope,
            workspace_cwd: if scope == MemoryScope::Workspace && !ws_canon.is_empty() {
                Some(ws_canon)
            } else {
                None
            },
            agent_id: if agent_id_str.is_empty() { None } else { Some(agent_id_str) },
            author_id: if author_str.is_empty() { None } else { Some(author_str) },
            key: key.to_string(),
            content: content.to_string(),
            tags,
            updated_at_ms: now,
        })
    }

    pub fn list(&self, workspace_cwd: Option<&Path>, limit: usize) -> anyhow::Result<Vec<MemoryRecord>> {
        self.list_for_context(workspace_cwd, None, limit)
    }

    /// Lists global, matching workspace, and optional Team Bot / Personal Bot scoped memories.
    pub fn list_for_context(
        &self,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        let ws_canon = workspace_cwd
            .map(|p| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_string());
        let conn = self.conn.lock();
        let limit_i64 = i64::try_from(limit.min(500)).unwrap_or(100);
        let mut out = Vec::new();
        if let (Some(ws), Some(aid)) = (ws_canon.as_deref(), agent_id.filter(|a| !a.is_empty())) {
            let mut stmt = conn.prepare(
                "SELECT id, scope, workspace_cwd, key, content, tags_json, updated_at_ms, agent_id, author_id
                 FROM memories
                 WHERE scope = 'global'
                    OR (scope = 'workspace' AND workspace_cwd = ?1)
                    OR (scope = 'agent' AND agent_id = ?2)
                 ORDER BY updated_at_ms DESC LIMIT ?3",
            )?;
            let rows = stmt.query_map(params![ws, aid, limit_i64], map_mem_row)?;
            for r in rows {
                out.push(r?);
            }
        } else if let Some(aid) = agent_id.filter(|a| !a.is_empty()) {
            let mut stmt = conn.prepare(
                "SELECT id, scope, workspace_cwd, key, content, tags_json, updated_at_ms, agent_id, author_id
                 FROM memories
                 WHERE scope = 'global' OR (scope = 'agent' AND agent_id = ?1)
                 ORDER BY updated_at_ms DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![aid, limit_i64], map_mem_row)?;
            for r in rows {
                out.push(r?);
            }
        } else if let Some(ws) = ws_canon {
            let mut stmt = conn.prepare(
                "SELECT id, scope, workspace_cwd, key, content, tags_json, updated_at_ms, agent_id, author_id
                 FROM memories
                 WHERE scope = 'global' OR (scope = 'workspace' AND workspace_cwd = ?1)
                 ORDER BY updated_at_ms DESC LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![ws, limit_i64], map_mem_row)?;
            for r in rows {
                out.push(r?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, scope, workspace_cwd, key, content, tags_json, updated_at_ms, agent_id, author_id
                 FROM memories
                 ORDER BY updated_at_ms DESC LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit_i64], map_mem_row)?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }

    pub fn get(&self, memory_id: &str) -> anyhow::Result<Option<MemoryRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, scope, workspace_cwd, key, content, tags_json, updated_at_ms, agent_id, author_id
             FROM memories WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map(params![memory_id], map_mem_row)?;
        Ok(rows.next().transpose()?)
    }

    /// Promotes a personal or workspace memory into a Team Bot's shared operational memory.
    pub fn promote_to_agent(
        &self,
        memory_id: &str,
        target_agent_id: &str,
        promoter_id: Option<&str>,
    ) -> anyhow::Result<MemoryRecord> {
        let source = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT id, scope, workspace_cwd, key, content, tags_json, updated_at_ms, agent_id, author_id
                 FROM memories WHERE id = ?1",
                params![memory_id],
                map_mem_row,
            )?
        };
        self.upsert_with_agent(
            MemoryScope::Agent,
            None,
            Some(target_agent_id),
            promoter_id.or(source.author_id.as_deref()),
            &source.key,
            &source.content,
            source.tags,
        )
    }

    /// Searches global, matching workspace, and optional agent-scoped memories.
    pub fn search_for_context(
        &self,
        query: &str,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        let all = self.list_for_context(workspace_cwd, agent_id, 300)?;
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Ok(all.into_iter().take(limit).collect());
        }
        let terms: Vec<&str> = q.split_whitespace().collect();
        let mut scored: Vec<(usize, MemoryRecord)> = all
            .into_iter()
            .filter_map(|m| {
                let key_l = m.key.to_ascii_lowercase();
                let content_l = m.content.to_ascii_lowercase();
                let tags_l = m.tags.join(" ").to_ascii_lowercase();
                let mut score = 0usize;
                if key_l.contains(&q) {
                    score += 5;
                }
                for t in &terms {
                    if key_l.contains(t) {
                        score += 3;
                    }
                    if tags_l.contains(t) {
                        score += 2;
                    }
                    if content_l.contains(t) {
                        score += 1;
                    }
                }
                if score > 0 { Some((score, m)) } else { None }
            })
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.updated_at_ms.cmp(&a.1.updated_at_ms)));
        Ok(scored.into_iter().take(limit).map(|(_, m)| m).collect())
    }

    pub fn search(
        &self,
        query: &str,
        workspace_cwd: Option<&Path>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        self.search_for_context(query, workspace_cwd, None, limit)
    }

    pub fn delete(&self, id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let n = conn.execute("DELETE FROM memories WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    /// Formats up to 20 active memories + `<workspace>/.agent/MEMORY.md` for session bootstrap.
    pub fn format_bootstrap_block(&self, workspace_cwd: &Path) -> Option<String> {
        self.format_bootstrap_block_for_agent(workspace_cwd, None)
    }

    /// Formats active memories including any Agent-scoped Team Bot or Personal Assistant memories.
    pub fn format_bootstrap_block_for_agent(
        &self,
        workspace_cwd: &Path,
        agent_id: Option<&str>,
    ) -> Option<String> {
        let mut lines = Vec::new();
        let mem_md = workspace_cwd.join(".agent").join("MEMORY.md");
        if mem_md.is_file()
            && let Ok(text) = std::fs::read_to_string(&mem_md)
        {
            let clipped: String = text.chars().take(4000).collect();
            if !clipped.trim().is_empty() {
                lines.push(format!("[.agent/MEMORY.md]\n{}", clipped.trim()));
            }
        }

        if let Ok(records) = self.list_for_context(Some(workspace_cwd), agent_id, 20) {
            for rec in records {
                let scope_tag = match rec.scope {
                    MemoryScope::Global => "global",
                    MemoryScope::Workspace => "workspace",
                    MemoryScope::Agent => "agent",
                };
                lines.push(format!("- [{scope_tag}] `{}`: {}", rec.key, rec.content));
            }
        }

        if lines.is_empty() {
            None
        } else {
            Some(format!("<active_memory>\n{}\n</active_memory>", lines.join("\n")))
        }
    }
}

fn map_mem_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryRecord> {
    let id: String = row.get(0)?;
    let scope_str: String = row.get(1)?;
    let ws: String = row.get(2)?;
    let key: String = row.get(3)?;
    let content: String = row.get(4)?;
    let tags_json: String = row.get(5)?;
    let updated_at_ms: i64 = row.get(6)?;
    let agent_id_str: String = row.get(7).unwrap_or_default();
    let author_id_str: String = row.get(8).unwrap_or_default();
    let scope = match scope_str.as_str() {
        "global" => MemoryScope::Global,
        "agent" => MemoryScope::Agent,
        _ => MemoryScope::Workspace,
    };
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    Ok(MemoryRecord {
        id,
        scope,
        workspace_cwd: if scope == MemoryScope::Workspace && !ws.is_empty() {
            Some(ws)
        } else {
            None
        },
        agent_id: if agent_id_str.is_empty() { None } else { Some(agent_id_str) },
        author_id: if author_id_str.is_empty() { None } else { Some(author_id_str) },
        key,
        content,
        tags,
        updated_at_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_upsert_search_and_bootstrap() {
        let dir = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let store = MemoryStore::open(&dir.path().join("mem.db")).unwrap();

        store
            .upsert(
                MemoryScope::Global,
                None,
                "user_pref",
                "Prefer Rust 2024 edition and concise diffs.",
                vec!["rust".into(), "style".into()],
            )
            .unwrap();
        store
            .upsert(
                MemoryScope::Workspace,
                Some(ws.path()),
                "deploy_target",
                "Mac mini LAN host 192.168.1.50",
                vec!["deploy".into()],
            )
            .unwrap();

        let hits = store.search("Mac mini", Some(ws.path()), 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].key, "deploy_target");

        let block = store.format_bootstrap_block(ws.path()).unwrap();
        assert!(block.contains("user_pref"));
        assert!(block.contains("deploy_target"));
    }

    #[test]
    fn memory_search_finds_concurrently_saved_agent_scoped_memories() {
        let dir = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let store = MemoryStore::open(&dir.path().join("mem.db")).unwrap();

        store
            .upsert_with_agent(
                MemoryScope::Agent,
                Some(ws.path()),
                Some("agt_team_sec"),
                Some("usr_alice"),
                "cve_policy",
                "Always bump lodash >= 4.17.21 before release.",
                vec!["security".into(), "lodash".into()],
            )
            .unwrap();

        let sec_hits = store
            .search_for_context("lodash", Some(ws.path()), Some("agt_team_sec"), 10)
            .unwrap();
        assert_eq!(sec_hits.len(), 1);
        assert_eq!(sec_hits[0].key, "cve_policy");

        let other_hits = store
            .search_for_context("lodash", Some(ws.path()), Some("agt_other"), 10)
            .unwrap();
        assert!(
            other_hits.is_empty(),
            "Different agent_id must not receive private agent-scoped memory"
        );
    }
}
