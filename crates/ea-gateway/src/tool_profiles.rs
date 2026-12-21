//! Tool Catalog, versioned Department Job Tool Profiles, per-Agent bindings,
//! exact-serialization token impact previews, and live intersection enforcement.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Json, Router, routing::{get, post}};
use ea_core::context::{
    builtin_tool_profile_templates, compute_tool_schema_hash, estimate_text_tokens,
    select_tool_definitions, system_prompt_for_tools, tool_catalog, STATIC_SYSTEM_PROMPT,
};
use ea_core::tools::ToolAuthzFn;
use ea_extensions::SkillRegistry;
use ea_protocol::{
    AgentProfile, EffectiveToolItem, EffectiveTools, SessionMeta, ToolBinding, ToolCatalogEntry,
    ToolDependencyWarning, ToolEnvMigrationEntry, ToolEnvMigrationPreview, ToolProfilePreviewRequest,
    ToolProfilePreviewResponse, ToolProfileRevision, ToolPromptBreakdown, ToolSelectionMode,
    now_ms,
};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::GatewayState;
use crate::authz::signed;

pub struct ToolProfileStore(Mutex<Connection>);

#[derive(Debug, Clone, Deserialize)]
pub struct SaveDepartmentProfileRequest {
    pub job_code: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<i64>,
    #[serde(default)]
    pub rollback_to_version: Option<i64>,
    #[serde(default)]
    pub selection_mode: ToolSelectionMode,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub denied_tools: Vec<String>,
    #[serde(default)]
    pub change_reason: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveAgentToolBindingRequest {
    #[serde(default)]
    pub department_id: Option<String>,
    #[serde(default)]
    pub job_code: Option<String>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<i64>,
    #[serde(default)]
    pub selection_mode: ToolSelectionMode,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub denied_tools: Vec<String>,
    #[serde(default)]
    pub change_reason: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct EnvMigrationApplyRequest {
    #[serde(default)]
    pub overwrite_conflicts: bool,
    #[serde(default)]
    pub change_reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveAgentToolBindingResponse {
    pub binding: ToolBinding,
    pub previous_revision: i64,
    pub affected_session_count: usize,
    pub effective_timing_note_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveDepartmentProfileResponse {
    pub profile: ToolProfileRevision,
    pub previous_revision: i64,
    pub affected_session_count: usize,
}

#[derive(Debug, Clone)]
pub struct ResolvedSessionTools {
    pub pinned_tool_ids: Option<Vec<String>>,
    pub template_version: Option<String>,
    pub system_prompt_variant: Option<String>,
    pub policy_revision: i64,
}

fn valid_catalog_ids() -> HashSet<String> {
    tool_catalog().into_iter().map(|e| e.id).collect()
}

pub(crate) fn validate_tool_ids(allowed: &[String], denied: &[String]) -> Result<(), (StatusCode, String)> {
    let valid = valid_catalog_ids();
    for id in allowed.iter().chain(denied.iter()) {
        if !valid.contains(id.as_str()) {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("Unknown tool ID in policy: `{id}`"),
            ));
        }
    }
    Ok(())
}

fn canonical_dedup(ids: &[String]) -> Vec<String> {
    let set: HashSet<&str> = ids.iter().map(|s| s.as_str()).collect();
    tool_catalog()
        .into_iter()
        .filter(|e| set.contains(e.id.as_str()))
        .map(|e| e.id)
        .collect()
}

fn mode_to_str(m: ToolSelectionMode) -> &'static str {
    match m {
        ToolSelectionMode::Inherit => "inherit",
        ToolSelectionMode::Explicit => "explicit",
    }
}

fn str_to_mode(s: &str) -> anyhow::Result<ToolSelectionMode> {
    match s {
        "inherit" => Ok(ToolSelectionMode::Inherit),
        "explicit" => Ok(ToolSelectionMode::Explicit),
        other => anyhow::bail!("corrupted tool selection_mode: {other}"),
    }
}

fn env_review_agents() -> Vec<String> {
    std::env::var("EA_REVIEW_TOOL_AGENTS")
        .ok()
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

impl ToolProfileStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        let mut conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(include_str!("tool_profiles.sql"))?;
        let seeded_ba: bool = tx
            .query_row(
                "SELECT 1 FROM tool_env_migrations WHERE migration_key='seed_builtin_ba_req_analyst_v1'",
                [],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !seeded_ba {
            if let Some(tpl) = builtin_for_job("ba") {
                let now = now_ms();
                let allowed_json = serde_json::to_string(&tpl.allowed_tools)?;
                tx.execute(
                    "INSERT OR IGNORE INTO agent_tool_bindings
                     (agent_id, department_id, job_code, profile_id, profile_version,
                      selection_mode, allowed_tools_json, denied_tools_json, revision,
                      updated_by, change_reason, updated_at_ms)
                     VALUES('agt_team_req_analyst', NULL, 'ba', 'builtin_ba', 1,
                            'explicit', ?1, '[]', 1,
                            'system', 'Built-in read-only Requirements & Impact Analyst tool binding', ?2)",
                    params![allowed_json, now],
                )?;
            }
            tx.execute(
                "INSERT INTO tool_env_migrations(migration_key, raw_value, applied_by, migrated_agents_json, applied_at_ms)
                 VALUES('seed_builtin_ba_req_analyst_v1', 'builtin_ba', 'system', '[\"agt_team_req_analyst\"]', ?1)",
                params![now_ms()],
            )?;
        }
        tx.commit()?;
        Ok(Self(Mutex::new(conn)))
    }

    pub fn latest_department_profile(
        &self,
        department_id: &str,
        job_code: &str,
    ) -> anyhow::Result<Option<ToolProfileRevision>> {
        let conn = self.0.lock();
        let mut stmt = conn.prepare(
            "SELECT profile_id, version, department_id, job_code, name, parent_revision,
                    selection_mode, allowed_tools_json, denied_tools_json, updated_by, change_reason, created_at_ms
             FROM tool_profile_revisions
             WHERE department_id=?1 AND job_code=?2
             ORDER BY version DESC
             LIMIT 1",
        )?;
        stmt.query_row(params![department_id, job_code], |r| {
            let mode_str: String = r.get(6)?;
            let allowed_json: String = r.get(7)?;
            let denied_json: String = r.get(8)?;
            Ok((
                ToolProfileRevision {
                    profile_id: r.get(0)?,
                    version: r.get(1)?,
                    department_id: r.get(2)?,
                    job_code: r.get(3)?,
                    name: r.get(4)?,
                    parent_revision: r.get(5)?,
                    selection_mode: ToolSelectionMode::Inherit,
                    allowed_tools: Vec::new(),
                    denied_tools: Vec::new(),
                    updated_by: r.get(9)?,
                    change_reason: r.get(10)?,
                    created_at_ms: r.get(11)?,
                },
                mode_str,
                allowed_json,
                denied_json,
            ))
        })
        .optional()?
        .map(|(mut rev, mode_str, allowed_json, denied_json)| {
            rev.selection_mode = str_to_mode(&mode_str)?;
            rev.allowed_tools = serde_json::from_str(&allowed_json)?;
            rev.denied_tools = serde_json::from_str(&denied_json)?;
            Ok(rev)
        })
        .transpose()
    }

    pub fn get_department_profile_version(
        &self,
        department_id: &str,
        job_code: &str,
        version: i64,
    ) -> anyhow::Result<Option<ToolProfileRevision>> {
        let conn = self.0.lock();
        let mut stmt = conn.prepare(
            "SELECT profile_id, version, department_id, job_code, name, parent_revision,
                    selection_mode, allowed_tools_json, denied_tools_json, updated_by, change_reason, created_at_ms
             FROM tool_profile_revisions
             WHERE department_id=?1 AND job_code=?2 AND version=?3
             LIMIT 1",
        )?;
        stmt.query_row(params![department_id, job_code, version], |r| {
            let mode_str: String = r.get(6)?;
            let allowed_json: String = r.get(7)?;
            let denied_json: String = r.get(8)?;
            Ok((
                ToolProfileRevision {
                    profile_id: r.get(0)?,
                    version: r.get(1)?,
                    department_id: r.get(2)?,
                    job_code: r.get(3)?,
                    name: r.get(4)?,
                    parent_revision: r.get(5)?,
                    selection_mode: ToolSelectionMode::Inherit,
                    allowed_tools: Vec::new(),
                    denied_tools: Vec::new(),
                    updated_by: r.get(9)?,
                    change_reason: r.get(10)?,
                    created_at_ms: r.get(11)?,
                },
                mode_str,
                allowed_json,
                denied_json,
            ))
        })
        .optional()?
        .map(|(mut rev, mode_str, allowed_json, denied_json)| {
            rev.selection_mode = str_to_mode(&mode_str)?;
            rev.allowed_tools = serde_json::from_str(&allowed_json)?;
            rev.denied_tools = serde_json::from_str(&denied_json)?;
            Ok(rev)
        })
        .transpose()
    }

    pub fn list_department_profiles(
        &self,
        department_id: &str,
    ) -> anyhow::Result<Vec<ToolProfileRevision>> {
        let conn = self.0.lock();
        let mut stmt = conn.prepare(
            "SELECT r.profile_id, r.version, r.department_id, r.job_code, r.name, r.parent_revision,
                    r.selection_mode, r.allowed_tools_json, r.denied_tools_json, r.updated_by, r.change_reason, r.created_at_ms
             FROM tool_profile_revisions r
             INNER JOIN (
                 SELECT job_code, MAX(version) AS max_ver
                 FROM tool_profile_revisions
                 WHERE department_id=?1
                 GROUP BY job_code
             ) latest ON latest.job_code = r.job_code AND latest.max_ver = r.version
             WHERE r.department_id=?1
             ORDER BY r.job_code ASC",
        )?;
        let rows = stmt
            .query_map([department_id], |r| {
                let mode_str: String = r.get(6)?;
                let allowed_json: String = r.get(7)?;
                let denied_json: String = r.get(8)?;
                Ok((
                    ToolProfileRevision {
                        profile_id: r.get(0)?,
                        version: r.get(1)?,
                        department_id: r.get(2)?,
                        job_code: r.get(3)?,
                        name: r.get(4)?,
                        parent_revision: r.get(5)?,
                        selection_mode: ToolSelectionMode::Inherit,
                        allowed_tools: Vec::new(),
                        denied_tools: Vec::new(),
                        updated_by: r.get(9)?,
                        change_reason: r.get(10)?,
                        created_at_ms: r.get(11)?,
                    },
                    mode_str,
                    allowed_json,
                    denied_json,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (mut rev, mode_str, allowed_json, denied_json) in rows {
            rev.selection_mode = str_to_mode(&mode_str)?;
            rev.allowed_tools = serde_json::from_str(&allowed_json)?;
            rev.denied_tools = serde_json::from_str(&denied_json)?;
            out.push(rev);
        }
        Ok(out)
    }

    pub fn save_department_profile(
        &self,
        department_id: &str,
        actor_id: &str,
        req: &SaveDepartmentProfileRequest,
    ) -> Result<(ToolProfileRevision, i64), (StatusCode, String)> {
        let job_code = req.job_code.trim().to_string();
        if job_code.is_empty() || job_code.len() > 64 {
            return Err((StatusCode::BAD_REQUEST, "Invalid job_code".into()));
        }
        let target_rollback = req
            .rollback_to_version
            .map(|ver| {
                self.get_department_profile_version(department_id, &job_code, ver)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
                    .ok_or_else(|| {
                        (
                            StatusCode::NOT_FOUND,
                            format!("Profile version {ver} not found for job `{job_code}`"),
                        )
                    })
            })
            .transpose()?;

        let (mode, allowed, denied, name, parent_override) = if let Some(ref hist) = target_rollback {
            (
                hist.selection_mode,
                hist.allowed_tools.clone(),
                hist.denied_tools.clone(),
                req.name.clone().unwrap_or_else(|| hist.name.clone()),
                Some(hist.version),
            )
        } else {
            validate_tool_ids(&req.allowed_tools, &req.denied_tools)?;
            let allowed = canonical_dedup(&req.allowed_tools);
            let denied = canonical_dedup(&req.denied_tools);
            (
                req.selection_mode,
                allowed,
                denied,
                req.name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&job_code)
                    .to_string(),
                None,
            )
        };

        let mut conn = self.0.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        let existing: Option<(String, i64)> = tx
            .query_row(
                "SELECT profile_id, version FROM tool_profile_revisions
                 WHERE department_id=?1 AND job_code=?2
                 ORDER BY version DESC LIMIT 1",
                params![department_id, job_code],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        let current_ver = existing.as_ref().map(|(_, v)| *v).unwrap_or(0);
        if let Some(expected) = req.expected_revision
            && expected != current_ver
        {
            return Err((
                StatusCode::CONFLICT,
                format!("tool_profile_revision_conflict: expected {expected}, latest is {current_ver}"),
            ));
        }

        let profile_id = existing
            .map(|(pid, _)| pid)
            .unwrap_or_else(|| format!("prof_{}", Uuid::new_v4().simple()));
        let new_ver = current_ver + 1;
        let parent_revision = parent_override.or((current_ver > 0).then_some(current_ver));
        let now = now_ms();
        let allowed_json = serde_json::to_string(&allowed)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let denied_json = serde_json::to_string(&denied)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        tx.execute(
            "INSERT INTO tool_profile_revisions
             (profile_id, version, department_id, job_code, name, parent_revision,
              selection_mode, allowed_tools_json, denied_tools_json, updated_by, change_reason, created_at_ms)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                profile_id,
                new_ver,
                department_id,
                job_code,
                name,
                parent_revision,
                mode_to_str(mode),
                allowed_json,
                denied_json,
                actor_id,
                req.change_reason.trim(),
                now,
            ],
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        tx.execute(
            "INSERT INTO tool_policy_audit
             (audit_id, target_kind, target_id, department_id, actor_id, action, previous_revision, new_revision, reason, payload_json, created_at_ms)
             VALUES(?1, 'department_profile', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                format!("aud_{}", Uuid::new_v4().simple()),
                format!("{department_id}:{job_code}"),
                department_id,
                actor_id,
                if target_rollback.is_some() { "rollback" } else { "publish" },
                (current_ver > 0).then_some(current_ver),
                new_ver,
                req.change_reason.trim(),
                allowed_json,
                now,
            ],
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        tx.commit()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        Ok((
            ToolProfileRevision {
                profile_id,
                department_id: Some(department_id.to_string()),
                job_code,
                name,
                version: new_ver,
                parent_revision,
                selection_mode: mode,
                allowed_tools: allowed,
                denied_tools: denied,
                updated_by: actor_id.to_string(),
                change_reason: req.change_reason.trim().to_string(),
                created_at_ms: now,
            },
            current_ver,
        ))
    }

    pub fn get_agent_binding(&self, agent_id: &str) -> anyhow::Result<Option<ToolBinding>> {
        let conn = self.0.lock();
        let mut stmt = conn.prepare(
            "SELECT agent_id, department_id, job_code, profile_id, profile_version,
                    selection_mode, allowed_tools_json, denied_tools_json, revision,
                    updated_by, change_reason, updated_at_ms
             FROM agent_tool_bindings WHERE agent_id=?1",
        )?;
        stmt.query_row([agent_id], |r| {
            let mode_str: String = r.get(5)?;
            let allowed_json: String = r.get(6)?;
            let denied_json: String = r.get(7)?;
            Ok((
                ToolBinding {
                    agent_id: r.get(0)?,
                    department_id: r.get(1)?,
                    job_code: r.get(2)?,
                    profile_id: r.get(3)?,
                    profile_version: r.get(4)?,
                    selection_mode: ToolSelectionMode::Inherit,
                    allowed_tools: Vec::new(),
                    denied_tools: Vec::new(),
                    revision: r.get(8)?,
                    updated_by: r.get(9)?,
                    change_reason: r.get(10)?,
                    updated_at_ms: r.get(11)?,
                },
                mode_str,
                allowed_json,
                denied_json,
            ))
        })
        .optional()?
        .map(|(mut binding, mode_str, allowed_json, denied_json)| {
            binding.selection_mode = str_to_mode(&mode_str)?;
            binding.allowed_tools = serde_json::from_str(&allowed_json)?;
            binding.denied_tools = serde_json::from_str(&denied_json)?;
            Ok(binding)
        })
        .transpose()
    }

    pub fn upsert_agent_binding(
        &self,
        agent_id: &str,
        department_id: Option<&str>,
        job_code: Option<&str>,
        actor_id: &str,
        req: &SaveAgentToolBindingRequest,
    ) -> Result<(ToolBinding, i64), (StatusCode, String)> {
        validate_tool_ids(&req.allowed_tools, &req.denied_tools)?;
        let allowed = canonical_dedup(&req.allowed_tools);
        let denied = canonical_dedup(&req.denied_tools);

        let mut conn = self.0.lock();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        let current_rev: i64 = tx
            .query_row(
                "SELECT revision FROM agent_tool_bindings WHERE agent_id=?1",
                [agent_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .unwrap_or(0);

        if let Some(expected) = req.expected_revision
            && expected != current_rev
        {
            return Err((
                StatusCode::CONFLICT,
                format!("agent_tool_binding_conflict: expected {expected}, latest is {current_rev}"),
            ));
        }

        let new_rev = current_rev + 1;
        let now = now_ms();
        let allowed_json = serde_json::to_string(&allowed)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let denied_json = serde_json::to_string(&denied)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let eff_dept = req.department_id.as_deref().or(department_id);
        let eff_job = req.job_code.as_deref().or(job_code);

        let profile_ver = if let (Some(d), Some(j)) = (eff_dept, eff_job) {
            tx.query_row(
                "SELECT version FROM tool_profile_revisions WHERE department_id=?1 AND job_code=?2 ORDER BY version DESC LIMIT 1",
                params![d, j],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .unwrap_or(1)
        } else {
            1
        };

        tx.execute(
            "INSERT INTO agent_tool_bindings
             (agent_id, department_id, job_code, profile_id, profile_version,
              selection_mode, allowed_tools_json, denied_tools_json, revision,
              updated_by, change_reason, updated_at_ms)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(agent_id) DO UPDATE SET
              department_id=excluded.department_id,
              job_code=excluded.job_code,
              profile_id=excluded.profile_id,
              profile_version=excluded.profile_version,
              selection_mode=excluded.selection_mode,
              allowed_tools_json=excluded.allowed_tools_json,
              denied_tools_json=excluded.denied_tools_json,
              revision=excluded.revision,
              updated_by=excluded.updated_by,
              change_reason=excluded.change_reason,
              updated_at_ms=excluded.updated_at_ms",
            params![
                agent_id,
                eff_dept,
                eff_job,
                req.profile_id,
                profile_ver,
                mode_to_str(req.selection_mode),
                allowed_json,
                denied_json,
                new_rev,
                actor_id,
                req.change_reason.trim(),
                now,
            ],
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        tx.execute(
            "INSERT INTO tool_policy_audit
             (audit_id, target_kind, target_id, department_id, actor_id, action, previous_revision, new_revision, reason, payload_json, created_at_ms)
             VALUES(?1, 'agent_binding', ?2, ?3, ?4, 'save', ?5, ?6, ?7, ?8, ?9)",
            params![
                format!("aud_{}", Uuid::new_v4().simple()),
                agent_id,
                eff_dept,
                actor_id,
                (current_rev > 0).then_some(current_rev),
                new_rev,
                req.change_reason.trim(),
                allowed_json,
                now,
            ],
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        tx.commit()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        Ok((
            ToolBinding {
                agent_id: agent_id.to_string(),
                department_id: eff_dept.map(str::to_string),
                job_code: eff_job.map(str::to_string),
                profile_id: req.profile_id.clone(),
                profile_version: profile_ver,
                selection_mode: req.selection_mode,
                allowed_tools: allowed,
                denied_tools: denied,
                revision: new_rev,
                updated_by: actor_id.to_string(),
                change_reason: req.change_reason.trim().to_string(),
                updated_at_ms: now,
            },
            current_rev,
        ))
    }

    pub fn last_env_migration_ms(&self) -> Option<i64> {
        self.0
            .lock()
            .query_row(
                "SELECT applied_at_ms FROM tool_env_migrations WHERE migration_key='EA_REVIEW_TOOL_AGENTS'",
                [],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn apply_env_migration(
        &self,
        actor_id: &str,
        req: &EnvMigrationApplyRequest,
    ) -> Result<ToolEnvMigrationPreview, (StatusCode, String)> {
        let env_ids = env_review_agents();
        let review_tools = vec![
            "read_file".to_string(),
            "list_dir".to_string(),
            "search_files".to_string(),
        ];
        let mut entries = Vec::with_capacity(env_ids.len());
        let mut migrated_ids = Vec::new();

        for aid in &env_ids {
            let existing = self
                .get_agent_binding(aid)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            if let Some(ref b) = existing
                && !req.overwrite_conflicts
            {
                entries.push(ToolEnvMigrationEntry {
                    agent_id: aid.clone(),
                    existing_binding_revision: Some(b.revision),
                    status: "conflict_skipped".to_string(),
                });
                continue;
            }
            let bind_req = SaveAgentToolBindingRequest {
                department_id: existing.as_ref().and_then(|b| b.department_id.clone()),
                job_code: Some("review".to_string()),
                profile_id: Some("builtin_review".to_string()),
                expected_revision: existing.as_ref().map(|b| b.revision),
                selection_mode: ToolSelectionMode::Explicit,
                allowed_tools: review_tools.clone(),
                denied_tools: Vec::new(),
                change_reason: if req.change_reason.trim().is_empty() {
                    "Migrated from EA_REVIEW_TOOL_AGENTS".to_string()
                } else {
                    req.change_reason.trim().to_string()
                },
            };
            let (saved, _) = self.upsert_agent_binding(aid, None, Some("review"), actor_id, &bind_req)?;
            migrated_ids.push(aid.clone());
            entries.push(ToolEnvMigrationEntry {
                agent_id: aid.clone(),
                existing_binding_revision: Some(saved.revision),
                status: "migrated".to_string(),
            });
        }

        let now = now_ms();
        let raw_value = env_ids.join(",");
        let conn = self.0.lock();
        let _ = conn.execute(
            "INSERT INTO tool_env_migrations(migration_key, raw_value, applied_by, migrated_agents_json, applied_at_ms)
             VALUES('EA_REVIEW_TOOL_AGENTS', ?1, ?2, ?3, ?4)
             ON CONFLICT(migration_key) DO UPDATE SET
               raw_value=excluded.raw_value,
               applied_by=excluded.applied_by,
               migrated_agents_json=excluded.migrated_agents_json,
               applied_at_ms=excluded.applied_at_ms",
            params![
                raw_value,
                actor_id,
                serde_json::to_string(&migrated_ids).unwrap_or_else(|_| "[]".to_string()),
                now,
            ],
        );

        Ok(ToolEnvMigrationPreview {
            env_var_set: !env_ids.is_empty(),
            raw_value,
            entries,
            applied_at_ms: Some(now),
        })
    }
}

pub(crate) fn compute_dependency_warnings(
    selected: &[String],
    skill_names: &[String],
    skills: &[ea_protocol::SkillRecord],
) -> Vec<ToolDependencyWarning> {
    let selected_set: HashSet<&str> = selected.iter().map(|s| s.as_str()).collect();
    let mut warnings = Vec::new();

    if selected_set.contains("use_tool") && !selected_set.contains("search_tool") {
        warnings.push(ToolDependencyWarning {
            code: "missing_paired_tool".to_string(),
            message_key: "toolsPolicy.warnMissingSearchTool".to_string(),
            missing_tools: vec!["search_tool".to_string()],
            affected_skills: Vec::new(),
            suggested_add_tool: Some("search_tool".to_string()),
        });
    }
    if (selected_set.contains("pty_send_input")
        || selected_set.contains("pty_snapshot")
        || selected_set.contains("pty_kill"))
        && !selected_set.contains("pty_exec_or_open")
    {
        warnings.push(ToolDependencyWarning {
            code: "missing_paired_tool".to_string(),
            message_key: "toolsPolicy.warnMissingPtyOpen".to_string(),
            missing_tools: vec!["pty_exec_or_open".to_string()],
            affected_skills: Vec::new(),
            suggested_add_tool: Some("pty_exec_or_open".to_string()),
        });
    }
    if selected_set.contains("run_shell")
        && !selected_set.contains("edit_file")
        && !selected_set.contains("apply_patch")
    {
        warnings.push(ToolDependencyWarning {
            code: "shell_with_edits_disabled".to_string(),
            message_key: "toolsPolicy.warnShellCannotPromiseReadOnly".to_string(),
            missing_tools: Vec::new(),
            affected_skills: Vec::new(),
            suggested_add_tool: None,
        });
    }

    let mut missing_by_tool: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for s_name in skill_names {
        if let Some(skill) = skills.iter().find(|sk| sk.name == *s_name && !sk.revoked) {
            for req in &skill.required_tools {
                if !selected_set.contains(req.as_str()) {
                    missing_by_tool
                        .entry(req.clone())
                        .or_default()
                        .push(skill.name.clone());
                }
            }
        }
    }
    for (req_tool, affected) in missing_by_tool {
        warnings.push(ToolDependencyWarning {
            code: "missing_skill_tool".to_string(),
            message_key: "toolsPolicy.warnMissingSkillTool".to_string(),
            missing_tools: vec![req_tool.clone()],
            affected_skills: affected,
            suggested_add_tool: Some(req_tool),
        });
    }

    warnings
}

fn builtin_for_job(job_code: &str) -> Option<ToolProfileRevision> {
    let lower = job_code.trim().to_ascii_lowercase();
    builtin_tool_profile_templates()
        .into_iter()
        .find(|t| t.job_code == lower)
}

fn resolve_profile_ceiling(
    state: &GatewayState,
    department_id: Option<&str>,
    job_code: Option<&str>,
) -> anyhow::Result<Option<(Vec<String>, i64, String, String)>> {
    if let (Some(dept), Some(job)) = (department_id, job_code)
        && let Some(prof) = state.tool_profiles.latest_department_profile(dept, job)?
    {
        let denied: HashSet<&str> = prof.denied_tools.iter().map(|s| s.as_str()).collect();
        let allowed: Vec<String> = prof
            .allowed_tools
            .iter()
            .filter(|id| !denied.contains(id.as_str()))
            .cloned()
            .collect();
        return Ok(Some((
            allowed,
            prof.version,
            format!("department_profile:{dept}:{job}:v{}", prof.version),
            prof.profile_id,
        )));
    }
    if let Some(job) = job_code
        && let Some(tpl) = builtin_for_job(job)
    {
        return Ok(Some((
            tpl.allowed_tools,
            tpl.version,
            format!("builtin_template:{}", tpl.job_code),
            tpl.profile_id,
        )));
    }
    Ok(None)
}

/// Computes the exact live allowed tool IDs for an agent (`None` = unrestricted legacy full set).
/// If persisted policy JSON is corrupted, fails closed (`Some(vec![])`) rather than falling back to all tools.
pub fn resolve_live_allowed_tools(
    state: &GatewayState,
    agent_id: Option<&str>,
    department_id: Option<&str>,
    job_code: Option<&str>,
) -> (Option<Vec<String>>, i64, String) {
    let Some(aid) = agent_id else {
        return (None, 0, "legacy_full".to_string());
    };
    let eff_dept = department_id
        .map(str::to_string)
        .or_else(|| state.departments.department_of(aid).ok().flatten());
    let eff_job = job_code
        .map(str::to_string)
        .or_else(|| state.departments.job_code_of(aid).ok().flatten());

    let binding_res = state.tool_profiles.get_agent_binding(aid);
    let ceiling_res = resolve_profile_ceiling(state, eff_dept.as_deref(), eff_job.as_deref());

    let (Ok(binding_opt), Ok(ceiling_opt)) = (binding_res, ceiling_res) else {
        // Fail closed on corrupted policy storage.
        return (Some(Vec::new()), -1, "policy_error_closed".to_string());
    };

    // Priority: migrated DB binding > department/job profile > EA_REVIEW_TOOL_AGENTS > legacy full
    if let Some(binding) = binding_opt {
        let base_ids = match binding.selection_mode {
            ToolSelectionMode::Explicit => {
                if let Some((ref ceiling_ids, _, _, _)) = ceiling_opt {
                    let cset: HashSet<&str> = ceiling_ids.iter().map(|s| s.as_str()).collect();
                    binding
                        .allowed_tools
                        .iter()
                        .filter(|id| cset.contains(id.as_str()))
                        .cloned()
                        .collect()
                } else {
                    binding.allowed_tools.clone()
                }
            }
            ToolSelectionMode::Inherit => ceiling_opt
                .as_ref()
                .map(|(ids, _, _, _)| ids.clone())
                .unwrap_or_else(|| {
                    tool_catalog().into_iter().map(|e| e.id).collect()
                }),
        };
        let denied: HashSet<&str> = binding.denied_tools.iter().map(|s| s.as_str()).collect();
        let filtered = canonical_dedup(
            &base_ids
                .into_iter()
                .filter(|id| !denied.contains(id.as_str()))
                .collect::<Vec<_>>(),
        );
        let tpl = if let Some((_, pv, _, _)) = &ceiling_opt {
            format!("binding-v{}-prof-v{pv}", binding.revision)
        } else {
            format!("binding-v{}", binding.revision)
        };
        return (Some(filtered), binding.revision, tpl);
    }

    if let Some((ceiling_ids, pv, src, _)) = ceiling_opt {
        return (Some(canonical_dedup(&ceiling_ids)), pv, src);
    }

    if env_review_agents().iter().any(|id| id == aid) {
        return (
            Some(vec![
                "read_file".to_string(),
                "list_dir".to_string(),
                "search_files".to_string(),
            ]),
            0,
            "env_review_v1".to_string(),
        );
    }

    (None, 0, "legacy_full".to_string())
}

pub(crate) fn resolve_session_tool_config(
    state: &GatewayState,
    agent_id: Option<&str>,
    department_id: Option<&str>,
    meta_override: Option<&SessionMeta>,
) -> ResolvedSessionTools {
    if let Some(meta) = meta_override
        && meta.pinned_tool_ids.is_some()
    {
        return ResolvedSessionTools {
            pinned_tool_ids: meta.pinned_tool_ids.clone(),
            template_version: meta.tool_template_version.clone(),
            system_prompt_variant: meta
                .pinned_tool_ids
                .as_ref()
                .map(|_| "scoped_v1".to_string()),
            policy_revision: meta.tool_policy_revision.unwrap_or(0),
        };
    }

    let (ids_opt, rev, tpl) = resolve_live_allowed_tools(state, agent_id, department_id, None);
    let system_prompt_variant = ids_opt.as_ref().map(|_| "scoped_v1".to_string());
    ResolvedSessionTools {
        pinned_tool_ids: ids_opt,
        template_version: Some(tpl),
        system_prompt_variant,
        policy_revision: rev,
    }
}

/// Builds a live authorization check evaluated on every tool call (`tools/mod.rs` & `mcp_tools.rs`).
pub(crate) fn build_session_tool_authz(
    state: Arc<GatewayState>,
    session_id: String,
    agent_id: Option<String>,
    department_id: Option<String>,
    caller_id: Option<String>,
) -> ToolAuthzFn {
    Arc::new(move |tool_name: &str, args: &Value| {
        let Some(meta) = state
            .sessions
            .get(&session_id)
            .map(|h| h.meta.lock().clone())
            .or_else(|| state.session_store.get(&session_id).ok().flatten())
        else {
            return Err("session metadata missing".to_string());
        };
        if let Some(ref cid) = caller_id {
            let principal = state.agent_store.resolve_principal(cid);
            if !state.can_read_session(&principal, &meta) {
                return Err("caller session access revoked".to_string());
            }
        }
        if let Some(ref pinned) = meta.pinned_tool_ids
            && !pinned.iter().any(|t| t == tool_name)
        {
            return Err(format!(
                "tool `{tool_name}` is not exposed in this session policy"
            ));
        }
        let (live_opt, _, _) = resolve_live_allowed_tools(
            &state,
            agent_id.as_deref(),
            department_id.as_deref(),
            None,
        );
        if let Some(live) = live_opt
            && !live.iter().any(|t| t == tool_name)
        {
            return Err(format!(
                "tool `{tool_name}` has been revoked by updated policy (open a new session or restore permission)"
            ));
        }
        if tool_name == "use_tool"
            && let Some(target_mcp) = args.get("tool_name").and_then(|v| v.as_str())
            && target_mcp.trim().is_empty()
        {
            return Err("use_tool requires non-empty MCP tool_name".to_string());
        }
        Ok(())
    })
}

fn check_agent_widening(
    state: &GatewayState,
    department_id: Option<&str>,
    job_code: Option<&str>,
    selection_mode: ToolSelectionMode,
    allowed_tools: &[String],
    denied_tools: &[String],
) -> Result<(), (StatusCode, String)> {
    let ceiling_opt = resolve_profile_ceiling(state, department_id, job_code)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let Some((ceiling_ids, _, src, _)) = ceiling_opt
        && selection_mode == ToolSelectionMode::Explicit
    {
        let ceiling_set: HashSet<&str> = ceiling_ids.iter().map(|s| s.as_str()).collect();
        let denied_set: HashSet<&str> = denied_tools.iter().map(|s| s.as_str()).collect();
        for tool_id in allowed_tools {
            if !denied_set.contains(tool_id.as_str()) && !ceiling_set.contains(tool_id.as_str()) {
                return Err((
                    StatusCode::FORBIDDEN,
                    format!(
                        "Cannot grant tool `{tool_id}`: exceeds ceiling `{src}`"
                    ),
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_create_agent_tool_binding(
    state: &GatewayState,
    department_id: Option<&str>,
    job_code: Option<&str>,
    req: &SaveAgentToolBindingRequest,
) -> Result<(), (StatusCode, String)> {
    validate_tool_ids(&req.allowed_tools, &req.denied_tools)?;
    check_agent_widening(
        state,
        req.department_id.as_deref().or(department_id),
        req.job_code.as_deref().or(job_code),
        req.selection_mode,
        &req.allowed_tools,
        &req.denied_tools,
    )
}

fn build_effective_items(
    state: &GatewayState,
    profile: Option<&AgentProfile>,
    catalog: &[ToolCatalogEntry],
    exposed_set: &HashSet<String>,
    live_set: Option<&HashSet<String>>,
    source: &str,
) -> Vec<EffectiveToolItem> {
    let legacy_no_mcp = state
        .mcp_hub
        .list_statuses()
        .map(|s| s.is_empty())
        .unwrap_or(true);
    let mode_plan = profile.is_some_and(|a| a.default_mode == ea_protocol::AgentMode::Plan);
    catalog
        .iter()
        .map(|entry| {
            let exposed = exposed_set.contains(&entry.id);
            let mut blocked_reason = None;
            let mut callable = exposed;
            if let Some(lset) = live_set
                && !lset.contains(&entry.id)
            {
                callable = false;
                if exposed {
                    blocked_reason = Some("revoked_by_live_policy".to_string());
                } else {
                    blocked_reason = Some("disabled_by_policy".to_string());
                }
            }
            if callable
                && mode_plan
                && matches!(
                    entry.risk,
                    ea_protocol::ToolRiskLevel::WorkspaceWrite | ea_protocol::ToolRiskLevel::ShellExec
                )
            {
                callable = false;
                blocked_reason = Some("blocked_in_plan_mode".to_string());
            }
            if callable
                && matches!(entry.id.as_str(), "search_tool" | "use_tool")
                && legacy_no_mcp
                && profile.is_some_and(|a| a.mcp_server_ids.is_empty())
            {
                blocked_reason = Some("no_mcp_server_connected".to_string());
            }
            EffectiveToolItem {
                tool_id: entry.id.clone(),
                exposed_to_model: exposed,
                callable_now: callable,
                approval_owner: entry.requires_approval_hint.clone(),
                source: if exposed {
                    source.to_string()
                } else {
                    "disabled".to_string()
                },
                blocked_reason,
            }
        })
        .collect()
}

fn active_sessions_for_agent(state: &GatewayState, agent_id: &str) -> usize {
    state
        .sessions
        .iter()
        .filter(|s| s.value().meta.lock().agent_id.as_deref() == Some(agent_id))
        .count()
}

pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/tool-catalog", get(get_tool_catalog))
        .route(
            "/api/departments/{id}/tool-profiles",
            get(list_department_tool_profiles).post(post_department_tool_profile),
        )
        .route("/api/tool-profiles/preview", post(preview_tool_profile))
        .route(
            "/api/tool-profiles/env-migration-preview",
            get(get_env_migration_preview),
        )
        .route(
            "/api/tool-profiles/env-migration-apply",
            post(post_env_migration_apply),
        )
        .route(
            "/api/agents/{id}/tool-binding",
            get(get_agent_tool_binding).put(put_agent_tool_binding),
        )
        .route("/api/sessions/{id}/effective-tools", get(get_session_effective_tools))
}

async fn get_tool_catalog(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<Vec<ToolCatalogEntry>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".into()));
    }
    Ok(Json(tool_catalog()))
}

async fn list_department_tool_profiles(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(dept_id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    let depts = state
        .departments
        .list(&caller, Some(&dept_id))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if depts.is_empty() && !caller.system_role.can_configure_system() {
        return Err((StatusCode::FORBIDDEN, "department access denied".into()));
    }
    let saved = state
        .tool_profiles
        .list_department_profiles(&dept_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!({
        "department_id": dept_id,
        "profiles": saved,
        "builtin_templates": builtin_tool_profile_templates(),
    })))
}

async fn post_department_tool_profile(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(dept_id): AxumPath<String>,
    Json(req): Json<SaveDepartmentProfileRequest>,
) -> Result<Json<SaveDepartmentProfileResponse>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    if !state.departments.is_department_admin(&dept_id, &caller) {
        return Err((
            StatusCode::FORBIDDEN,
            "Department admin or System Admin privileges required".into(),
        ));
    }
    let (profile, prev_rev) = state
        .tool_profiles
        .save_department_profile(&dept_id, &caller.id, &req)?;

    let mut affected = 0usize;
    if let Ok(depts) = state.departments.list(&caller, Some(&dept_id))
        && let Some(dept) = depts.first()
    {
        for binding in &dept.bots {
            if binding.job_code == profile.job_code {
                affected += active_sessions_for_agent(&state, &binding.agent_id);
                state.notify_agent_state_changed(
                    &binding.agent_id,
                    &["toolProfile", "toolBinding", "effectiveTools"],
                );
            }
        }
    }
    state.notify_agent_state_changed("*", &["toolProfile"]);
    Ok(Json(SaveDepartmentProfileResponse {
        profile,
        previous_revision: prev_rev,
        affected_session_count: affected,
    }))
}

async fn get_agent_tool_binding(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    let profile = state
        .agent_store
        .get(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| (StatusCode::NOT_FOUND, "agent not found".into()))?;
    if !caller.system_role.can_configure_system()
        && profile.effective_role_for(&caller).is_none()
        && state
            .departments
            .department_of(&agent_id)
            .ok()
            .flatten()
            .is_none_or(|d| {
                !state
                    .departments
                    .list(&caller, Some(&d))
                    .is_ok_and(|rows| !rows.is_empty())
            })
    {
        return Err((StatusCode::FORBIDDEN, "forbidden".into()));
    }
    let binding = state
        .tool_profiles
        .get_agent_binding(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let dept_id = state.departments.department_of(&agent_id).ok().flatten();
    let job_code = state.departments.job_code_of(&agent_id).ok().flatten();
    let (live_opt, policy_rev, source) = resolve_live_allowed_tools(
        &state,
        Some(&agent_id),
        dept_id.as_deref(),
        job_code.as_deref(),
    );
    let catalog = tool_catalog();
    let resolved_ids: Vec<String> = live_opt
        .clone()
        .unwrap_or_else(|| catalog.iter().map(|c| c.id.clone()).collect());
    let exposed_set: HashSet<String> = resolved_ids.iter().cloned().collect();
    let items = build_effective_items(&state, Some(&profile), &catalog, &exposed_set, None, &source);
    let ceiling_ids = resolve_profile_ceiling(&state, dept_id.as_deref(), job_code.as_deref())
        .ok()
        .flatten()
        .map(|(ids, _, _, _)| ids);

    Ok(Json(json!({
        "agent_id": agent_id,
        "department_id": dept_id,
        "job_code": job_code,
        "binding": binding,
        "policy_revision": policy_rev,
        "source": source,
        "ceiling_tools": ceiling_ids,
        "resolved_allowed_tools": resolved_ids,
        "items": items,
    })))
}

async fn put_agent_tool_binding(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
    Json(req): Json<SaveAgentToolBindingRequest>,
) -> Result<Json<SaveAgentToolBindingResponse>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    let profile = state
        .agent_store
        .get(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| (StatusCode::NOT_FOUND, "agent not found".into()))?;
    let dept_id = state.departments.department_of(&agent_id).ok().flatten();
    let job_code = state.departments.job_code_of(&agent_id).ok().flatten();
    let is_agent_mgr = matches!(
        profile.effective_role_for(&caller),
        Some(ea_protocol::BotAccessRole::Owner | ea_protocol::BotAccessRole::Manager)
    );
    let allowed_mgr = if let Some(ref d) = dept_id {
        state.departments.is_department_admin(d, &caller) || is_agent_mgr
    } else {
        is_agent_mgr
    };
    if !allowed_mgr {
        return Err((
            StatusCode::FORBIDDEN,
            "Administrator privileges required to modify tool policy".into(),
        ));
    }
    validate_tool_ids(&req.allowed_tools, &req.denied_tools)?;
    check_agent_widening(
        &state,
        dept_id.as_deref().or(req.department_id.as_deref()),
        job_code.as_deref().or(req.job_code.as_deref()),
        req.selection_mode,
        &req.allowed_tools,
        &req.denied_tools,
    )?;

    let (binding, prev_rev) = state.tool_profiles.upsert_agent_binding(
        &agent_id,
        dept_id.as_deref(),
        job_code.as_deref(),
        &caller.id,
        &req,
    )?;
    let affected = active_sessions_for_agent(&state, &agent_id);
    state.notify_agent_state_changed(&agent_id, &["toolBinding", "effectiveTools"]);

    Ok(Json(SaveAgentToolBindingResponse {
        binding,
        previous_revision: prev_rev,
        affected_session_count: affected,
        effective_timing_note_key: "toolsPolicy.effectiveNextSessionAndTightenImmediate".to_string(),
    }))
}

fn serialize_openai_tools_wire(defs: &[ea_llm::ToolDefinition]) -> Vec<u8> {
    let wrapped: Vec<Value> = defs
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters,
                }
            })
        })
        .collect();
    serde_json::to_vec(&wrapped).unwrap_or_default()
}

async fn preview_tool_profile(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<ToolProfilePreviewRequest>,
) -> Result<Json<ToolProfilePreviewResponse>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    validate_tool_ids(&req.allowed_tools, &req.denied_tools)?;

    let agent_profile = match req.agent_id.as_deref() {
        Some(aid) => state
            .agent_store
            .get(aid)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?,
        None => None,
    };
    let eff_dept = req.department_id.clone().or_else(|| {
        req.agent_id
            .as_deref()
            .and_then(|aid| state.departments.department_of(aid).ok().flatten())
    });
    if let Some(ref d) = eff_dept
        && !caller.system_role.can_configure_system()
        && !state
            .departments
            .list(&caller, Some(d))
            .is_ok_and(|rows| !rows.is_empty())
    {
        return Err((StatusCode::FORBIDDEN, "department access denied".into()));
    }
    let eff_job = req.job_code.clone().or_else(|| {
        req.agent_id
            .as_deref()
            .and_then(|aid| state.departments.job_code_of(aid).ok().flatten())
    });

    let catalog = tool_catalog();
    let (provider_kind, model) = {
        let config = state.config.read();
        (config.provider.kind, config.provider.model.clone())
    };

    // Current baseline
    let (current_opt, _, current_src) = resolve_live_allowed_tools(
        &state,
        req.agent_id.as_deref(),
        eff_dept.as_deref(),
        eff_job.as_deref(),
    );
    let current_defs = match current_opt.as_deref() {
        Some(ids) => select_tool_definitions(Some(ids)),
        None => ea_core::context::static_tool_definitions(),
    };
    let current_prompt = if current_opt.is_some() {
        system_prompt_for_tools(&current_defs, "scoped_v1")
    } else {
        STATIC_SYSTEM_PROMPT.to_string()
    };
    let current_tools_json = serialize_openai_tools_wire(&current_defs);
    let current_schema_bytes = current_tools_json.len();
    let current_tools_tokens = estimate_text_tokens(&String::from_utf8_lossy(&current_tools_json));
    let current_prompt_tokens = estimate_text_tokens(&current_prompt);
    let current_estimated_tokens = current_tools_tokens + current_prompt_tokens;

    // Proposed resolved set
    let ceiling_opt = resolve_profile_ceiling(&state, eff_dept.as_deref(), eff_job.as_deref())
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let base_ids: Vec<String> = match req.selection_mode {
        ToolSelectionMode::Explicit => {
            if let Some((ref ceiling_ids, _, _, _)) = ceiling_opt {
                let cset: HashSet<&str> = ceiling_ids.iter().map(|s| s.as_str()).collect();
                req.allowed_tools
                    .iter()
                    .filter(|id| cset.contains(id.as_str()))
                    .cloned()
                    .collect()
            } else {
                req.allowed_tools.clone()
            }
        }
        ToolSelectionMode::Inherit => ceiling_opt
            .as_ref()
            .map(|(ids, _, _, _)| ids.clone())
            .unwrap_or_else(|| catalog.iter().map(|e| e.id.clone()).collect()),
    };
    let denied_set: HashSet<&str> = req.denied_tools.iter().map(|s| s.as_str()).collect();
    let proposed_ids = canonical_dedup(
        &base_ids
            .into_iter()
            .filter(|id| !denied_set.contains(id.as_str()))
            .collect::<Vec<_>>(),
    );
    let proposed_defs = select_tool_definitions(Some(&proposed_ids));
    let proposed_prompt = system_prompt_for_tools(&proposed_defs, "scoped_v1");
    let proposed_tools_json = serialize_openai_tools_wire(&proposed_defs);
    let proposed_schema_bytes = proposed_tools_json.len();
    let proposed_tools_tokens = estimate_text_tokens(&String::from_utf8_lossy(&proposed_tools_json));
    let proposed_prompt_tokens = estimate_text_tokens(&proposed_prompt);

    let skills = SkillRegistry::list_skills(&state.data_dir, None);
    let active_skills: Vec<String> = if !req.skill_names.is_empty() {
        req.skill_names.clone()
    } else if let Some(ref p) = agent_profile {
        p.skill_names.clone()
    } else {
        Vec::new()
    };
    let skills_block = SkillRegistry::format_catalog_block_scoped(
        &state.data_dir,
        &state.data_dir,
        Some(&active_skills),
        eff_job.as_deref(),
    )
    .unwrap_or_default();
    let skills_tokens = estimate_text_tokens(&skills_block);
    let proposed_estimated_tokens = proposed_tools_tokens + proposed_prompt_tokens + skills_tokens;
    let schema_hash =
        compute_tool_schema_hash(&model, "scoped_v1", &proposed_defs, &proposed_prompt);
    let warnings = compute_dependency_warnings(&proposed_ids, &active_skills, &skills);
    let exposed_set: HashSet<String> = proposed_ids.iter().cloned().collect();
    let items = build_effective_items(
        &state,
        agent_profile.as_ref(),
        &catalog,
        &exposed_set,
        None,
        &current_src,
    );
    let affected = req
        .agent_id
        .as_deref()
        .map(|aid| active_sessions_for_agent(&state, aid))
        .unwrap_or(0);

    Ok(Json(ToolProfilePreviewResponse {
        provider_kind,
        model,
        template_version: "scoped_v1".to_string(),
        schema_hash,
        current_tool_count: current_defs.len(),
        proposed_tool_count: proposed_defs.len(),
        current_schema_bytes,
        proposed_schema_bytes,
        delta_schema_bytes: proposed_schema_bytes as i64 - current_schema_bytes as i64,
        current_estimated_tokens,
        proposed_estimated_tokens,
        delta_estimated_tokens: proposed_estimated_tokens as i64 - current_estimated_tokens as i64,
        breakdown: ToolPromptBreakdown {
            tool_definitions_tokens: proposed_tools_tokens,
            static_prompt_tokens: proposed_prompt_tokens,
            skills_prompt_tokens: skills_tokens,
            history_tokens: 0,
            token_estimator: "cl100k_estimate".to_string(),
        },
        resolved_allowed_tools: proposed_ids,
        items,
        warnings,
        affected_session_count: affected,
        effective_timing_note_key: "toolsPolicy.effectiveNextSessionAndTightenImmediate".to_string(),
    }))
}

async fn get_session_effective_tools(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(session_id): AxumPath<String>,
) -> Result<Json<EffectiveTools>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    let meta = state
        .sessions
        .get(&session_id)
        .map(|h| h.meta.lock().clone())
        .or_else(|| state.session_store.get(&session_id).ok().flatten())
        .ok_or_else(|| (StatusCode::NOT_FOUND, "session not found".into()))?;
    if !state.can_read_session(&caller, &meta) {
        return Err((StatusCode::FORBIDDEN, "access denied to session".into()));
    }

    let catalog = tool_catalog();
    let pinned_tools: Vec<String> = meta
        .pinned_tool_ids
        .clone()
        .unwrap_or_else(|| {
            if matches!(meta.tool_template_version.as_deref(), Some("full-v1" | "legacy_full")) {
                select_tool_definitions(None).into_iter().map(|d| d.name).collect()
            } else if matches!(meta.tool_template_version.as_deref(), Some("full-v2")) {
                ea_core::context::full_v2_tool_definitions()
                    .into_iter()
                    .map(|d| d.name)
                    .collect()
            } else {
                catalog.iter().map(|c| c.id.clone()).collect()
            }
        });
    let (live_opt, live_rev, source) = resolve_live_allowed_tools(
        &state,
        meta.agent_id.as_deref(),
        meta.department_id.as_deref(),
        None,
    );
    let mut live_allowed_tools: Vec<String> = live_opt
        .clone()
        .unwrap_or_else(|| catalog.iter().map(|c| c.id.clone()).collect());
    if pinned_tools.iter().any(|t|ea_core::context::requires_explicit_capability(t)) {
        live_allowed_tools.extend(crate::desktop_tools::projected(&state,&meta,true)
            .into_iter().filter(|t|pinned_tools.contains(t)));
    }
    let live_set: HashSet<String> = live_allowed_tools.iter().cloned().collect();
    let pinned_set: HashSet<String> = pinned_tools.iter().cloned().collect();
    let revoked_since_session_start: Vec<String> = pinned_tools
        .iter()
        .filter(|id| !live_set.contains(id.as_str()))
        .cloned()
        .collect();
    let profile = meta
        .agent_id
        .as_deref()
        .and_then(|aid| state.agent_store.get(aid).ok().flatten());
    let items = build_effective_items(
        &state,
        profile.as_ref(),
        &catalog,
        &pinned_set,
        Some(&live_set),
        &source,
    );

    Ok(Json(EffectiveTools {
        session_id,
        agent_id: meta.agent_id,
        template_version: meta
            .tool_template_version
            .unwrap_or_else(|| "full-v1".to_string()),
        schema_hash: meta.tool_schema_hash.unwrap_or_default(),
        policy_revision: meta.tool_policy_revision.unwrap_or(0),
        live_policy_revision: live_rev,
        pinned_tools,
        live_allowed_tools,
        revoked_since_session_start,
        items,
    }))
}

async fn get_env_migration_preview(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<ToolEnvMigrationPreview>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required".into(),
        ));
    }
    let env_ids = env_review_agents();
    let mut entries = Vec::with_capacity(env_ids.len());
    for aid in &env_ids {
        let existing = state
            .tool_profiles
            .get_agent_binding(aid)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        entries.push(ToolEnvMigrationEntry {
            agent_id: aid.clone(),
            existing_binding_revision: existing.as_ref().map(|b| b.revision),
            status: if existing.is_some() {
                "conflict".to_string()
            } else {
                "ready".to_string()
            },
        });
    }
    Ok(Json(ToolEnvMigrationPreview {
        env_var_set: !env_ids.is_empty(),
        raw_value: env_ids.join(","),
        entries,
        applied_at_ms: state.tool_profiles.last_env_migration_ms(),
    }))
}

async fn post_env_migration_apply(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<EnvMigrationApplyRequest>,
) -> Result<Json<ToolEnvMigrationPreview>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required".into(),
        ));
    }
    let preview = state.tool_profiles.apply_env_migration(&caller.id, &req)?;
    state.notify_agent_state_changed("*", &["toolBinding", "effectiveTools"]);
    Ok(Json(preview))
}
