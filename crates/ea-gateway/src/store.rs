use std::path::{Path, PathBuf};

use ea_protocol::{AgentKind, ProviderConfig, SessionMeta, WorkspaceKind};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
struct SessionMetaExtra {
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    agent_kind: Option<AgentKind>,
    #[serde(default)]
    caller_id: Option<String>,
    #[serde(default)]
    caller_display_name: Option<String>,
    #[serde(default)]
    source_repo_cwd: Option<PathBuf>,
    #[serde(default)]
    parent_session_id: Option<String>,
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    department_id: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    thread_purpose: Option<String>,
    #[serde(default)]
    tool_template_version: Option<String>,
    #[serde(default)]
    tool_schema_hash: Option<String>,
    #[serde(default)]
    tool_policy_revision: Option<i64>,
    #[serde(default)]
    pinned_tool_ids: Option<Vec<String>>,
    #[serde(default)]
    workspace_kind: Option<WorkspaceKind>,
    #[serde(default)]
    baseline_sha: Option<String>,
    #[serde(default)]
    task_branch: Option<String>,
    #[serde(default)]
    git_initialized: Option<bool>,
}

pub struct SessionStore {
    conn: Mutex<Connection>,
}

impl SessionStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (
                 session_id TEXT PRIMARY KEY,
                 title TEXT NOT NULL,
                 cwd TEXT NOT NULL,
                 mode TEXT NOT NULL,
                 security TEXT NOT NULL,
                 provider_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 last_seq INTEGER NOT NULL,
                 meta_ext_json TEXT NOT NULL DEFAULT '{}'
             );",
        )?;
        let _ = conn.execute(
            "ALTER TABLE sessions ADD COLUMN meta_ext_json TEXT NOT NULL DEFAULT '{}'",
            [],
        );
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn upsert(&self, meta: &SessionMeta) -> anyhow::Result<()> {
        let mode = serde_json::to_string(&meta.mode)?;
        let sec = serde_json::to_string(&meta.security)?;
        let prov = serde_json::to_string(&meta.provider.redacted())?;
        let ext = serde_json::to_string(&SessionMetaExtra {
            agent_id: meta.agent_id.clone(),
            agent_kind: meta.agent_kind,
            caller_id: meta.caller_id.clone(),
            caller_display_name: meta.caller_display_name.clone(),
            source_repo_cwd: meta.source_repo_cwd.clone(),
            parent_session_id: meta.parent_session_id.clone(),
            task_id: meta.task_id.clone(),
            department_id: meta.department_id.clone(),
            project_id: meta.project_id.clone(),
            thread_purpose: meta.thread_purpose.clone(),
            tool_template_version: meta.tool_template_version.clone(),
            tool_schema_hash: meta.tool_schema_hash.clone(),
            tool_policy_revision: meta.tool_policy_revision,
            pinned_tool_ids: meta.pinned_tool_ids.clone(),
            workspace_kind: meta.workspace_kind,
            baseline_sha: meta.baseline_sha.clone(),
            task_branch: meta.task_branch.clone(),
            git_initialized: meta.git_initialized,
        })?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO sessions (session_id, title, cwd, mode, security, provider_json, created_at_ms, updated_at_ms, last_seq, meta_ext_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(session_id) DO UPDATE SET
               title = excluded.title,
               mode = excluded.mode,
               security = excluded.security,
               provider_json = excluded.provider_json,
               updated_at_ms = excluded.updated_at_ms,
               last_seq = excluded.last_seq,
               meta_ext_json = excluded.meta_ext_json",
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
                ext,
            ],
        )?;
        Ok(())
    }

    pub fn get(&self, session_id: &str) -> anyhow::Result<Option<SessionMeta>> {
        Ok(self.list()?.into_iter().find(|s| s.session_id == session_id))
    }

    pub fn delete(&self, session_id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let n = conn.execute("DELETE FROM sessions WHERE session_id = ?1", params![session_id])?;
        Ok(n > 0)
    }

    pub fn list(&self) -> anyhow::Result<Vec<SessionMeta>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT session_id, title, cwd, mode, security, provider_json, created_at_ms, updated_at_ms, last_seq, meta_ext_json
             FROM sessions ORDER BY updated_at_ms DESC LIMIT 200",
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
            let ext_str: String = row.get(9).unwrap_or_else(|_| "{}".to_string());
            let ext: SessionMetaExtra = serde_json::from_str(&ext_str).unwrap_or_default();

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
                agent_id: ext.agent_id,
                agent_kind: ext.agent_kind,
                caller_id: ext.caller_id,
                caller_display_name: ext.caller_display_name,
                source_repo_cwd: ext.source_repo_cwd,
                parent_session_id: ext.parent_session_id,
                task_id: ext.task_id,
                department_id: ext.department_id,
                project_id: ext.project_id,
                thread_purpose: ext.thread_purpose,
                tool_template_version: ext.tool_template_version,
                tool_schema_hash: ext.tool_schema_hash,
                tool_policy_revision: ext.tool_policy_revision,
                pinned_tool_ids: ext.pinned_tool_ids,
                workspace_kind: ext.workspace_kind,
                baseline_sha: ext.baseline_sha,
                task_branch: ext.task_branch,
                git_initialized: ext.git_initialized,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}
