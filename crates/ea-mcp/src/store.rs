use std::path::Path;

use ea_protocol::{ConnectorOwner, McpServerRecord, McpTransportSpec};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

const SELECT: &str = "SELECT id, owner_id, name, preset_id, account_identity,
    enabled, spec_json, created_at_ms,owner_kind FROM mcp_servers";

/// Department transports never carry inline credentials or executable commands.
/// The same validation is used when an existing row is authorized for dispatch.
pub fn department_hosts(spec: &McpTransportSpec) -> anyhow::Result<Vec<String>> {
    anyhow::ensure!(
        spec.secret_values().is_empty(),
        "Department credentials must be stored separately"
    );
    let endpoints = match spec {
        McpTransportSpec::Http { url, headers } if headers.is_empty() => vec![url],
        McpTransportSpec::BuiltinGitea { base_url, .. } => vec![base_url],
        McpTransportSpec::BuiltinOutlook {
            graph_base_url,
            authority_base_url,
            ..
        } => vec![graph_base_url, authority_base_url],
        _ => anyhow::bail!("Unsupported department transport"),
    };
    endpoints
        .into_iter()
        .map(|endpoint| {
            let url = url::Url::parse(endpoint)?;
            anyhow::ensure!(
                url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "Invalid department endpoint"
            );
            Ok(url
                .host_str()
                .ok_or_else(|| anyhow::anyhow!("Missing department host"))?
                .to_owned())
        })
        .collect()
}

pub struct McpStore {
    conn: Mutex<Connection>,
}

impl McpStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='mcp_servers')",
            [],
            |r| r.get::<_, bool>(0),
        )?;
        let column = |name: &str| {
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('mcp_servers') WHERE name=?)",
                [name],
                |r| r.get::<_, bool>(0),
            )
        };
        let migrate = exists && !column("owner_kind")?;
        let scoped = column("owner_agent_id")?;
        if migrate {
            tx.execute_batch("ALTER TABLE mcp_servers RENAME TO mcp_servers_legacy;")?;
        }
        tx.execute_batch("CREATE TABLE IF NOT EXISTS mcp_servers(
            id TEXT PRIMARY KEY,owner_kind TEXT NOT NULL CHECK(owner_kind IN ('global','agent','department')),
            owner_id TEXT NOT NULL, name TEXT NOT NULL, preset_id TEXT NOT NULL DEFAULT '',
            account_identity TEXT NOT NULL DEFAULT '',enabled INTEGER NOT NULL,spec_json TEXT NOT NULL,created_at_ms INTEGER NOT NULL,
            CHECK((owner_kind='global')=(owner_id='')),UNIQUE(owner_kind,owner_id,name));
            CREATE TABLE IF NOT EXISTS mcp_private_history(marker INTEGER PRIMARY KEY CHECK(marker=1));")?;
        if migrate {
            if scoped {
                tx.execute_batch("INSERT INTO mcp_servers SELECT id,CASE WHEN owner_agent_id='' THEN 'global' ELSE 'agent' END,
                    owner_agent_id,name,preset_id,account_identity,enabled,spec_json,created_at_ms FROM mcp_servers_legacy;")?;
            } else {
                tx.execute_batch("INSERT INTO mcp_servers(id,owner_kind,owner_id,name,enabled,spec_json,created_at_ms)
                    SELECT id,'global','',name,enabled,spec_json,created_at_ms FROM mcp_servers_legacy;")?;
            }
            tx.execute_batch("DROP TABLE mcp_servers_legacy;")?;
        }
        tx.execute_batch("INSERT OR IGNORE INTO mcp_private_history SELECT 1 FROM mcp_servers WHERE owner_kind!='global' LIMIT 1;")?;
        tx.commit()?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn save(&self, record: &McpServerRecord) -> anyhow::Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let (kind, owner) = match record
            .owner()
            .ok_or_else(|| anyhow::anyhow!("invalid connector owner"))?
        {
            ConnectorOwner::Global => ("global", String::new()),
            ConnectorOwner::Agent(id) => ("agent", id),
            ConnectorOwner::Department(id) => {
                department_hosts(&record.spec)?;
                ("department", id)
            }
        };
        let changed = tx.execute(
            "INSERT INTO mcp_servers (id, owner_id, name, preset_id, account_identity,
                 enabled, spec_json, created_at_ms,owner_kind)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,?9)
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, enabled = excluded.enabled,
                 spec_json = excluded.spec_json, preset_id = excluded.preset_id,
                 account_identity = excluded.account_identity
             WHERE mcp_servers.owner_kind=excluded.owner_kind AND mcp_servers.owner_id=excluded.owner_id
                AND (excluded.owner_kind!='department' OR
                    (mcp_servers.spec_json=excluded.spec_json AND mcp_servers.account_identity=excluded.account_identity
                     AND mcp_servers.preset_id=excluded.preset_id))",
            params![
                record.id,
                owner,
                record.name,
                record.preset_id.as_deref().unwrap_or_default(),
                record.account_identity.as_deref().unwrap_or_default(),
                record.enabled,
                serde_json::to_string(&record.spec)?,
                record.created_at_ms,kind
            ],
        )?;
        anyhow::ensure!(changed > 0, "MCP server belongs to another scope");
        if kind != "global" {
            tx.execute("INSERT OR IGNORE INTO mcp_private_history VALUES (1)", [])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn has_private_history(&self) -> anyhow::Result<bool> {
        Ok(self.conn.lock().query_row(
            "SELECT EXISTS(SELECT 1 FROM mcp_private_history)",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn update_spec(
        &self,
        id: &str,
        expected: &McpTransportSpec,
        replacement: &McpTransportSpec,
    ) -> anyhow::Result<bool> {
        let changed = self.conn.lock().execute(
            "UPDATE mcp_servers SET spec_json = ?1 WHERE id = ?2 AND spec_json = ?3 AND owner_kind!='department'",
            params![
                serde_json::to_string(replacement)?,
                id,
                serde_json::to_string(expected)?
            ],
        )?;
        Ok(changed > 0)
    }

    pub fn list(&self) -> anyhow::Result<Vec<McpServerRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(&format!(
            "{SELECT} WHERE owner_kind!='department' ORDER BY owner_id, name"
        ))?;
        Ok(stmt.query_map([], read_record)?.collect::<Result<_, _>>()?)
    }

    pub fn get(&self, id: &str) -> anyhow::Result<Option<McpServerRecord>> {
        Ok(self
            .conn
            .lock()
            .query_row(
                &format!("{SELECT} WHERE id = ?1 AND owner_kind!='department'"),
                [id],
                read_record,
            )
            .optional()?)
    }

    pub fn department_record(
        &self,
        department: &str,
        id: &str,
    ) -> anyhow::Result<Option<McpServerRecord>> {
        Ok(self
            .conn
            .lock()
            .query_row(
                &format!("{SELECT} WHERE id=? AND owner_kind='department' AND owner_id=?"),
                params![id, department],
                read_record,
            )
            .optional()?)
    }

    pub fn delete(&self, id: &str, owner: Option<&str>) -> anyhow::Result<bool> {
        Ok(self.conn.lock().execute(
            "DELETE FROM mcp_servers WHERE id = ?1 AND owner_id=?2 AND owner_kind=?3",
            params![
                id,
                owner.unwrap_or_default(),
                if owner.is_some() { "agent" } else { "global" }
            ],
        )? > 0)
    }
}

fn read_record(row: &Row<'_>) -> rusqlite::Result<McpServerRecord> {
    let optional = |idx| -> rusqlite::Result<Option<String>> {
        let value: String = row.get(idx)?;
        Ok((!value.is_empty()).then_some(value))
    };
    let spec_json: String = row.get(6)?;
    let spec = serde_json::from_str(&spec_json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(McpServerRecord {
        id: row.get(0)?,
        owner_agent_id: if row.get::<_, String>(8)? == "agent" {
            optional(1)?
        } else {
            None
        },
        owner_department_id: if row.get::<_, String>(8)? == "department" {
            optional(1)?
        } else {
            None
        },
        name: row.get(2)?,
        preset_id: optional(3)?,
        account_identity: optional(4)?,
        enabled: row.get(5)?,
        spec,
        created_at_ms: row.get(7)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_migration_preserves_global_record_and_allows_same_name_in_each_scope() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.db");
        let legacy = Connection::open(&path).unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE mcp_servers (
                id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE, enabled INTEGER NOT NULL,
                spec_json TEXT NOT NULL, created_at_ms INTEGER NOT NULL
            );",
            )
            .unwrap();
        let spec = McpTransportSpec::Stdio {
            command: "npx".into(),
            args: vec![],
            env: Default::default(),
        };
        legacy
            .execute(
                "INSERT INTO mcp_servers VALUES ('legacy', 'tools', 1, ?1, 42)",
                [serde_json::to_string(&spec).unwrap()],
            )
            .unwrap();
        drop(legacy);
        let store = McpStore::open(&path).unwrap();
        let global = store.get("legacy").unwrap().unwrap();
        assert_eq!(global.created_at_ms, 42);
        assert_eq!(global.spec, spec);
        assert_eq!(global.owner_agent_id, None);
        for scope in ["alice", "bob"] {
            store
                .save(&McpServerRecord {
                    id: scope.into(),
                    owner_agent_id: Some(scope.into()),
                    owner_department_id: None,
                    ..global.clone()
                })
                .unwrap();
        }
        assert_eq!(store.list().unwrap().len(), 3);
        assert!(!store.delete("alice", Some("bob")).unwrap());
        assert!(store.has_private_history().unwrap());
        assert!(store.delete("alice", Some("alice")).unwrap());
        assert!(store.delete("bob", Some("bob")).unwrap());
        drop(store);
        assert!(
            McpStore::open(&path)
                .unwrap()
                .has_private_history()
                .unwrap()
        );
    }
}
