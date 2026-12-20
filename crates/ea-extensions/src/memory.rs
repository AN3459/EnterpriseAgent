use std::collections::BTreeMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use ea_protocol::{
    MemoryFolderView, MemoryRecord, MemoryScope, MemoryTier, TeamContextSummaryView, now_ms,
};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use uuid::Uuid;

const MEMORY_COLUMNS: &str = "id, scope, workspace_cwd, key, content, tags_json, updated_at_ms, agent_id, author_id, tier, learned_at_ms";

/// Lightweight credential detector used by imports, tools and promotion paths.
pub fn contains_credential_pattern(text: &str) -> bool {
    static PATTERNS: std::sync::LazyLock<regex::RegexSet> = std::sync::LazyLock::new(|| regex::RegexSet::new([
        r"sk-[A-Za-z0-9_-]{20,}",
        r"gh[pousr]_[A-Za-z0-9]{20,}",
        r"AKIA[0-9A-Z]{16}",
        r"-----BEGIN [A-Z ]*PRIVATE KEY-----",
        r"xox[baprs]-[A-Za-z0-9-]{10,}",
    ]).expect("credential patterns must be valid"));
    PATTERNS.is_match(text)
}

fn scope_str(scope: MemoryScope) -> &'static str {
    match scope {
        MemoryScope::Global => "global",
        MemoryScope::Workspace => "workspace",
        MemoryScope::Agent => "agent",
        MemoryScope::User => "user",
    }
}

fn scope_from_str(value: &str) -> MemoryScope {
    match value {
        "global" => MemoryScope::Global,
        "agent" => MemoryScope::Agent,
        "user" => MemoryScope::User,
        _ => MemoryScope::Workspace,
    }
}

fn tier_str(tier: MemoryTier) -> &'static str {
    match tier {
        MemoryTier::Profile => "profile",
        MemoryTier::Log => "log",
        MemoryTier::Journal => "journal",
    }
}

fn tier_from_str(value: &str) -> MemoryTier {
    match value {
        "profile" => MemoryTier::Profile,
        "journal" => MemoryTier::Journal,
        _ => MemoryTier::Log,
    }
}

fn day_key(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let nanos = (ms.rem_euclid(1000) * 1_000_000) as u32;
    DateTime::<Utc>::from_timestamp(secs, nanos)
        .map(|date| date.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

#[derive(Debug, Clone)]
pub struct ParsedMemoryEntry {
    pub key: String,
    pub content: String,
    pub tier: MemoryTier,
    pub tags: Vec<String>,
}

pub const EMPTY_MEMORY_SUMMARY_GROUP: &str = "暂无沉淀记忆。群聊 Boro 会随群内讨论自动演进记忆。";
pub const EMPTY_MEMORY_SUMMARY_TEAM: &str = "暂无沉淀记忆。Team Bot 仅记录管理员指导内容。";
pub const EMPTY_MEMORY_SUMMARY_PERSONAL: &str =
    "暂无沉淀记忆。私人助手会在协作中记录你的长期偏好与事实。";
pub const EMPTY_DIRECTIVES_HINT: &str = "暂无长期指令。";
pub const EMPTY_FACTS_HINT: &str = "暂无学习事实。";
const EMPTY_DETERMINISTIC_SUMMARY: &str =
    "## Profile Directives\n- No standing directives recorded yet.\n\n## Recent Team Facts\n- No recent team facts recorded yet.";

pub fn is_placeholder_summary(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || matches!(
        trimmed,
        EMPTY_MEMORY_SUMMARY_GROUP | EMPTY_MEMORY_SUMMARY_TEAM | EMPTY_MEMORY_SUMMARY_PERSONAL
        | EMPTY_DIRECTIVES_HINT | EMPTY_FACTS_HINT | EMPTY_DETERMINISTIC_SUMMARY
    ) {
        return true;
    }

    // Older edits could persist the entire blank document, including its generated headings.
    let mut lines = trimmed.lines();
    lines.next().is_some_and(|title| title == "# MEMORY.md" || title.starts_with("# MEMORY.md — "))
        && lines.all(|line| matches!(
            line.trim(),
            "" | "## Summary" | "## Standing Directives" | "## Learned Facts & Timeline"
            | EMPTY_MEMORY_SUMMARY_GROUP | EMPTY_MEMORY_SUMMARY_TEAM | EMPTY_MEMORY_SUMMARY_PERSONAL
            | EMPTY_DIRECTIVES_HINT | EMPTY_FACTS_HINT
            | "## Profile Directives" | "- No standing directives recorded yet."
            | "## Recent Team Facts" | "- No recent team facts recorded yet."
        ))
}

use rusqlite::OptionalExtension;
mod governance;
pub use governance::{language_preference, PreferenceResult, PreferenceSource};
pub struct MemoryStore {
    conn: Mutex<Connection>,
}

impl MemoryStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS memories (
                 id TEXT PRIMARY KEY,
                 scope TEXT NOT NULL,
                 workspace_cwd TEXT NOT NULL DEFAULT '',
                 agent_id TEXT NOT NULL DEFAULT '',
                 author_id TEXT NOT NULL DEFAULT '',
                 key TEXT NOT NULL,
                 content TEXT NOT NULL,
                 tags_json TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 tier TEXT NOT NULL DEFAULT 'log',
                 learned_at_ms INTEGER NOT NULL DEFAULT 0,
                 UNIQUE(scope, workspace_cwd, key)
             );
             CREATE INDEX IF NOT EXISTS idx_memories_scope_ws ON memories(scope, workspace_cwd, updated_at_ms DESC);
             CREATE TABLE IF NOT EXISTS agent_memory_summaries (
                 agent_id TEXT PRIMARY KEY,
                 memory_version INTEGER NOT NULL DEFAULT 1,
                 generated_at_ms INTEGER NOT NULL,
                 prose TEXT NOT NULL,
                 summary_model TEXT NOT NULL
             );",
        )?;
        // Forward-compatible column migrations for existing databases.
        let _ = conn.execute("ALTER TABLE memories ADD COLUMN agent_id TEXT NOT NULL DEFAULT ''", []);
        let _ = conn.execute("ALTER TABLE memories ADD COLUMN author_id TEXT NOT NULL DEFAULT ''", []);
        let _ = conn.execute("ALTER TABLE memories ADD COLUMN tier TEXT NOT NULL DEFAULT 'log'", []);
        let _ = conn.execute("ALTER TABLE memories ADD COLUMN learned_at_ms INTEGER NOT NULL DEFAULT 0", []);
        governance::migrate(&conn)?;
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
        self.upsert_detailed(
            scope,
            workspace_cwd,
            None,
            None,
            key,
            content,
            tags,
            MemoryTier::Log,
            now_ms(),
        )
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
        self.upsert_detailed(
            scope,
            workspace_cwd,
            agent_id,
            author_id,
            key,
            content,
            tags,
            MemoryTier::Log,
            now_ms(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_detailed(
        &self,
        scope: MemoryScope,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        author_id: Option<&str>,
        key: &str,
        content: &str,
        tags: Vec<String>,
        tier: MemoryTier,
        learned_at_ms: i64,
    ) -> anyhow::Result<MemoryRecord> {
        if contains_credential_pattern(content) || contains_credential_pattern(key) {
            anyhow::bail!("credential-like content cannot be stored as memory");
        }
        let agent_id_str = agent_id.unwrap_or("").trim().to_string();
        let author_str = author_id.unwrap_or("").trim().to_string();
        let ws_canon = match scope {
            MemoryScope::Agent => format!("agent:{agent_id_str}"),
            MemoryScope::User => {
                if author_str.is_empty() {
                    anyhow::bail!("MemoryScope::User requires a principal id");
                }
                let agent_scope = if agent_id_str.is_empty() {
                    "*"
                } else {
                    agent_id_str.as_str()
                };
                format!("user:{author_str}:{agent_scope}")
            }
            MemoryScope::Workspace => workspace_cwd
                .map(|p| {
                    dunce::canonicalize(p)
                        .unwrap_or_else(|_| p.to_path_buf())
                        .to_string_lossy()
                        .to_string()
                })
                .unwrap_or_default(),
            MemoryScope::Global => String::new(),
        };
        let id = format!("mem_{}", &Uuid::new_v4().to_string()[..10]);
        let now = now_ms();
        let learned = if learned_at_ms > 0 { learned_at_ms } else { now };
        let tags_json = serde_json::to_string(&tags)?;

        let conn = self.conn.lock();
        if let Some(existing) = conn.query_row(
            &format!("SELECT {MEMORY_COLUMNS} FROM memories WHERE scope=? AND workspace_cwd=? AND key=?"),
            params![scope_str(scope),ws_canon,key],map_mem_row
        ).optional()? && existing.content==content && existing.tags==tags && existing.tier==tier {
            return Ok(existing)
        }
        conn.execute(
            "INSERT INTO memories (id, scope, workspace_cwd, agent_id, author_id, key, content, tags_json, updated_at_ms, tier, learned_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(scope, workspace_cwd, key) DO UPDATE SET
               content = excluded.content,
               tags_json = excluded.tags_json,
               agent_id = excluded.agent_id,
               author_id = excluded.author_id,
               updated_at_ms = excluded.updated_at_ms,
               tier = excluded.tier,
               learned_at_ms = excluded.learned_at_ms",
            params![
                id,
                scope_str(scope),
                ws_canon,
                agent_id_str,
                author_str,
                key,
                content,
                tags_json,
                now,
                tier_str(tier),
                learned,
            ],
        )?;

        let saved_id: String = conn.query_row(
            "SELECT id FROM memories WHERE scope = ?1 AND workspace_cwd = ?2 AND key = ?3",
            params![scope_str(scope), ws_canon, key],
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
            agent_id: if agent_id_str.is_empty() {
                None
            } else {
                Some(agent_id_str)
            },
            author_id: if author_str.is_empty() {
                None
            } else {
                Some(author_str)
            },
            key: key.to_string(),
            content: content.to_string(),
            tags,
            tier,
            learned_at_ms: learned,
            updated_at_ms: now,
        })
    }

    pub fn list(&self, workspace_cwd: Option<&Path>, limit: usize) -> anyhow::Result<Vec<MemoryRecord>> {
        self.list_for_context_unscoped(workspace_cwd, None, limit)
    }

    /// Compatibility helper for callers that intentionally do not expose User memory.
    pub fn list_for_context_unscoped(
        &self,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        self.list_for_context_scoped(workspace_cwd, agent_id, None, limit)
    }

    /// Lists global/workspace/agent plus only the viewer's private `user` memories.
    pub fn list_for_context(
        &self,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        viewer_principal_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        self.list_for_context_scoped(workspace_cwd, agent_id, viewer_principal_id, limit)
    }

    /// Lists global/workspace/agent plus only the viewer's private `user` memories.
    pub fn list_for_context_scoped(
        &self,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        viewer_principal_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        Self::list_for_context_on(
            &self.conn.lock(),
            workspace_cwd,
            agent_id,
            viewer_principal_id,
            limit,
            None,
        )
    }

    /// Receipt verification must use the same visibility predicate as recall.
    /// Filter before LIMIT so older records do not fall off a search window.
    pub fn lookup_for_context_scoped(
        &self, workspace_cwd: Option<&Path>, agent_id: Option<&str>,
        viewer: &str, exact: &str,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        Self::list_for_context_on(&self.conn.lock(), workspace_cwd, agent_id,
            Some(viewer), 20, Some(exact))
    }

    fn list_for_context_on(
        conn: &Connection,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        viewer_principal_id: Option<&str>,
        limit: usize,
        exact: Option<&str>,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        let ws_canon = workspace_cwd
            .map(|p| {
                dunce::canonicalize(p)
                    .unwrap_or_else(|_| p.to_path_buf())
                    .to_string_lossy()
                    .to_string()
            })
            .unwrap_or_default();
        let aid = agent_id.unwrap_or("").trim();
        let viewer = viewer_principal_id.unwrap_or("").trim();
        let user_agent = if aid.is_empty() { "*" } else { aid };
        let user_exact = format!("user:{viewer}:{user_agent}");
        let user_star = format!("user:{viewer}:*");
        let scoped_job: bool = !aid.is_empty()
            && conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='department_bots')",[],|r| r.get::<_,bool>(0))?
            && conn.query_row("SELECT EXISTS(SELECT 1 FROM department_bots WHERE agent_id=?)",[aid],|r|r.get::<_,bool>(0))?;
        let limit_i64 = i64::try_from(limit.min(500)).unwrap_or(100);
        let mut stmt = conn.prepare(&format!(
            "SELECT {MEMORY_COLUMNS}
             FROM memories
             WHERE (?8 IS NULL OR id = ?8 OR key = ?8)
               AND ((scope = 'global' AND ?7=0)
                OR (scope = 'workspace' AND workspace_cwd = ?1 AND ?1<>'')
                OR (scope = 'agent' AND agent_id = ?2)
                OR (scope = 'user' AND ?3 <> '' AND (workspace_cwd = ?4 OR workspace_cwd = ?5)))
             ORDER BY updated_at_ms DESC LIMIT ?6"
        ))?;
        let rows = stmt.query_map(
            params![ws_canon, aid, viewer, user_exact, user_star, limit_i64, scoped_job, exact],
            map_mem_row,
        )?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Internal migration helper: all rows bound to an agent, including every employee's User rows.
    pub fn list_all_for_agent(&self, agent_id: &str) -> anyhow::Result<Vec<MemoryRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {MEMORY_COLUMNS} FROM memories
             WHERE (scope = 'agent' AND agent_id = ?1)
                OR (scope = 'user' AND (agent_id = ?1 OR workspace_cwd LIKE 'user:%:{agent_id}'))
             ORDER BY updated_at_ms DESC LIMIT 2000"
        ))?;
        let rows = stmt.query_map(params![agent_id], map_mem_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get(&self, memory_id: &str) -> anyhow::Result<Option<MemoryRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(&format!(
            "SELECT {MEMORY_COLUMNS} FROM memories WHERE id = ?1"
        ))?;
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
        let source = self
            .get(memory_id)?
            .ok_or_else(|| anyhow::anyhow!("memory not found"))?;
        self.upsert_detailed(
            MemoryScope::Agent,
            None,
            Some(target_agent_id),
            promoter_id.or(source.author_id.as_deref()),
            &source.key,
            &source.content,
            source.tags,
            source.tier,
            source.learned_at_ms,
        )
    }

    pub fn search_for_context_unscoped(
        &self,
        query: &str,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        self.search_for_context_scoped(query, workspace_cwd, agent_id, None, limit)
    }

    pub fn search_for_context(
        &self,
        query: &str,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        viewer_principal_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        self.search_for_context_scoped(query, workspace_cwd, agent_id, viewer_principal_id, limit)
    }

    pub fn search_for_context_scoped(
        &self,
        query: &str,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        viewer_principal_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        let all =
            self.list_for_context_scoped(workspace_cwd, agent_id, viewer_principal_id, 300)?;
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

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(b.1.learned_at_ms.cmp(&a.1.learned_at_ms))
                .then(b.1.updated_at_ms.cmp(&a.1.updated_at_ms))
        });
        Ok(scored.into_iter().take(limit).map(|(_, m)| m).collect())
    }

    pub fn search(
        &self,
        query: &str,
        workspace_cwd: Option<&Path>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        self.search_for_context_unscoped(query, workspace_cwd, None, limit)
    }

    /// A receipt can refer to an older revision after the user updates a habit.
    /// Compare both owner and revision inside the deletion statement.
    pub fn forget_private_revision(&self, principal: &str, id: &str, revision: i64) -> anyhow::Result<bool> {
        Ok(self.conn.lock().execute(
            "DELETE FROM memories WHERE id=? AND scope='user' AND author_id=? AND updated_at_ms=?",
            params![id, principal, revision],
        )? == 1)
    }

    pub fn delete(&self, id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let n = conn.execute("DELETE FROM memories WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    pub fn delete_agent_memory_key(&self, agent_id: &str, key: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM memories WHERE scope = 'agent' AND agent_id = ?1 AND key = ?2",
            params![agent_id, key],
        )?;
        Ok(())
    }

    /// Only the exact `MemoryScope::Agent` rows belonging to one bot/scope.
    pub fn list_agent_scoped_only(
        &self,
        agent_id: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        let aid = agent_id.trim();
        if aid.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock();
        let limit_i64 = i64::try_from(limit.min(1000)).unwrap_or(200);
        let mut stmt = conn.prepare(&format!(
            "SELECT {MEMORY_COLUMNS}
             FROM memories
             WHERE scope = 'agent' AND agent_id = ?1
             ORDER BY CASE tier WHEN 'profile' THEN 0 WHEN 'log' THEN 1 ELSE 2 END,
                      updated_at_ms DESC
             LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![aid, limit_i64], map_mem_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Strict Block 1 memory for Team Bots and Group Boro: only the approved Agent scope.
    pub fn format_bootstrap_block_for_agent_strict(&self, agent_id: &str) -> Option<String> {
        let records = self.list_agent_scoped_only(agent_id, 40).ok()?;
        let mut sections = Vec::new();
        let profile: Vec<_> = records
            .iter()
            .filter(|r| r.tier == MemoryTier::Profile)
            .collect();
        let recent: Vec<_> = records
            .iter()
            .filter(|r| r.tier != MemoryTier::Profile)
            .collect();
        if !profile.is_empty() {
            sections.push(format!(
                "[Profile Directives]\n{}",
                profile
                    .iter()
                    .map(|r| format!("- [agent/profile] `{}`: {}", r.key, r.content))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        if records.is_empty() && let Ok(summary) = self.get_team_context_summary(agent_id, 0)
            && !summary.prose.trim().is_empty()
        {
            sections.push(format!(
                "[Team Context Summary v{}]\n{}",
                summary.memory_version, summary.prose
            ));
        }
        if !recent.is_empty() {
            sections.push(format!(
                "[Recent Agent Facts]\n{}",
                recent
                    .iter()
                    .map(|r| format!("- [agent] `{}`: {}", r.key, r.content))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        if sections.is_empty() {
            None
        } else {
            Some(format!("<active_memory>\n{}\n</active_memory>", sections.join("\n\n")))
        }
    }

    /// Atomically replaces the Agent-scoped memory rows for an admin-edited MEMORY.md.
    pub fn sync_agent_memory_markdown(
        &self,
        agent_id: &str,
        summary_prose: &str,
        entries: &[ParsedMemoryEntry],
        author_id: Option<&str>,
        model_label: &str,
    ) -> anyhow::Result<TeamContextSummaryView> {
        if contains_credential_pattern(summary_prose) {
            anyhow::bail!("credential-like summary cannot be stored");
        }
        for entry in entries {
            if contains_credential_pattern(&entry.key)
                || contains_credential_pattern(&entry.content)
            {
                anyhow::bail!("credential-like memory cannot be stored");
            }
        }
        let previous_summary = self.get_team_context_summary(agent_id, 0)?;
        let regenerate_summary = is_placeholder_summary(summary_prose)
            || (previous_summary.summary_model == "deterministic-v1"
                && previous_summary.prose.trim() == summary_prose.trim());
        let now = now_ms();
        let author = author_id.unwrap_or("").trim().to_string();
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut existing_by_key = std::collections::HashMap::new();
        {
            let mut stmt = tx.prepare(
                "SELECT key, learned_at_ms, tags_json FROM memories
                 WHERE scope = 'agent' AND agent_id = ?1",
            )?;
            let rows = stmt.query_map(params![agent_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1).unwrap_or(0),
                    row.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (key, learned, tags_json) = row?;
                let tags = serde_json::from_str::<Vec<String>>(&tags_json).unwrap_or_default();
                existing_by_key.insert(key, (learned, tags));
            }
        }
        tx.execute(
            "DELETE FROM memories WHERE scope = 'agent' AND agent_id = ?1",
            params![agent_id],
        )?;
        for entry in entries {
            let previous = existing_by_key.get(&entry.key);
            let learned = previous
                .map(|(learned, _)| *learned)
                .filter(|v| *v > 0)
                .unwrap_or(now);
            // Preserve existing governance labels, including private imports, across Markdown edits.
            let mut tags = entry.tags.clone();
            if let Some((_, previous_tags)) = previous {
                for tag in previous_tags {
                    if !tags.contains(tag) {
                        tags.push(tag.clone());
                    }
                }
            }
            let tags_json = serde_json::to_string(&tags)?;
            tx.execute(
                "INSERT INTO memories
                   (id, scope, workspace_cwd, agent_id, author_id, key, content,
                    tags_json, updated_at_ms, tier, learned_at_ms)
                 VALUES (?1, 'agent', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    format!("mem_{}", &Uuid::new_v4().to_string()[..10]),
                    format!("agent:{agent_id}"),
                    agent_id,
                    author,
                    entry.key,
                    entry.content,
                    tags_json,
                    now,
                    tier_str(entry.tier),
                    learned,
                ],
            )?;
        }
        let (prose, model) = if regenerate_summary {
            (Self::render_deterministic_summary_on(&tx, agent_id)?, "deterministic-v1")
        } else {
            (summary_prose.trim().to_string(), model_label)
        };
        Self::write_team_context_summary(&tx, agent_id, &prose, model, now)?;
        tx.commit()?;
        drop(conn);
        self.get_team_context_summary(agent_id, 0)
    }

    pub fn get_memory_folder(
        &self,
        agent_id: &str,
        viewer_id: Option<&str>,
    ) -> anyhow::Result<MemoryFolderView> {
        let records = self.list_for_context_scoped(None, Some(agent_id), viewer_id, 500)?;
        let mut profile = Vec::new();
        let mut logs: BTreeMap<String, Vec<MemoryRecord>> = BTreeMap::new();
        for record in records
            .into_iter()
            .filter(|r| matches!(r.scope, MemoryScope::Agent | MemoryScope::User))
        {
            if record.tier == MemoryTier::Profile {
                profile.push(record);
            } else {
                logs.entry(day_key(record.learned_at_ms))
                    .or_default()
                    .push(record);
            }
        }
        Ok(MemoryFolderView {
            agent_id: agent_id.to_string(),
            profile,
            logs,
        })
    }

    pub fn get_team_context_summary(
        &self,
        agent_id: &str,
        pending_review_count: usize,
    ) -> anyhow::Result<TeamContextSummaryView> {
        let existing = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT memory_version, generated_at_ms, prose, summary_model
                 FROM agent_memory_summaries WHERE agent_id = ?1",
                params![agent_id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .ok()
        };
        let approved_fact_count = self.approved_fact_count(agent_id)?;
        let had_existing = existing.is_some();
        let (version, generated_at_ms, prose, summary_model) = if let Some(row) = existing {
            if row.3=="invalidated" || (!row.2.trim().is_empty() && is_placeholder_summary(&row.2)) {
                (row.0, row.1, self.render_deterministic_summary(agent_id)?, "deterministic-v1".to_string())
            } else {
                row
            }
        } else {
            (
                1,
                now_ms(),
                self.render_deterministic_summary(agent_id)?,
                "deterministic-v1".to_string(),
            )
        };
        if !had_existing {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT OR IGNORE INTO agent_memory_summaries
                   (agent_id, memory_version, generated_at_ms, prose, summary_model)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![agent_id, version, generated_at_ms, prose, summary_model],
            )?;
        }
        Ok(TeamContextSummaryView {
            agent_id: agent_id.to_string(),
            memory_version: u64::try_from(version).unwrap_or(1),
            generated_at_ms,
            prose,
            summary_model,
            approved_fact_count,
            pending_review_count,
        })
    }

    pub fn upsert_team_context_summary(
        &self,
        agent_id: &str,
        prose: &str,
        summary_model: &str,
    ) -> anyhow::Result<TeamContextSummaryView> {
        let next_version = Self::write_team_context_summary(
            &self.conn.lock(),
            agent_id,
            prose,
            summary_model,
            now_ms(),
        )?;
        let mut view = self.get_team_context_summary(agent_id, 0)?;
        view.memory_version = u64::try_from(next_version).unwrap_or(view.memory_version);
        Ok(view)
    }

    fn write_team_context_summary(
        conn: &Connection,
        agent_id: &str,
        prose: &str,
        summary_model: &str,
        now: i64,
    ) -> anyhow::Result<i64> {
        if let Some(v)=conn.query_row("SELECT memory_version FROM agent_memory_summaries WHERE agent_id=? AND prose=? AND summary_model=? AND NOT EXISTS(SELECT 1 FROM memory_dirty WHERE agent_id=?1)",params![agent_id,prose,summary_model],|r|r.get::<_,i64>(0)).optional()? {return Ok(v);}
        let version = conn.query_row(
            "INSERT INTO agent_memory_summaries
                (agent_id, memory_version, generated_at_ms, prose, summary_model)
             VALUES (?1, 1, ?2, ?3, ?4)
             ON CONFLICT(agent_id) DO UPDATE SET
               memory_version = agent_memory_summaries.memory_version + 1,
               generated_at_ms = excluded.generated_at_ms,
               prose = excluded.prose,
               summary_model = excluded.summary_model
             RETURNING memory_version",
            params![agent_id, now, prose, summary_model],
            |row| row.get(0),
        )?;
        Ok(version)
    }

    /// Resets a freshly promoted Team Bot to the initial v1 summary.
    pub fn reset_team_context_summary(
        &self,
        agent_id: &str,
        prose: &str,
        summary_model: &str,
    ) -> anyhow::Result<TeamContextSummaryView> {
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT INTO agent_memory_summaries (agent_id, memory_version, generated_at_ms, prose, summary_model)
                 VALUES (?1, 1, ?2, ?3, ?4)
                 ON CONFLICT(agent_id) DO UPDATE SET
                   memory_version = 1,
                   generated_at_ms = excluded.generated_at_ms,
                   prose = excluded.prose,
                   summary_model = excluded.summary_model",
                params![agent_id, now_ms(), prose, summary_model],
            )?;
        }
        self.get_team_context_summary(agent_id, 0)
    }

    pub fn bump_team_context_summary(&self, agent_id: &str) -> anyhow::Result<TeamContextSummaryView> {
        let prose = self.render_deterministic_summary(agent_id)?;
        self.upsert_team_context_summary(agent_id, &prose, "deterministic-v1")
    }

    pub fn render_deterministic_summary(&self, agent_id: &str) -> anyhow::Result<String> {
        Self::render_deterministic_summary_on(&self.conn.lock(), agent_id)
    }

    fn render_deterministic_summary_on(conn: &Connection, agent_id: &str) -> anyhow::Result<String> {
        let records = Self::list_for_context_on(conn, None, Some(agent_id), None, 200, None)?;
        // Newest row wins per key, resolving stale contradictions before rendering the summary.
        let mut seen = std::collections::HashSet::new();
        let current: Vec<_> = records
            .into_iter()
            .filter(|r| r.scope == MemoryScope::Agent && seen.insert(r.key.clone()))
            .collect();
        if current.is_empty() {
            return Ok(String::new());
        }
        let profile: Vec<_> = current
            .iter()
            .filter(|r| r.tier == MemoryTier::Profile)
            .collect();
        let recent: Vec<_> = current
            .iter()
            .filter(|r| r.tier != MemoryTier::Profile)
            .take(20)
            .collect();
        let mut lines = vec!["## Profile Directives".to_string()];
        if profile.is_empty() {
            lines.push("- No standing directives recorded yet.".to_string());
        } else {
            for record in profile {
                lines.push(format!(
                    "- **{}**: {}",
                    record.key,
                    normalize_relative_dates(record.content.trim(), record.learned_at_ms)
                ));
            }
        }
        lines.push(String::new());
        lines.push("## Recent Team Facts".to_string());
        if recent.is_empty() {
            lines.push("- No recent team facts recorded yet.".to_string());
        } else {
            for record in recent {
                let date = day_key(record.learned_at_ms);
                lines.push(format!(
                    "- **{}** ({}): {}",
                    record.key,
                    date,
                    normalize_relative_dates(record.content.trim(), record.learned_at_ms)
                ));
            }
        }
        Ok(lines.join("\n"))
    }

    pub fn approved_fact_count(&self, agent_id: &str) -> anyhow::Result<usize> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM memories WHERE scope = 'agent' AND agent_id = ?1",
            params![agent_id],
            |row| row.get(0),
        )?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Formats up to 20 active memories + `<workspace>/.agent/MEMORY.md` for session bootstrap.
    pub fn format_bootstrap_block(&self, workspace_cwd: &Path) -> Option<String> {
        self.format_bootstrap_block_for_session(workspace_cwd, None, None)
    }

    pub fn format_bootstrap_block_for_agent(
        &self,
        workspace_cwd: &Path,
        agent_id: Option<&str>,
    ) -> Option<String> {
        self.format_bootstrap_block_for_session(workspace_cwd, agent_id, None)
    }

    /// Prioritized Block 1 memory rendering: profile, team summary, user preferences, recent facts.
    pub fn format_bootstrap_block_for_session(
        &self,
        workspace_cwd: &Path,
        agent_id: Option<&str>,
        viewer_principal_id: Option<&str>,
    ) -> Option<String> {
        let mut sections = Vec::new();
        let mut profile_lines = Vec::new();
        let mem_md = workspace_cwd.join(".agent").join("MEMORY.md");
        if mem_md.is_file()
            && let Ok(text) = std::fs::read_to_string(&mem_md)
        {
            let clipped: String = text.chars().take(4000).collect();
            if !clipped.trim().is_empty() {
                profile_lines.push(format!("[.agent/MEMORY.md]\n{}", clipped.trim()));
            }
        }

        let records = self
            .list_for_context_scoped(Some(workspace_cwd), agent_id, viewer_principal_id, 40)
            .unwrap_or_default();
        let mut user_lines = Vec::new();
        let mut recent_lines = Vec::new();
        for rec in records {
            let tag = match rec.scope {
                MemoryScope::Global => "global",
                MemoryScope::Workspace => "workspace",
                MemoryScope::Agent => "agent",
                MemoryScope::User => "user",
            };
            let line = format!("- [{tag}/{:?}] `{}`: {}", rec.tier, rec.key, rec.content);
            match (rec.scope, rec.tier) {
                (MemoryScope::User, _) => user_lines.push(line),
                (_, MemoryTier::Profile) => profile_lines.push(line),
                _ => recent_lines.push(line),
            }
        }
        if !profile_lines.is_empty() {
            sections.push(format!(
                "[Profile Directives]\n{}",
                profile_lines.join("\n")
            ));
        }
        if profile_lines.is_empty() && recent_lines.is_empty() && let Some(aid) = agent_id {
            if let Ok(summary) = self.get_team_context_summary(aid, 0)
                && !summary.prose.trim().is_empty()
            {
                sections.push(format!(
                    "[Team Context Summary v{}]\n{}",
                    summary.memory_version, summary.prose
                ));
            }
        }
        if !user_lines.is_empty() {
            sections.push(format!(
                "[Personal Collaboration Preferences]\n{}",
                user_lines.join("\n")
            ));
        }
        if !recent_lines.is_empty() {
            sections.push(format!(
                "[Recent Workspace & Journal Facts]\n{}",
                recent_lines.join("\n")
            ));
        }
        if sections.is_empty() {
            None
        } else {
            Some(format!("<active_memory>\n{}\n</active_memory>", sections.join("\n\n")))
        }
    }
}

fn normalize_relative_dates(content: &str, learned_at_ms: i64) -> String {
    let mut out = content.to_string();
    let today = day_key(learned_at_ms);
    let yesterday = day_key(learned_at_ms.saturating_sub(86_400_000));
    let last_week = day_key(learned_at_ms.saturating_sub(7 * 86_400_000));
    for (needle, replacement) in [
        ("昨天", yesterday.as_str()),
        ("yesterday", yesterday.as_str()),
        ("今天", today.as_str()),
        ("today", today.as_str()),
        ("上周", last_week.as_str()),
        ("last week", last_week.as_str()),
    ] {
        out = out.replace(needle, replacement);
    }
    out
}

fn map_mem_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryRecord> {
    let id: String = row.get(0)?;
    let scope = scope_from_str(&row.get::<_, String>(1)?);
    let ws: String = row.get(2)?;
    let key: String = row.get(3)?;
    let content: String = row.get(4)?;
    let tags_json: String = row.get(5)?;
    let updated_at_ms: i64 = row.get(6)?;
    let agent_id_str: String = row.get(7).unwrap_or_default();
    let author_id_str: String = row.get(8).unwrap_or_default();
    let tier = tier_from_str(&row.get::<_, String>(9).unwrap_or_else(|_| "log".to_string()));
    let learned_raw: i64 = row.get(10).unwrap_or(0);
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    Ok(MemoryRecord {
        id,
        scope,
        workspace_cwd: if scope == MemoryScope::Workspace && !ws.is_empty() {
            Some(ws)
        } else {
            None
        },
        agent_id: if agent_id_str.is_empty() {
            None
        } else {
            Some(agent_id_str)
        },
        author_id: if author_id_str.is_empty() {
            None
        } else {
            Some(author_id_str)
        },
        key,
        content,
        tags,
        tier,
        learned_at_ms: if learned_raw > 0 { learned_raw } else { updated_at_ms },
        updated_at_ms,
    })
}

impl MemoryStore {
    /// Searches memories visible to `(workspace_cwd, agent_id, caller_id)` using
    /// `xai-grok-memory` keyword query expansion and Maximal Marginal Relevance (MMR) diversity re-ranking,
    /// while strictly preserving the three-tier multi-tenant memory RBAC visibility scope.
    pub fn search_ranked_scoped(
        &self,
        query: &str,
        workspace_cwd: Option<&Path>,
        agent_id: Option<&str>,
        caller_id: Option<&str>,
        limit: usize,
    ) -> anyhow::Result<Vec<MemoryRecord>> {
        let candidates = self.list_for_context_scoped(workspace_cwd, agent_id, caller_id, 200)?;
        if candidates.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let keywords = xai_grok_memory::query_expansion::extract_keywords(query);
        let query_lower = query.trim().to_ascii_lowercase();
        if keywords.is_empty() && query_lower.is_empty() {
            return Ok(candidates.into_iter().take(limit).collect());
        }

        let mut scored: Vec<(usize, f64, xai_grok_memory::SearchResult)> = Vec::new();
        for (idx, rec) in candidates.iter().enumerate() {
            let haystack = format!("{} {} {}", rec.key, rec.content, rec.tags.join(" "))
                .to_ascii_lowercase();
            let mut hits = 0usize;
            for kw in &keywords {
                if haystack.contains(&kw.to_ascii_lowercase()) {
                    hits += 1;
                }
            }
            if hits == 0 && !query_lower.is_empty() && haystack.contains(&query_lower) {
                hits = 1;
            }
            if hits == 0 {
                continue;
            }
            let rel = (hits as f64) / (keywords.len().max(1) as f64);
            let tier_boost = match rec.tier {
                MemoryTier::Profile => 0.15,
                MemoryTier::Log => 0.05,
                MemoryTier::Journal => 0.0,
            };
            let score = (rel + tier_boost).min(1.0);
            scored.push((
                idx,
                score,
                xai_grok_memory::SearchResult {
                    chunk_id: rec.id.clone(),
                    path: rec.key.clone(),
                    start_line: 0,
                    end_line: 0,
                    score,
                    snippet: rec.content.clone(),
                    source: scope_str(rec.scope).to_string(),
                    created_at: rec.updated_at_ms / 1000,
                },
            ));
        }

        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut results: Vec<xai_grok_memory::SearchResult> =
            scored.iter().map(|(_, _, r)| r.clone()).collect();
        let relevance: Vec<f64> = scored.iter().map(|(_, s, _)| *s).collect();
        xai_grok_memory::mmr::mmr_rerank(
            &mut results,
            &relevance,
            &xai_grok_memory::MmrConfig::default(),
        );

        let mut by_id: std::collections::HashMap<String, MemoryRecord> = candidates
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        let mut out = Vec::with_capacity(limit.min(results.len()));
        for r in results.into_iter().take(limit) {
            if let Some(rec) = by_id.remove(&r.chunk_id) {
                out.push(rec);
            }
        }
        Ok(out)
    }

    /// Chunks a long markdown memory document via `xai-grok-memory::chunker` for indexing/consolidation.
    pub fn chunk_markdown_document(content: &str) -> Vec<xai_grok_memory::chunker::Chunk> {
        xai_grok_memory::chunker::chunk_markdown(
            content,
            &xai_grok_memory::MemoryIndexConfig::default(),
        )
    }

    /// Acquires the cross-process Dream memory consolidation lock under an explicit `data_dir`.
    pub fn acquire_dream_lock(
        data_dir: &Path,
        stale_secs: u64,
    ) -> std::io::Result<Option<xai_grok_memory::dream_lock::DreamLockGuard>> {
        let lock = xai_grok_memory::dream_lock::DreamLock::new(data_dir);
        lock.acquire(stale_secs)
    }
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
            .search_for_context("lodash", Some(ws.path()), Some("agt_team_sec"), None, 10)
            .unwrap();
        assert_eq!(sec_hits.len(), 1);
        assert_eq!(sec_hits[0].key, "cve_policy");

        let other_hits = store
            .search_for_context("lodash", Some(ws.path()), Some("agt_other"), None, 10)
            .unwrap();
        assert!(
            other_hits.is_empty(),
            "Different agent_id must not receive private agent-scoped memory"
        );
    }

    #[test]
    fn user_scope_is_isolated_and_credentials_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::open(&dir.path().join("mem.db")).unwrap();
        store
            .upsert_detailed(
                MemoryScope::User,
                None,
                Some("agt_team_sec"),
                Some("usr_alice"),
                "pref",
                "Alice prefers concise reports",
                vec![],
                MemoryTier::Profile,
                now_ms(),
            )
            .unwrap();
        let alice = store
            .list_for_context_scoped(None, Some("agt_team_sec"), Some("usr_alice"), 20)
            .unwrap();
        assert!(alice.iter().any(|m| m.key == "pref"));
        let pref = alice.iter().find(|m| m.key == "pref").unwrap();
        for exact in [pref.key.as_str(), pref.id.as_str()] {
            let lookup = |agent, viewer| store.lookup_for_context_scoped(None, Some(agent), viewer, exact).unwrap();
            assert_eq!(lookup("agt_team_sec","usr_alice"), vec![pref.clone()]);
            assert!(lookup("agt_team_sec","usr_bob").is_empty());
            assert!(lookup("agt_other","usr_alice").is_empty());
        }
        let bob = store
            .list_for_context_scoped(None, Some("agt_team_sec"), Some("usr_bob"), 20)
            .unwrap();
        assert!(!bob.iter().any(|m| m.key == "pref"));
        assert!(
            store
                .upsert_detailed(
                    MemoryScope::User,
                    None,
                    Some("agt_team_sec"),
                    Some("usr_alice"),
                    "secret",
                    "sk-proj-012345678901234567890123456789",
                    vec![],
                    MemoryTier::Log,
                    now_ms(),
                )
                .is_err()
        );
    }

    #[test]
    fn memory_folder_and_team_summary_are_versioned() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::open(&dir.path().join("mem.db")).unwrap();
        store
            .upsert_detailed(
                MemoryScope::Agent,
                None,
                Some("agt_team_sec"),
                Some("usr_alice"),
                "policy",
                "Always verify lockfiles",
                vec![],
                MemoryTier::Profile,
                now_ms(),
            )
            .unwrap();
        let folder = store.get_memory_folder("agt_team_sec", Some("usr_alice")).unwrap();
        assert_eq!(folder.profile.len(), 1);
        let initial = store.get_team_context_summary("agt_team_sec", 0).unwrap();
        assert_eq!(initial.memory_version, 1);
        let updated = store
            .upsert_team_context_summary("agt_team_sec", "## Summary", "mock")
            .unwrap();
        assert_eq!(updated.memory_version, 2);
    }

    #[test]
    fn ranked_memory_search_uses_mmr_while_enforcing_tenant_rbac() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::open(&dir.path().join("mem_mmr.db")).unwrap();
        store
            .upsert_detailed(
                MemoryScope::User,
                None,
                Some("agt_team_sec"),
                Some("usr_alice"),
                "deploy_k8s_a",
                "Kubernetes rollout uses helm blue-green strategy in prod",
                vec!["k8s".into()],
                MemoryTier::Profile,
                now_ms(),
            )
            .unwrap();
        store
            .upsert_detailed(
                MemoryScope::User,
                None,
                Some("agt_team_sec"),
                Some("usr_bob"),
                "deploy_k8s_bob",
                "Bob private kubernetes rollout secret notes",
                vec!["k8s".into()],
                MemoryTier::Profile,
                now_ms(),
            )
            .unwrap();

        let alice_hits = store
            .search_ranked_scoped("kubernetes rollout", None, Some("agt_team_sec"), Some("usr_alice"), 5)
            .unwrap();
        assert_eq!(alice_hits.len(), 1);
        assert_eq!(alice_hits[0].key, "deploy_k8s_a");

        let chunks = MemoryStore::chunk_markdown_document("# Title\n\n## Section A\nHello world\n");
        assert!(!chunks.is_empty());
        let guard = MemoryStore::acquire_dream_lock(dir.path(), 60).unwrap();
        assert!(guard.is_some());
    }
}

impl MemoryStore {
    /// Only the gateway can issue a session with matching employee, job and
    /// project bindings. Do not mix unclassified Global rows into this result.
    pub fn knowledge_for_session(&self, session: &str, principal: &str, query: &str) -> anyhow::Result<Vec<serde_json::Value>> {
        let conn = self.conn.lock();
        if !conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='view' AND name='session_knowledge')",[],|r|r.get::<_,bool>(0))? {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare(
            "SELECT id,scope_kind,topic,content,source_ref,version,digest,valid_until FROM session_knowledge
             WHERE session_id=?1 AND principal_id=?2 AND valid_until>?3
             AND (?4='' OR instr(lower(topic),lower(?4))>0 OR instr(lower(content),lower(?4))>0)
             ORDER BY instr(lower(topic),lower(?4))>0 DESC, scope_kind DESC, version DESC,id LIMIT 8")?;
        let rows = stmt.query_map(params![session,principal,now_ms(),query.trim()],|r|Ok(serde_json::json!({
            "entry_id":r.get::<_,String>(0)?,"scope":r.get::<_,String>(1)?,
            "topic":r.get::<_,String>(2)?,"content":r.get::<_,String>(3)?,
            "source_ref":r.get::<_,String>(4)?,"version":r.get::<_,i64>(5)?,
            "digest":r.get::<_,String>(6)?,"valid_until":r.get::<_,i64>(7)?
        })))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
