//! Per-Bot Slack / Microsoft Teams channel installation state and identity mapping.

use std::path::Path;

use ea_protocol::{ChannelIdentityLink, ChannelInstallation, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use uuid::Uuid;

pub struct ChannelStore {
    conn: Mutex<Connection>,
}

impl ChannelStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS channel_installations (
                 id TEXT PRIMARY KEY,
                 agent_id TEXT NOT NULL,
                 provider TEXT NOT NULL,
                 workspace_or_tenant_id TEXT NOT NULL,
                 workspace_name TEXT NOT NULL,
                 status TEXT NOT NULL,
                 bot_token_secret_name TEXT,
                 signing_secret TEXT,
                 installed_by TEXT,
                 approved_by TEXT,
                 updated_at_ms INTEGER NOT NULL,
                 UNIQUE(agent_id, provider, workspace_or_tenant_id)
             );
             CREATE INDEX IF NOT EXISTS idx_channel_installs_agent
                 ON channel_installations(agent_id, provider, updated_at_ms DESC);
             CREATE TABLE IF NOT EXISTS channel_identity_links (
                 provider TEXT NOT NULL,
                 external_user_id TEXT NOT NULL,
                 principal_id TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 PRIMARY KEY(provider, external_user_id)
             );
             CREATE TABLE IF NOT EXISTS channel_thread_bindings (
                 agent_id TEXT NOT NULL,
                 provider TEXT NOT NULL,
                 external_thread_id TEXT NOT NULL,
                 session_id TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 PRIMARY KEY(agent_id, provider, external_thread_id)
             );",
        )?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn list(&self, agent_id: &str) -> anyhow::Result<Vec<ChannelInstallation>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, agent_id, provider, workspace_or_tenant_id, workspace_name, status,
                    bot_token_secret_name, signing_secret, installed_by, approved_by, updated_at_ms
             FROM channel_installations WHERE agent_id = ?1
             ORDER BY provider, updated_at_ms DESC",
        )?;
        let rows = stmt.query_map(params![agent_id], Self::row_to_install)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn connect(
        &self,
        agent_id: &str,
        provider: &str,
        workspace_id: &str,
        workspace_name: &str,
        status: &str,
        bot_token_secret_name: Option<&str>,
        signing_secret: Option<&str>,
        installed_by: &str,
    ) -> anyhow::Result<ChannelInstallation> {
        let now = now_ms();
        let id = format!("chan_{}", &Uuid::new_v4().to_string()[..12]);
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT INTO channel_installations (
                     id, agent_id, provider, workspace_or_tenant_id, workspace_name, status,
                     bot_token_secret_name, signing_secret, installed_by, approved_by, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10)
                 ON CONFLICT(agent_id, provider, workspace_or_tenant_id) DO UPDATE SET
                     workspace_name = excluded.workspace_name,
                     status = excluded.status,
                     bot_token_secret_name = COALESCE(excluded.bot_token_secret_name, channel_installations.bot_token_secret_name),
                     signing_secret = COALESCE(excluded.signing_secret, channel_installations.signing_secret),
                     installed_by = excluded.installed_by,
                     approved_by = NULL,
                     updated_at_ms = excluded.updated_at_ms",
                params![
                    id,
                    agent_id,
                    provider,
                    workspace_id,
                    workspace_name,
                    status,
                    bot_token_secret_name,
                    signing_secret,
                    installed_by,
                    now,
                ],
            )?;
        }
        self.get(agent_id, provider, workspace_id)?
            .ok_or_else(|| anyhow::anyhow!("channel installation disappeared"))
    }

    pub fn get(
        &self,
        agent_id: &str,
        provider: &str,
        workspace_id: &str,
    ) -> anyhow::Result<Option<ChannelInstallation>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, agent_id, provider, workspace_or_tenant_id, workspace_name, status,
                    bot_token_secret_name, signing_secret, installed_by, approved_by, updated_at_ms
             FROM channel_installations
             WHERE agent_id = ?1 AND provider = ?2 AND workspace_or_tenant_id = ?3",
        )?;
        let mut rows = stmt.query_map(params![agent_id, provider, workspace_id], Self::row_to_install)?;
        Ok(rows.next().transpose()?)
    }

    pub fn approve(
        &self,
        agent_id: &str,
        provider: &str,
        workspace_id: &str,
        approved_by: &str,
    ) -> anyhow::Result<Option<ChannelInstallation>> {
        let conn = self.conn.lock();
        let n = conn.execute(
            "UPDATE channel_installations
             SET status = 'connected', approved_by = ?1, updated_at_ms = ?2
             WHERE agent_id = ?3 AND provider = ?4 AND workspace_or_tenant_id = ?5
               AND status = 'pending_admin_approval'",
            params![approved_by, now_ms(), agent_id, provider, workspace_id],
        )?;
        drop(conn);
        if n == 0 {
            return Ok(None);
        }
        self.get(agent_id, provider, workspace_id)
    }

    pub fn disconnect(
        &self,
        agent_id: &str,
        provider: &str,
        workspace_id: &str,
    ) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let n = conn.execute(
            "DELETE FROM channel_installations
             WHERE agent_id = ?1 AND provider = ?2 AND workspace_or_tenant_id = ?3",
            params![agent_id, provider, workspace_id],
        )?;
        Ok(n > 0)
    }

    pub fn upsert_identity(
        &self,
        provider: &str,
        external_user_id: &str,
        principal_id: &str,
    ) -> anyhow::Result<ChannelIdentityLink> {
        let now = now_ms();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO channel_identity_links (provider, external_user_id, principal_id, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(provider, external_user_id) DO UPDATE SET
                 principal_id = excluded.principal_id,
                 updated_at_ms = excluded.updated_at_ms",
            params![provider, external_user_id, principal_id, now],
        )?;
        Ok(ChannelIdentityLink {
            provider: provider.to_string(),
            external_user_id: external_user_id.to_string(),
            principal_id: principal_id.to_string(),
            updated_at_ms: now,
        })
    }

    pub fn identity_principal(
        &self,
        provider: &str,
        external_user_id: &str,
    ) -> anyhow::Result<Option<String>> {
        let conn = self.conn.lock();
        Ok(conn
            .query_row(
                "SELECT principal_id FROM channel_identity_links
                 WHERE provider = ?1 AND external_user_id = ?2",
                params![provider, external_user_id],
                |r| r.get(0),
            )
            .ok())
    }

    pub fn bind_thread_session(
        &self,
        agent_id: &str,
        provider: &str,
        external_thread_id: &str,
        session_id: &str,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO channel_thread_bindings
                 (agent_id, provider, external_thread_id, session_id, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(agent_id, provider, external_thread_id) DO UPDATE SET
                 session_id = excluded.session_id,
                 updated_at_ms = excluded.updated_at_ms",
            params![agent_id, provider, external_thread_id, session_id, now_ms()],
        )?;
        Ok(())
    }

    pub fn thread_session(
        &self,
        agent_id: &str,
        provider: &str,
        external_thread_id: &str,
    ) -> anyhow::Result<Option<String>> {
        let conn = self.conn.lock();
        Ok(conn
            .query_row(
                "SELECT session_id FROM channel_thread_bindings
                 WHERE agent_id = ?1 AND provider = ?2 AND external_thread_id = ?3",
                params![agent_id, provider, external_thread_id],
                |r| r.get(0),
            )
            .ok())
    }

    fn row_to_install(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChannelInstallation> {
        Ok(ChannelInstallation {
            id: row.get(0)?,
            agent_id: row.get(1)?,
            provider: row.get(2)?,
            workspace_or_tenant_id: row.get(3)?,
            workspace_name: row.get(4)?,
            status: row.get(5)?,
            bot_token_secret_name: row.get(6)?,
            signing_secret: row.get(7)?,
            installed_by: row.get(8)?,
            approved_by: row.get(9)?,
            updated_at_ms: row.get(10)?,
        })
    }
}
