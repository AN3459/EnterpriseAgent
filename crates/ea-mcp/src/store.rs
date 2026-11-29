use std::path::Path;

use ea_protocol::{McpServerRecord, McpTransportSpec, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use uuid::Uuid;

pub struct McpStore {
    conn: Mutex<Connection>,
}

impl McpStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS mcp_servers (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL UNIQUE,
                 enabled INTEGER NOT NULL,
                 spec_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL
             );",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn upsert(
        &self,
        id: Option<String>,
        name: String,
        enabled: bool,
        spec: McpTransportSpec,
    ) -> anyhow::Result<McpServerRecord> {
        let rec = McpServerRecord {
            id: id.unwrap_or_else(|| format!("mcp_{}", &Uuid::new_v4().to_string()[..10])),
            name,
            enabled,
            spec,
            created_at_ms: now_ms(),
        };
        let spec_json = serde_json::to_string(&rec.spec)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO mcp_servers (id, name, enabled, spec_json, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               enabled = excluded.enabled,
               spec_json = excluded.spec_json",
            params![
                rec.id,
                rec.name,
                if rec.enabled { 1 } else { 0 },
                spec_json,
                rec.created_at_ms
            ],
        )?;
        Ok(rec)
    }

    pub fn list(&self) -> anyhow::Result<Vec<McpServerRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, name, enabled, spec_json, created_at_ms FROM mcp_servers ORDER BY name ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            let name: String = row.get(1)?;
            let enabled_i: i64 = row.get(2)?;
            let spec_json: String = row.get(3)?;
            let created_at_ms: i64 = row.get(4)?;
            let spec: McpTransportSpec = serde_json::from_str(&spec_json).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e))
            })?;
            Ok(McpServerRecord {
                id,
                name,
                enabled: enabled_i != 0,
                spec,
                created_at_ms,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get(&self, id: &str) -> anyhow::Result<Option<McpServerRecord>> {
        Ok(self.list()?.into_iter().find(|s| s.id == id))
    }

    pub fn delete(&self, id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let count = conn.execute("DELETE FROM mcp_servers WHERE id = ?1", params![id])?;
        Ok(count > 0)
    }
}
