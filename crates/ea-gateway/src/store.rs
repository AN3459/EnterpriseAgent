use std::path::{Path, PathBuf};

use ea_protocol::{ProviderConfig, SessionMeta};
use parking_lot::Mutex;
use rusqlite::{Connection, params};

pub struct SessionStore {
    conn: Mutex<Connection>,
}

impl SessionStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS sessions (
                 session_id TEXT PRIMARY KEY,
                 title TEXT NOT NULL,
                 cwd TEXT NOT NULL,
                 mode TEXT NOT NULL,
                 security TEXT NOT NULL,
                 provider_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 last_seq INTEGER NOT NULL
             );",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn upsert(&self, meta: &SessionMeta) -> anyhow::Result<()> {
        let mode = serde_json::to_string(&meta.mode)?;
        let sec = serde_json::to_string(&meta.security)?;
        let prov = serde_json::to_string(&meta.provider.redacted())?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO sessions (session_id, title, cwd, mode, security, provider_json, created_at_ms, updated_at_ms, last_seq)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(session_id) DO UPDATE SET
               title = excluded.title,
               mode = excluded.mode,
               security = excluded.security,
               provider_json = excluded.provider_json,
               updated_at_ms = excluded.updated_at_ms,
               last_seq = excluded.last_seq",
            params![
                meta.session_id,
                meta.title,
                meta.cwd.to_string_lossy().to_string(),
                mode,
                sec,
                prov,
                meta.created_at_ms,
                meta.updated_at_ms,
                i64::try_from(meta.last_seq).unwrap_or(i64::MAX),
            ],
        )?;
        Ok(())
    }

    pub fn list(&self) -> anyhow::Result<Vec<SessionMeta>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT session_id, title, cwd, mode, security, provider_json, created_at_ms, updated_at_ms, last_seq
             FROM sessions ORDER BY updated_at_ms DESC LIMIT 100",
        )?;
        let rows = stmt.query_map([], |row| {
            let sid: String = row.get(0)?;
            let title: String = row.get(1)?;
            let cwd_str: String = row.get(2)?;
            let mode_str: String = row.get(3)?;
            let sec_str: String = row.get(4)?;
            let prov_str: String = row.get(5)?;
            let created: i64 = row.get(6)?;
            let updated: i64 = row.get(7)?;
            let seq_i64: i64 = row.get(8)?;

            Ok(SessionMeta {
                session_id: sid,
                title,
                cwd: PathBuf::from(cwd_str),
                mode: serde_json::from_str(&mode_str).unwrap_or_default(),
                security: serde_json::from_str(&sec_str).unwrap_or_default(),
                provider: serde_json::from_str::<ProviderConfig>(&prov_str).unwrap_or_default(),
                created_at_ms: created,
                updated_at_ms: updated,
                last_seq: u64::try_from(seq_i64).unwrap_or(0),
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}
