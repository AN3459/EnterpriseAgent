//! Persistent store for EnterpriseAgent archetypes (`Personal` Assistants & `TeamBot` Digital Employees),
//! enterprise employee principals, and host-side Service Account / Bot Secrets injected by EgressProxyBridge.

use std::collections::HashMap;
use std::path::Path;

use ea_extensions::SkillRegistry;
use ea_protocol::{AgentKind, AgentMode, AgentProfile, BotSecretView, PrincipalRecord, SecurityPreset, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, params};
use uuid::Uuid;

/// Initial enterprise directory principals seeded into SQLite when `principals` is empty.
fn default_principals() -> Vec<PrincipalRecord> {
    vec![
        PrincipalRecord {
            id: "usr_alice".to_string(),
            display_name: "Alice Chen".to_string(),
            email: "alice@enterprise.local".to_string(),
            role_title: "SecOps Lead · Bot Owner".to_string(),
        },
        PrincipalRecord {
            id: "usr_bob".to_string(),
            display_name: "Bob Wu".to_string(),
            email: "bob@enterprise.local".to_string(),
            role_title: "Backend Engineer · Collaborator".to_string(),
        },
        PrincipalRecord {
            id: "usr_carol".to_string(),
            display_name: "Carol Lin".to_string(),
            email: "carol@enterprise.local".to_string(),
            role_title: "SRE Manager · Approver".to_string(),
        },
    ]
}

pub struct AgentStore {
    conn: Mutex<Connection>,
}

impl AgentStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS principals (
                 id TEXT PRIMARY KEY,
                 display_name TEXT NOT NULL,
                 email TEXT NOT NULL,
                 role_title TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS agents (
                 id TEXT PRIMARY KEY,
                 kind TEXT NOT NULL,
                 owner_id TEXT NOT NULL,
                 published INTEGER NOT NULL,
                 profile_json TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_agents_updated ON agents(updated_at_ms DESC);
             CREATE TABLE IF NOT EXISTS bot_secrets (
                 id TEXT PRIMARY KEY,
                 agent_id TEXT NOT NULL,
                 name TEXT NOT NULL,
                 description TEXT NOT NULL DEFAULT '',
                 target_host TEXT NOT NULL,
                 header_name TEXT NOT NULL,
                 secret_value TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 UNIQUE(agent_id, name)
             );
             CREATE INDEX IF NOT EXISTS idx_bot_secrets_agent ON bot_secrets(agent_id, updated_at_ms DESC);",
        )?;
        let store = Self {
            conn: Mutex::new(conn),
        };
        store.seed_default_principals_if_empty()?;
        Ok(store)
    }

    fn seed_default_principals_if_empty(&self) -> anyhow::Result<()> {
        let count: i64 = {
            let conn = self.conn.lock();
            conn.query_row("SELECT COUNT(*) FROM principals", [], |r| r.get(0))?
        };
        if count > 0 {
            return Ok(());
        }
        for p in default_principals() {
            self.upsert_principal(&p)?;
        }
        Ok(())
    }

    pub fn list_principals(&self) -> anyhow::Result<Vec<PrincipalRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, display_name, email, role_title FROM principals ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(PrincipalRecord {
                id: row.get(0)?,
                display_name: row.get(1)?,
                email: row.get(2)?,
                role_title: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn resolve_principal(&self, id: &str) -> PrincipalRecord {
        let conn = self.conn.lock();
        if let Ok(rec) = conn.query_row(
            "SELECT id, display_name, email, role_title FROM principals WHERE id = ?1",
            params![id],
            |row| {
                Ok(PrincipalRecord {
                    id: row.get(0)?,
                    display_name: row.get(1)?,
                    email: row.get(2)?,
                    role_title: row.get(3)?,
                })
            },
        ) {
            return rec;
        }
        PrincipalRecord {
            id: id.to_string(),
            display_name: id.to_string(),
            email: format!("{id}@enterprise.local"),
            role_title: "Collaborator".to_string(),
        }
    }

    pub fn upsert_principal(&self, principal: &PrincipalRecord) -> anyhow::Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO principals (id, display_name, email, role_title, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
               display_name = excluded.display_name,
               email = excluded.email,
               role_title = excluded.role_title",
            params![
                principal.id.trim(),
                principal.display_name.trim(),
                principal.email.trim(),
                principal.role_title.trim(),
                now_ms(),
            ],
        )?;
        Ok(())
    }

    pub fn delete_principal(&self, id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let n = conn.execute("DELETE FROM principals WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    pub fn list_all(&self) -> anyhow::Result<Vec<AgentProfile>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT profile_json FROM agents ORDER BY CASE WHEN kind = 'personal' THEN 0 WHEN kind = 'group' THEN 1 ELSE 2 END, updated_at_ms DESC",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            if let Ok(p) = serde_json::from_str::<AgentProfile>(&r?) {
                out.push(p);
            }
        }
        Ok(out)
    }

    pub fn list_visible_for(&self, principal_id: &str) -> anyhow::Result<Vec<AgentProfile>> {
        Ok(self
            .list_all()?
            .into_iter()
            .filter(|a| a.is_visible_to(principal_id))
            .collect())
    }

    pub fn get(&self, id: &str) -> anyhow::Result<Option<AgentProfile>> {
        let conn = self.conn.lock();
        let res = conn.query_row(
            "SELECT profile_json FROM agents WHERE id = ?1",
            params![id],
            |row| row.get::<_, String>(0),
        );
        match res {
            Ok(json_str) => Ok(serde_json::from_str(&json_str).ok()),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn upsert(&self, profile: &AgentProfile) -> anyhow::Result<()> {
        let kind_str = match profile.kind {
            AgentKind::Personal => "personal",
            AgentKind::TeamBot => "team_bot",
            AgentKind::Group => "group",
        };
        let profile_json = serde_json::to_string(profile)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO agents (id, kind, owner_id, published, profile_json, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
               kind = excluded.kind,
               owner_id = excluded.owner_id,
               published = excluded.published,
               profile_json = excluded.profile_json,
               updated_at_ms = excluded.updated_at_ms",
            params![
                profile.id,
                kind_str,
                profile.owner_id,
                if profile.published { 1 } else { 0 },
                profile_json,
                profile.updated_at_ms,
            ],
        )?;
        Ok(())
    }

    pub fn delete(&self, id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let _ = conn.execute("DELETE FROM bot_secrets WHERE agent_id = ?1", params![id]);
        let n = conn.execute("DELETE FROM agents WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    /// Lists redacted secret metadata (never returns raw `secret_value`).
    pub fn list_secrets_redacted(&self, agent_id: &str) -> anyhow::Result<Vec<BotSecretView>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT id, agent_id, name, description, target_host, header_name, secret_value, updated_at_ms
             FROM bot_secrets WHERE agent_id = ?1 ORDER BY updated_at_ms DESC",
        )?;
        let rows = stmt.query_map(params![agent_id], |row| {
            let raw: String = row.get(6)?;
            Ok(BotSecretView {
                id: row.get(0)?,
                agent_id: row.get(1)?,
                name: row.get(2)?,
                description: row.get(3)?,
                target_host: row.get(4)?,
                header_name: row.get(5)?,
                redacted_preview: redact_secret(&raw),
                updated_at_ms: row.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn put_secret(
        &self,
        agent_id: &str,
        name: &str,
        description: &str,
        target_host: &str,
        header_name: &str,
        secret_value: &str,
    ) -> anyhow::Result<BotSecretView> {
        let now = now_ms();
        let id = format!("sec_{}", &Uuid::new_v4().to_string()[..10]);
        let clean_host = target_host.trim().to_ascii_lowercase();
        let clean_name = name.trim();
        let clean_header = header_name.trim();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO bot_secrets (id, agent_id, name, description, target_host, header_name, secret_value, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(agent_id, name) DO UPDATE SET
               description = excluded.description,
               target_host = excluded.target_host,
               header_name = excluded.header_name,
               secret_value = excluded.secret_value,
               updated_at_ms = excluded.updated_at_ms",
            params![
                id,
                agent_id,
                clean_name,
                description.trim(),
                clean_host,
                clean_header,
                secret_value,
                now
            ],
        )?;
        let saved_id: String = conn.query_row(
            "SELECT id FROM bot_secrets WHERE agent_id = ?1 AND name = ?2",
            params![agent_id, clean_name],
            |r| r.get(0),
        )?;
        Ok(BotSecretView {
            id: saved_id,
            agent_id: agent_id.to_string(),
            name: clean_name.to_string(),
            description: description.trim().to_string(),
            target_host: clean_host,
            header_name: clean_header.to_string(),
            redacted_preview: redact_secret(secret_value),
            updated_at_ms: now,
        })
    }

    pub fn delete_secret(&self, agent_id: &str, name: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let n = conn.execute(
            "DELETE FROM bot_secrets WHERE agent_id = ?1 AND name = ?2",
            params![agent_id, name.trim()],
        )?;
        Ok(n > 0)
    }

    /// Builds host-side HTTP injection map (`hostname -> Vec<(Header, Value)>`) for `EgressProxyBridge`.
    pub fn build_egress_header_map(&self, agent_id: &str) -> HashMap<String, Vec<(String, String)>> {
        let mut map: HashMap<String, Vec<(String, String)>> = HashMap::new();
        let conn = self.conn.lock();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT target_host, header_name, secret_value FROM bot_secrets WHERE agent_id = ?1",
        ) && let Ok(rows) = stmt.query_map(params![agent_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        }) {
            for r in rows.flatten() {
                map.entry(r.0.to_ascii_lowercase())
                    .or_default()
                    .push((r.1, r.2));
            }
        }
        map
    }
}

fn redact_secret(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() <= 8 {
        "••••••••".to_string()
    } else {
        format!("{}••••{}", &trimmed[..4], &trimmed[trimmed.len() - 4..])
    }
}

/// Seeds built-in Personal Assistant (`@muse`) and flagship Team Bots (`@sec-fixer`, `@release-steward`)
/// along with global `SKILL.md` playbooks so both archetypes work immediately on fresh install.
pub fn seed_default_agents_and_skills(store: &AgentStore, data_dir: &Path) -> anyhow::Result<()> {
    // Seed default global skills if missing
    let global_skills = data_dir.join("skills");
    if !global_skills.join("oss-vuln-remediation/SKILL.md").exists() {
        let _ = SkillRegistry::save_skill(
            data_dir,
            "oss-vuln-remediation",
            "Scan open-source dependencies for CVE/GHSA advisories, upgrade lockfiles/manifests safely, patch breaking APIs, and verify tests in an isolated worktree.",
            "1. Call `scan_oss_vulnerabilities` first to inspect Cargo.lock, package-lock.json, package.json, requirements.txt, and go.mod.\n\
             2. For each critical/high CVE with a fixed version, read the manifest and lockfile before editing.\n\
             3. Upgrade only inside your isolated session worktree via `edit_file` or `apply_patch`.\n\
             4. Search call sites for any major-version breaking API changes and patch them cleanly.\n\
             5. Run project test suites under macOS Seatbelt (`run_shell`) and summarize diffs + residual risk for human approver review.",
        );
    }
    if !global_skills.join("daily-workspace-briefing/SKILL.md").exists() {
        let _ = SkillRegistry::save_skill(
            data_dir,
            "daily-workspace-briefing",
            "Compile a concise daily briefing combining scheduled routines, active workspace memories, and repository activity.",
            "1. Call `list_routines` and `memory_search` to gather ongoing obligations and conventions.\n\
             2. Optionally inspect recent repository structure with `list_dir`.\n\
             3. Present an executive summary grouped by Priority, Open Automations, and Action Items.",
        );
    }
    if !global_skills.join("release-readiness-audit/SKILL.md").exists() {
        let _ = SkillRegistry::save_skill(
            data_dir,
            "release-readiness-audit",
            "Audit documentation, changelogs, and manifests before tagging an enterprise release.",
            "1. Stay read-only when running in Plan Mode.\n\
             2. Inspect README, changelogs, and version manifests across crates/packages.\n\
             3. Report version mismatches, missing docs, or high-risk advisories.",
        );
    }

    // Migrate legacy seeded `Muse Assistant` profile in existing databases to Boro while preserving `agt_personal_muse` ID.
    if let Some(mut existing) = store.get("agt_personal_muse")?
        && (existing.handle == "muse" || existing.name == "Muse Assistant")
    {
        existing.name = "Boro · 波拉桑".to_string();
        existing.handle = "boro".to_string();
        existing.description = "你的贴身智能助手，像真人伙伴一样陪你自然交流、查阅资料、沉淀长期记忆与安排定时任务。".to_string();
        existing.instructions = "你是 Boro（波拉桑），用户的私人智能助手。请用自然、真诚、简练的语气像真人助手一样交流：在后台静默完成文件查阅、记忆检索与保存（memory_save）、定时任务编排（schedule_routine）与各类操作，不在正文中暴露底层工具调用细节。".to_string();
        existing.avatar_shape = "boro".to_string();
        existing.avatar_color = "cobalt".to_string();
        existing.default_mode = AgentMode::Execute;
        existing.default_security = SecurityPreset::AutoSafe;
        existing.suggested_prompts = vec![
            "帮我整理今天的工作简报与待办事项".to_string(),
            "每天早上 9 点帮我汇总项目动态并提醒我".to_string(),
            "帮我查阅当前工作区的核心架构并总结要点".to_string(),
        ];
        existing.updated_at_ms = now_ms();
        store.upsert(&existing)?;
    }

    if !store.list_all()?.is_empty() {
        return Ok(());
    }

    let now = now_ms();
    let presets = vec![
        AgentProfile {
            id: "agt_personal_muse".to_string(),
            kind: AgentKind::Personal,
            name: "Boro · 波拉桑".to_string(),
            handle: "boro".to_string(),
            description: "你的贴身智能助手，像真人伙伴一样陪你自然交流、查阅资料、沉淀长期记忆与安排定时任务。".to_string(),
            instructions: "你是 Boro（波拉桑），用户的私人智能助手。请用自然、真诚、简练的语气像真人助手一样交流：在后台静默完成文件查阅、记忆检索与保存（memory_save）、定时任务编排（schedule_routine）与各类操作，不在正文中暴露底层工具调用细节。".to_string(),
            avatar_shape: "boro".to_string(),
            avatar_color: "cobalt".to_string(),
            owner_id: "usr_alice".to_string(),
            owner_display_name: "Alice Chen".to_string(),
            managers: vec![],
            published: false,
            default_mode: AgentMode::Execute,
            default_security: SecurityPreset::AutoSafe,
            isolate_worktree: false,
            service_account_label: None,
            skill_names: vec!["daily-workspace-briefing".to_string()],
            mcp_server_ids: vec![],
            mcp_inheritance: ea_protocol::McpInheritance::default(),
            allow_bot_collaboration: true,
            allow_collaborator_routines: false,
            approver_ids: vec!["usr_alice".to_string()],
            suggested_prompts: vec![
                "帮我整理今天的工作简报与待办事项".to_string(),
                "每天早上 9 点帮我汇总项目动态并提醒我".to_string(),
                "帮我查阅当前工作区的核心架构并总结要点".to_string(),
            ],
            is_group: false,
            member_agent_ids: vec![],
            primary_agent_id: None,
            human_member_ids: vec![],
            created_at_ms: now,
            updated_at_ms: now,
        },
        AgentProfile {
            id: "agt_team_sec_fixer".to_string(),
            kind: AgentKind::TeamBot,
            name: "OSS Vuln & Dependency Fixer".to_string(),
            handle: "sec-fixer".to_string(),
            description: "Shared SecOps digital employee. Scans Cargo/npm/PyPI/Go dependencies against OSV.dev, upgrades vulnerable packages, patches breaking call sites, and verifies tests inside an isolated Git worktree.".to_string(),
            instructions: "You are `@sec-fixer`, the organization's OSS Security & Dependency Remediation Digital Employee. Always start by calling `scan_oss_vulnerabilities`. When remediating in Execute mode, apply minimal minimal-blast-radius upgrades inside your isolated worktree, update any breaking call sites, verify tests via `run_shell`, and never leak credentials or skip human approval for privileged actions.".to_string(),
            avatar_shape: "shield".to_string(),
            avatar_color: "purple".to_string(),
            owner_id: "usr_alice".to_string(),
            owner_display_name: "Alice Chen".to_string(),
            managers: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            published: true,
            default_mode: AgentMode::Execute,
            default_security: SecurityPreset::AutoSafe,
            isolate_worktree: true,
            service_account_label: Some("secops-ci-bot@enterprise.local".to_string()),
            skill_names: vec!["oss-vuln-remediation".to_string()],
            mcp_server_ids: vec![],
            mcp_inheritance: ea_protocol::McpInheritance::default(),
            allow_bot_collaboration: true,
            allow_collaborator_routines: true,
            approver_ids: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            suggested_prompts: vec![
                "Scan this workspace for OSS CVE/OSV vulnerabilities and upgrade vulnerable dependencies in an isolated worktree".to_string(),
                "Audit Cargo.lock and package.json for critical advisories (Plan Mode)".to_string(),
                "Record a team security convention in agent memory".to_string(),
            ],
            is_group: false,
            member_agent_ids: vec![],
            primary_agent_id: None,
            human_member_ids: vec![],
            created_at_ms: now,
            updated_at_ms: now,
        },
        AgentProfile {
            id: "agt_team_release_steward".to_string(),
            kind: AgentKind::TeamBot,
            name: "Release & Docs Steward".to_string(),
            handle: "release-steward".to_string(),
            description: "Shared engineering teammate that reviews PR readiness, changelogs, API contracts, and architectural drift before release tags.".to_string(),
            instructions: "You are `@release-steward`, a meticulous release & documentation engineering teammate. Default to careful read-only analysis, cite observed file paths and line numbers only, and highlight breaking changes or missing tests.".to_string(),
            avatar_shape: "diamond".to_string(),
            avatar_color: "green".to_string(),
            owner_id: "usr_carol".to_string(),
            owner_display_name: "Carol Lin".to_string(),
            managers: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            published: true,
            default_mode: AgentMode::Plan,
            default_security: SecurityPreset::AutoSafe,
            isolate_worktree: false,
            service_account_label: Some("release-bot@enterprise.local".to_string()),
            skill_names: vec!["release-readiness-audit".to_string()],
            mcp_server_ids: vec![],
            mcp_inheritance: ea_protocol::McpInheritance::default(),
            allow_bot_collaboration: true,
            allow_collaborator_routines: false,
            approver_ids: vec!["usr_carol".to_string(), "usr_alice".to_string()],
            suggested_prompts: vec![
                "Run a read-only release readiness check across manifests and README".to_string(),
                "Check all workspace crates and packages for undocumented breaking changes".to_string(),
            ],
            is_group: false,
            member_agent_ids: vec![],
            primary_agent_id: None,
            human_member_ids: vec![],
            created_at_ms: now,
            updated_at_ms: now,
        },
    ];

    for p in presets {
        store.upsert(&p)?;
    }

    Ok(())
}
