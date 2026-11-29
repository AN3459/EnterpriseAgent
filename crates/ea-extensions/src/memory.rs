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
                 key TEXT NOT NULL,
                 content TEXT NOT NULL,
                 tags_json TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 UNIQUE(scope, workspace_cwd, key)
             );
             CREATE INDEX IF NOT EXISTS idx_memories_scope_ws ON memories(scope, workspace_cwd, updated_at_ms DESC);",
        )?;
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
        let scope_str = match scope {
            MemoryScope::Global => "global",
            MemoryScope::Workspace => "workspace",
        };
        let ws_canon = match (scope, workspace_cwd) {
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
            "INSERT INTO memories (id, scope, workspace_cwd, key, content, tags_json, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(scope, workspace_cwd, key) DO UPDATE SET
               content = excluded.content,
               tags_json = excluded.tags_json,
               updated_at_ms = excluded.updated_at_ms",
            params![id, scope_str, ws_canon, key, content, tags_json, now],
        )?;

        let saved_id: String = conn.query_row(
            "SELECT id FROM memories WHERE scope = ?1 AND workspace_cwd = ?2 AND key = ?3",
            params![scope_str, ws_canon, key],
            |r| r.get(0),
        )?;

        Ok(MemoryRecord {
            id: saved_id,
            scope,
            workspace_cwd: if ws_canon.is_empty() { None } else { Some(ws_canon) },
            key: key.to_string(),
            content: content.to_string(),
            tags,
            updated_at_ms: now,
        })
    }

    pub fn list(&self, workspace_cwd: Option<&Path>, limit: usize) -> anyhow::Result<Vec<MemoryRecord>> {
        let ws_canon = workspace_cwd
            .map(|p| dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_string());
        let conn = self.conn.lock();
        let limit_i64 = i64::try_from(limit.min(500)).unwrap_or(100);
        let mut out = Vec::new();
        if let Some(ws) = ws_canon {
            let mut stmt = conn.prepare(
                "SELECT id, scope, workspace_cwd, key, content, tags_json, updated_at_ms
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
                "SELECT id, scope, workspace_cwd, key, content, tags_json, updated_at_ms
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

    pub fn search(
        &self,
        query: &str,
        workspace_cwd: Option<&Path>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        let all = self.list(workspace_cwd, 300)?;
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

    pub fn delete(&self, id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let n = conn.execute("DELETE FROM memories WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    /// Formats up to 20 active memories + `<workspace>/.agent/MEMORY.md` for session bootstrap.
    pub fn format_bootstrap_block(&self, workspace_cwd: &Path) -> Option<String> {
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

        if let Ok(records) = self.list(Some(workspace_cwd), 20) {
            for rec in records {
                let scope_tag = match rec.scope {
                    MemoryScope::Global => "global",
                    MemoryScope::Workspace => "workspace",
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
    let scope = if scope_str == "global" {
        MemoryScope::Global
    } else {
        MemoryScope::Workspace
    };
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    Ok(MemoryRecord {
        id,
        scope,
        workspace_cwd: if ws.is_empty() { None } else { Some(ws) },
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
}
