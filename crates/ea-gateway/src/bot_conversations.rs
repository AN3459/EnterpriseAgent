//! Durable cross-Bot conversations, persistent inbox deliveries, collaboration
//! policy/budget governance, and immutable versioned `shared/` deliverables.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{
    Json, Router,
    routing::{get, post},
};
use ea_core::bot_router::{
    BotMessageReplyRequest, BotMessageSendRequest, BotMessageSendResult, BotRouterError,
    BotThreadReadRequest, SharedListRequest, SharedPublishRequest, SharedReadRequest,
};
use ea_protocol::{
    AgentKind, BotCollabPolicyView, BotConversationDetailView, BotConversationMemberView,
    BotConversationMessageView, BotConversationView, BotDeliveryReceiptView, BotMessageKind, Event,
    EventMsg, Op, SharedArtifactRef, SharedEntryView, SharedReadResponse, SharedVersionView,
    Submission, SystemRole, now_ms,
};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::GatewayState;
use crate::authz::signed;
use crate::bot_delivery_projection as projection;

const MAX_SHARED_ARTIFACT_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_LEASE_MS: i64 = 120_000;
const MAX_DRAIN_BATCH: usize = 8;

type HttpFailure = (StatusCode, String);

fn http_err(status: StatusCode, msg: impl Into<String>) -> HttpFailure {
    (status, msg.into())
}

fn hidden() -> HttpFailure {
    (StatusCode::NOT_FOUND, "Resource unavailable".to_string())
}

fn secret_patterns() -> &'static Vec<(&'static str, Regex)> {
    static PATTERNS: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        vec![
            (
                "private_key",
                Regex::new(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----").expect("regex"),
            ),
            (
                "github_token",
                Regex::new(
                    r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b|\bgithub_pat_[A-Za-z0-9_]{20,}\b",
                )
                .expect("regex"),
            ),
            (
                "aws_access_key",
                Regex::new(r"\bAKIA[0-9A-Z]{16}\b").expect("regex"),
            ),
            (
                "api_secret_key",
                Regex::new(r"\bsk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{18,}\b").expect("regex"),
            ),
            (
                "slack_token",
                Regex::new(r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b").expect("regex"),
            ),
            (
                "bearer_token",
                Regex::new(r"(?i)\bauthorization\s*:\s*bearer\s+[A-Za-z0-9._-]{16,}")
                    .expect("regex"),
            ),
        ]
    })
}

/// Scans an artifact payload for known plaintext credential or private key patterns.
pub fn scan_artifact_for_secrets(bytes: &[u8]) -> Option<&'static str> {
    let text = std::str::from_utf8(bytes).ok()?;
    for (name, re) in secret_patterns() {
        if re.is_match(text) {
            return Some(*name);
        }
    }
    None
}

/// Validates and normalizes a logical artifact path under the virtual `shared/` namespace.
pub fn normalize_shared_logical_path(raw: &str) -> Result<String, BotRouterError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 {
        return Err(BotRouterError::AttachmentError(
            "shared logical_path must be 1..=256 characters".to_string(),
        ));
    }
    if trimmed.contains('\\') || trimmed.contains('\0') || trimmed.chars().any(|c| c.is_control()) {
        return Err(BotRouterError::AttachmentError(
            "shared logical_path contains forbidden control or separator characters".to_string(),
        ));
    }
    if trimmed.starts_with('/') || trimmed.contains(':') {
        return Err(BotRouterError::AttachmentError(
            "shared logical_path must be relative and start with shared/".to_string(),
        ));
    }
    let Some(rest) = trimmed.strip_prefix("shared/") else {
        return Err(BotRouterError::AttachmentError(
            "shared logical_path must start with shared/".to_string(),
        ));
    };
    if rest.is_empty() || rest.ends_with('/') {
        return Err(BotRouterError::AttachmentError(
            "shared logical_path must reference a concrete file under shared/".to_string(),
        ));
    }
    let mut parts = Vec::new();
    for seg in rest.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(BotRouterError::AttachmentError(
                "shared logical_path contains invalid path segment".to_string(),
            ));
        }
        parts.push(seg);
    }
    Ok(format!("shared/{}", parts.join("/")))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn shared_blobs_root(data_dir: &Path) -> PathBuf {
    data_dir.join("shared_blobs")
}

fn resolve_blob_path(data_dir: &Path, blob_rel_path: &str) -> Result<PathBuf, BotRouterError> {
    if blob_rel_path.is_empty()
        || blob_rel_path.starts_with('/')
        || blob_rel_path.contains("..")
        || blob_rel_path.contains('\\')
    {
        return Err(BotRouterError::AttachmentError(
            "Invalid blob relative path".to_string(),
        ));
    }
    let root = shared_blobs_root(data_dir);
    std::fs::create_dir_all(&root).map_err(|e| BotRouterError::Internal(e.to_string()))?;
    let canon_root =
        dunce::canonicalize(&root).map_err(|e| BotRouterError::Internal(e.to_string()))?;
    let candidate = canon_root.join(blob_rel_path);
    if !candidate.starts_with(&canon_root) {
        return Err(BotRouterError::AttachmentError(
            "Blob path escaped shared storage root".to_string(),
        ));
    }
    Ok(candidate)
}

fn write_blob_atomic(
    data_dir: &Path,
    entry_id: &str,
    version: i64,
    bytes: &[u8],
) -> Result<String, BotRouterError> {
    let rel = format!("{entry_id}/v{version}.blob");
    let final_path = resolve_blob_path(data_dir, &rel)?;
    let parent = final_path
        .parent()
        .ok_or_else(|| BotRouterError::Internal("missing blob parent dir".to_string()))?;
    std::fs::create_dir_all(parent).map_err(|e| BotRouterError::Internal(e.to_string()))?;
    let tmp_path = parent.join(format!(".v{version}.tmp.{}", Uuid::new_v4().simple()));
    {
        let mut f = std::fs::File::create(&tmp_path)
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        f.write_all(bytes)
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        f.sync_all()
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
    }
    std::fs::rename(&tmp_path, &final_path).map_err(|e| BotRouterError::Internal(e.to_string()))?;
    Ok(rel)
}

fn read_verified_blob(
    data_dir: &Path,
    blob_rel_path: &str,
    expected_digest: &str,
) -> Result<Vec<u8>, BotRouterError> {
    let path = resolve_blob_path(data_dir, blob_rel_path)?;
    let bytes = std::fs::read(&path).map_err(|e| BotRouterError::AttachmentError(e.to_string()))?;
    if sha256_hex(&bytes) != expected_digest {
        return Err(BotRouterError::AttachmentError(
            "shared artifact integrity check failed (digest mismatch)".to_string(),
        ));
    }
    Ok(bytes)
}

#[derive(Debug, Clone)]
struct CallerScope {
    actor_id: String,
    is_service: bool,
    is_system_admin: bool,
    service_agent_id: Option<String>,
    department_ids: Vec<String>,
    admin_departments: Vec<String>,
}

impl CallerScope {
    fn allows_department(&self, dept: &str) -> bool {
        self.is_system_admin || self.department_ids.iter().any(|d| d == dept)
    }

    fn is_dept_admin(&self, dept: &str) -> bool {
        self.is_system_admin || self.admin_departments.iter().any(|d| d == dept)
    }

    fn primary_department(&self) -> Option<&str> {
        self.department_ids.first().map(String::as_str)
    }
}

fn resolve_caller_scope(
    state: &GatewayState,
    caller_id: &str,
    session_agent_id: Option<&str>,
) -> Result<CallerScope, BotRouterError> {
    let trimmed = caller_id.trim();
    if trimmed.is_empty() {
        return Err(BotRouterError::Unauthorized(
            "Missing authorized caller principal".to_string(),
        ));
    }
    let conn = state.departments.database();
    if let Some(rest) = trimmed.strip_prefix("service:") {
        let Some((dept, bot_id)) = rest.split_once(':') else {
            return Err(BotRouterError::Unauthorized(
                "Malformed service principal".to_string(),
            ));
        };
        if dept.is_empty() || bot_id.is_empty() {
            return Err(BotRouterError::Unauthorized(
                "Malformed service principal".to_string(),
            ));
        }
        let active: bool = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM departments d
                    JOIN department_bots b ON b.department_id = d.id AND b.status = 'active'
                    WHERE d.id = ?1 AND d.status = 'active' AND b.agent_id = ?2
                )",
                params![dept, bot_id],
                |r| r.get(0),
            )
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        if !active {
            return Err(BotRouterError::Unauthorized(format!(
                "Service principal `{trimmed}` is not active in department `{dept}`"
            )));
        }
        if let Some(sess_agent) = session_agent_id {
            let sess_ok: bool = conn
                .query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM department_bots
                        WHERE department_id = ?1 AND agent_id = ?2 AND status = 'active'
                    )",
                    params![dept, sess_agent],
                    |r| r.get(0),
                )
                .map_err(|e| BotRouterError::Internal(e.to_string()))?;
            if !sess_ok {
                return Err(BotRouterError::Unauthorized(
                    "Service session Bot is not active in caller department".to_string(),
                ));
            }
        }
        return Ok(CallerScope {
            actor_id: trimmed.to_string(),
            is_service: true,
            is_system_admin: false,
            service_agent_id: Some(bot_id.to_string()),
            department_ids: vec![dept.to_string()],
            admin_departments: Vec::new(),
        });
    }

    let principal = state.agent_store.resolve_principal(trimmed);
    let is_system_admin = principal.system_role == SystemRole::SystemAdmin;
    let mut stmt = conn
        .prepare(
            "SELECT m.department_id, m.role
             FROM department_members m
             JOIN departments d ON d.id = m.department_id
             WHERE m.principal_id = ?1 AND m.status = 'active' AND d.status = 'active'
             ORDER BY m.is_primary DESC, m.department_id ASC",
        )
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;
    let rows = stmt
        .query_map([&principal.id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| BotRouterError::Internal(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;
    let mut department_ids = Vec::new();
    let mut admin_departments = Vec::new();
    for (dept_id, role) in rows {
        if role == "admin" {
            admin_departments.push(dept_id.clone());
        }
        department_ids.push(dept_id);
    }

    if let Some(sess_agent) = session_agent_id {
        let bot_dept: Option<String> = conn
            .query_row(
                "SELECT department_id FROM department_bots WHERE agent_id = ?1 AND status = 'active'",
                [sess_agent],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        if let Some(dept) = bot_dept {
            if !is_system_admin && !department_ids.iter().any(|d| d == &dept) {
                return Err(BotRouterError::Unauthorized(format!(
                    "Caller `{}` is not an active member of department `{dept}`",
                    principal.id
                )));
            }
            department_ids.retain(|d| d != &dept);
            department_ids.insert(0, dept);
        }
    }

    if !is_system_admin && department_ids.is_empty() {
        return Err(BotRouterError::Unauthorized(format!(
            "Caller `{}` has no active department membership",
            principal.id
        )));
    }

    Ok(CallerScope {
        actor_id: principal.id,
        is_service: false,
        is_system_admin,
        service_agent_id: None,
        department_ids,
        admin_departments,
    })
}

fn resolve_session_context(
    state: &GatewayState,
    sid: &str,
    agent: Option<&str>,
    caller: &str,
    write: bool,
) -> Result<(Option<String>, Option<String>, Option<String>), BotRouterError> {
    if sid.trim().is_empty() {
        return Ok((agent.map(str::to_owned), None, None));
    }
    let denied = || BotRouterError::Unauthorized("Session scope unavailable".into());
    let meta = state
        .session_store
        .get(sid)
        .map_err(|_| denied())?
        .ok_or_else(denied)?;
    if agent.is_some_and(|id| meta.agent_id.as_deref() != Some(id))
        || meta.caller_id.as_deref() != Some(caller)
        || (meta.project_id.is_some() && !state.project_access(&meta, caller, write))
    {
        return Err(denied());
    }
    Ok((
        agent.map(str::to_owned),
        meta.department_id,
        meta.project_id.filter(|id| !id.is_empty()),
    ))
}

fn check_conversation(
    conn: &rusqlite::Connection,
    cid: Option<&str>,
    dept: &str,
    project: Option<&str>,
) -> Result<(), BotRouterError> {
    if let Some(id) = cid.filter(|s| !s.is_empty()) {
        let valid:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM bot_conversations WHERE conversation_id=? AND department_id=? AND NULLIF(project_id,'') IS ?)",
            params![id,dept,project],|r|r.get(0)).map_err(|e|BotRouterError::Internal(e.to_string()))?;
        if !valid {
            return Err(BotRouterError::Unauthorized(
                "Conversation scope mismatch".into(),
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) struct EffectiveCollabPolicy {
    pub(crate) allowed: bool,
    pub(crate) allow_service_trigger: bool,
    pub(crate) max_turns_per_task: i64,
    pub(crate) max_depth: i64,
    pub(crate) max_fanout: i64,
    pub(crate) max_tokens_per_task: i64,
}

impl Default for EffectiveCollabPolicy {
    fn default() -> Self {
        Self {
            allowed: true,
            allow_service_trigger: true,
            max_turns_per_task: 16,
            max_depth: 6,
            max_fanout: 4,
            max_tokens_per_task: 200_000,
        }
    }
}

pub(crate) fn resolve_collab_policy(
    conn: &Connection,
    dept_id: &str,
    source_job: &str,
    target_job: &str,
) -> Result<EffectiveCollabPolicy, BotRouterError> {
    let candidates = [
        (source_job, target_job),
        (source_job, "*"),
        ("*", target_job),
        ("*", "*"),
    ];
    for (src, dst) in candidates {
        if let Some(row) = conn
            .query_row(
                "SELECT allowed, allow_service_trigger, max_turns_per_task, max_depth, max_fanout, max_tokens_per_task
                 FROM bot_collab_policies
                 WHERE department_id = ?1 AND lower(source_job_code) = lower(?2) AND lower(target_job_code) = lower(?3)",
                params![dept_id, src, dst],
                |r| {
                    Ok(EffectiveCollabPolicy {
                        allowed: r.get::<_, i64>(0)? != 0,
                        allow_service_trigger: r.get::<_, i64>(1)? != 0,
                        max_turns_per_task: r.get(2)?,
                        max_depth: r.get(3)?,
                        max_fanout: r.get(4)?,
                        max_tokens_per_task: r.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(|e| BotRouterError::Internal(e.to_string()))?
        {
            return Ok(row);
        }
    }
    Ok(EffectiveCollabPolicy::default())
}

fn can_access_shared_entry(
    conn: &Connection,
    scope: &CallerScope,
    entry_dept: &str,
    entry_id: &str,
    publisher_id: &str,
    session_agent_id: Option<&str>,
) -> Result<bool, BotRouterError> {
    if !scope.allows_department(entry_dept) {
        return Ok(false);
    }
    if scope.is_dept_admin(entry_dept) || publisher_id == scope.actor_id {
        return Ok(true);
    }
    if let Some(aid) = session_agent_id
        && publisher_id == aid
    {
        return Ok(true);
    }
    let now = now_ms();
    let agent_subject = session_agent_id.or(scope.service_agent_id.as_deref());
    let has_grant: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM shared_grants g
                WHERE g.entry_id = ?1 AND g.revoked = 0
                  AND (g.expires_at_ms IS NULL OR g.expires_at_ms > ?2)
                  AND (
                    (g.subject_kind = 'principal' AND g.subject_id = ?3)
                    OR (?4 IS NOT NULL AND g.subject_kind = 'agent' AND g.subject_id = ?4)
                    OR (?4 IS NOT NULL AND g.subject_kind = 'conversation' AND EXISTS(
                        SELECT 1 FROM bot_conversation_members m
                        WHERE m.conversation_id = g.subject_id AND m.agent_id = ?4 AND m.left_at_ms IS NULL
                    ))
                  )
            )",
            params![entry_id, now, scope.actor_id, agent_subject],
            |r| r.get(0),
        )
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;
    if has_grant {
        return Ok(true);
    }
    if let Some(aid) = agent_subject {
        let same_dept_bot: bool = conn
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM department_bots
                    WHERE department_id = ?1 AND agent_id = ?2 AND status = 'active'
                )",
                params![entry_dept, aid],
                |r| r.get(0),
            )
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        return Ok(same_dept_bot);
    }
    Ok(scope.department_ids.iter().any(|d| d == entry_dept))
}

/// Publishes an immutable version under `shared/<path>` with secret scanning and optimistic locking.
pub async fn publish_shared_artifact(
    state: &Arc<GatewayState>,
    req: SharedPublishRequest,
) -> Result<SharedArtifactRef, BotRouterError> {
    let logical_path = normalize_shared_logical_path(&req.logical_path)?;
    let bytes = req.content;
    if bytes.is_empty() {
        return Err(BotRouterError::AttachmentError(
            "shared artifact content must not be empty".to_string(),
        ));
    }
    if bytes.len() > MAX_SHARED_ARTIFACT_BYTES {
        return Err(BotRouterError::AttachmentError(format!(
            "shared artifact exceeds {MAX_SHARED_ARTIFACT_BYTES} bytes limit"
        )));
    }
    if let Some(secret_kind) = scan_artifact_for_secrets(&bytes) {
        return Err(BotRouterError::AttachmentError(format!(
            "shared artifact blocked by secret scanner ({secret_kind}); remove credentials before publishing"
        )));
    }

    let (session_agent_id, session_dept_id, project) = resolve_session_context(
        state,
        &req.session_id,
        req.agent_id.as_deref(),
        &req.caller_principal_id,
        true,
    )?;
    let scope = resolve_caller_scope(state, &req.caller_principal_id, session_agent_id.as_deref())?;
    let dept_id = session_dept_id
        .or_else(|| scope.primary_department().map(ToOwned::to_owned))
        .ok_or_else(|| {
            BotRouterError::Unauthorized(
                "Department context required to publish shared artifact".to_string(),
            )
        })?;
    if !scope.allows_department(&dept_id) {
        return Err(BotRouterError::Unauthorized(format!(
            "Caller `{}` cannot publish to department `{dept_id}`",
            scope.actor_id
        )));
    }

    let digest = sha256_hex(&bytes);
    let byte_size = bytes.len() as u64;
    let publisher_id = session_agent_id
        .clone()
        .unwrap_or_else(|| scope.actor_id.clone());
    let now = now_ms();

    let (entry_id, version, grant_targets) = {
        let mut conn = state.departments.database();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;

        check_conversation(
            &tx,
            req.conversation_id.as_deref(),
            &dept_id,
            project.as_deref(),
        )?;
        let existing: Option<(String, i64, i64)> = tx
            .query_row(
                "SELECT entry_id, latest_version, revoked FROM shared_entries WHERE department_id = ?1 AND logical_path = ?2 AND NULLIF(project_id,'') IS ?3",
                params![dept_id, logical_path, project],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;

        let (entry_id, next_version) = match existing {
            Some((id, current_ver, revoked)) => {
                if revoked != 0 {
                    return Err(BotRouterError::AttachmentError(format!(
                        "409 conflict: `{logical_path}` has been revoked"
                    )));
                }
                if let Some(expected) = req.expected_version
                    && expected != current_ver
                {
                    return Err(BotRouterError::AttachmentError(format!(
                        "409 version_conflict: `{logical_path}` expected v{expected}, current latest is v{current_ver}"
                    )));
                }
                (id, current_ver + 1)
            }
            None => {
                if let Some(expected) = req.expected_version
                    && expected != 0
                {
                    return Err(BotRouterError::AttachmentError(format!(
                        "409 version_conflict: `{logical_path}` does not exist yet (expected v{expected})"
                    )));
                }
                (
                    format!("shr_{}", &Uuid::new_v4().simple().to_string()[..16]),
                    1,
                )
            }
        };

        let blob_rel = write_blob_atomic(&state.data_dir, &entry_id, next_version, &bytes)?;

        if next_version == 1 {
            tx.execute(
                "INSERT INTO shared_entries (
                    entry_id, department_id, project_id, task_id, logical_path,
                    latest_version, latest_digest, byte_size, commit_sha, publisher_id,
                    revoked, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?10, ?3, ?4, 1, ?5, ?6, ?7, ?8, 0, ?9, ?9)",
                params![
                    entry_id,
                    dept_id,
                    req.task_id,
                    logical_path,
                    digest,
                    byte_size as i64,
                    req.commit_sha,
                    publisher_id,
                    now,
                    project,
                ],
            )
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        } else {
            tx.execute(
                "UPDATE shared_entries
                 SET latest_version = ?1, latest_digest = ?2, byte_size = ?3,
                     commit_sha = COALESCE(?4, commit_sha), publisher_id = ?5, updated_at_ms = ?6
                 WHERE entry_id = ?7",
                params![
                    next_version,
                    digest,
                    byte_size as i64,
                    req.commit_sha,
                    publisher_id,
                    now,
                    entry_id,
                ],
            )
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        }

        tx.execute(
            "INSERT INTO shared_versions (
                entry_id, version, logical_path, blob_rel_path, digest, byte_size,
                commit_sha, source_run_id, publisher_id, revoked, expires_at_ms, created_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, NULL, ?10)",
            params![
                entry_id,
                next_version,
                logical_path,
                blob_rel,
                digest,
                byte_size as i64,
                req.commit_sha,
                req.root_run_id,
                publisher_id,
                now,
            ],
        )
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;

        let mut grants: Vec<(&'static str, String)> = vec![("principal", scope.actor_id.clone())];
        if let Some(aid) = &session_agent_id {
            grants.push(("agent", aid.clone()));
        }
        if let Some(cid) = req
            .conversation_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            grants.push(("conversation", cid.to_string()));
        }
        for target_agent in &req.recipient_agent_ids {
            let trimmed = target_agent.trim();
            if !trimmed.is_empty() {
                grants.push(("agent", trimmed.to_string()));
            }
        }
        for (kind, sid) in &grants {
            tx.execute(
                "INSERT INTO shared_grants (grant_id, entry_id, version, subject_kind, subject_id, permission, granted_by, expires_at_ms, revoked, created_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'read', ?6, NULL, 0, ?7)",
                params![
                    format!("sgr_{}", &Uuid::new_v4().simple().to_string()[..14]),
                    entry_id,
                    next_version,
                    kind,
                    sid,
                    scope.actor_id,
                    now,
                ],
            )
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        }
        tx.commit()
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        (entry_id, next_version, grants)
    };

    let audit_session = if req.session_id.is_empty() {
        dept_id.as_str()
    } else {
        req.session_id.as_str()
    };
    let _ = state.audit_store.record(
        audit_session,
        &scope.actor_id,
        "shared_artifact",
        &entry_id,
        "publish",
        &format!("published {logical_path} v{version}"),
    );
    if logical_path.starts_with("shared/specs/")
        && let Ok(text_content) = std::str::from_utf8(&bytes)
    {
        crate::rd_pipeline::record_published_rd_spec_index(
            state,
            &dept_id,
            (!req.session_id.is_empty()).then_some(req.session_id.as_str()),
            req.task_id.as_deref(),
            &entry_id,
            &logical_path,
            version,
            &digest,
            byte_size,
            text_content,
            &publisher_id,
        );
        state.notify_agent_state_changed("*", &["rd_pipeline"]);
    }
    if let Some(aid) = &session_agent_id {
        state.notify_agent_state_changed(aid, &["shared_artifacts"]);
    }
    for (kind, id) in grant_targets {
        if kind == "agent" {
            state.notify_agent_state_changed(&id, &["shared_artifacts"]);
        }
    }

    Ok(SharedArtifactRef {
        entry_id,
        path: logical_path,
        version,
        digest,
        byte_size,
        commit_sha: req.commit_sha,
    })
}

/// Lists non-revoked `shared/` entries visible to the caller inside their active department.
pub async fn list_shared_artifacts(
    state: &Arc<GatewayState>,
    req: SharedListRequest,
) -> Result<Vec<SharedEntryView>, BotRouterError> {
    let prefix = match req
        .prefix
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) if raw == "shared" || raw == "shared/" => Some("shared/".to_string()),
        Some(raw) => {
            let trimmed = raw.trim_end_matches('/');
            if !trimmed.starts_with("shared/") || trimmed.contains("..") || trimmed.contains('\\') {
                return Err(BotRouterError::AttachmentError(
                    "shared list prefix must be under shared/".to_string(),
                ));
            }
            Some(format!("{trimmed}/"))
        }
        None => None,
    };

    let (session_agent_id, session_dept_id, project) = resolve_session_context(
        state,
        &req.session_id,
        req.agent_id.as_deref(),
        &req.caller_principal_id,
        false,
    )?;
    let scope = resolve_caller_scope(state, &req.caller_principal_id, session_agent_id.as_deref())?;
    let conn = state.departments.database();
    let mut stmt = conn
        .prepare(
            "SELECT entry_id, department_id, project_id, task_id, logical_path,
                    latest_version, latest_digest, byte_size, commit_sha, publisher_id,
                    revoked, created_at_ms, updated_at_ms
             FROM shared_entries
             WHERE revoked = 0
             ORDER BY updated_at_ms DESC, logical_path ASC",
        )
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(SharedEntryView {
                entry_id: r.get(0)?,
                department_id: r.get(1)?,
                project_id: r.get(2)?,
                task_id: r.get(3)?,
                logical_path: r.get(4)?,
                latest_version: r.get(5)?,
                latest_digest: r.get(6)?,
                byte_size: r.get::<_, i64>(7)?.max(0) as u64,
                commit_sha: r.get(8)?,
                publisher_id: r.get(9)?,
                revoked: r.get::<_, i64>(10)? != 0,
                created_at_ms: r.get(11)?,
                updated_at_ms: r.get(12)?,
            })
        })
        .map_err(|e| BotRouterError::Internal(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;

    let mut visible = Vec::new();
    for entry in rows {
        if entry.project_id.as_deref().filter(|s| !s.is_empty()) != project.as_deref()
            || session_dept_id
                .as_ref()
                .is_some_and(|d| d != &entry.department_id)
        {
            continue;
        }
        if let Some(p) = &prefix
            && !entry.logical_path.starts_with(p)
            && entry.logical_path != p.trim_end_matches('/')
        {
            continue;
        }
        if let Some(tid) = req.task_id.as_deref().filter(|s| !s.is_empty())
            && entry.task_id.as_deref() != Some(tid)
        {
            continue;
        }
        if let Some(cid) = req.conversation_id.as_deref().filter(|s| !s.is_empty()) {
            let linked: bool = conn
                .query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM message_artifacts ma
                        JOIN bot_messages m ON m.message_id = ma.message_id
                        WHERE m.conversation_id = ?1 AND ma.entry_id = ?2
                        AND (?3 IS NULL OR EXISTS(SELECT 1 FROM bot_conversation_members b
                            WHERE b.conversation_id=?1 AND b.agent_id=?3 AND b.left_at_ms IS NULL AND b.visible_from_seq<=m.seq))
                    ) OR EXISTS(
                        SELECT 1 FROM shared_grants
                        WHERE ?3 IS NULL AND entry_id = ?2 AND subject_kind = 'conversation' AND subject_id = ?1 AND revoked = 0
                    )",
                    params![cid, entry.entry_id,session_agent_id.as_deref().or(scope.service_agent_id.as_deref())],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if !linked {
                continue;
            }
        }
        if can_access_shared_entry(
            &conn,
            &scope,
            &entry.department_id,
            &entry.entry_id,
            &entry.publisher_id,
            session_agent_id.as_deref(),
        )? {
            visible.push(entry);
        }
    }
    Ok(visible)
}

/// Reads a shared artifact by `logical_path`, resolving pinned thread versions or latest.
pub async fn read_shared_artifact(
    state: &Arc<GatewayState>,
    req: SharedReadRequest,
) -> Result<SharedReadResponse, BotRouterError> {
    read_shared_artifact_inner(state, req, None).await
}

async fn read_shared_artifact_inner(
    state: &Arc<GatewayState>,
    req: SharedReadRequest,
    entry_id_hint: Option<&str>,
) -> Result<SharedReadResponse, BotRouterError> {
    let (session_agent_id, session_dept_id, project) = resolve_session_context(
        state,
        &req.session_id,
        req.agent_id.as_deref(),
        &req.caller_principal_id,
        false,
    )?;
    let scope = resolve_caller_scope(state, &req.caller_principal_id, session_agent_id.as_deref())?;

    let logical_path_opt = if entry_id_hint.is_some() {
        None
    } else {
        Some(normalize_shared_logical_path(&req.logical_path)?)
    };

    let (entry, version_row, blob_rel_path, digest) = {
        let conn = state.departments.database();
        let entry: SharedEntryView = if let Some(eid) = entry_id_hint {
            conn.query_row(
                "SELECT entry_id, department_id, project_id, task_id, logical_path,
                        latest_version, latest_digest, byte_size, commit_sha, publisher_id,
                        revoked, created_at_ms, updated_at_ms
                 FROM shared_entries WHERE entry_id = ?1",
                [eid],
                |r| {
                    Ok(SharedEntryView {
                        entry_id: r.get(0)?,
                        department_id: r.get(1)?,
                        project_id: r.get(2)?,
                        task_id: r.get(3)?,
                        logical_path: r.get(4)?,
                        latest_version: r.get(5)?,
                        latest_digest: r.get(6)?,
                        byte_size: r.get::<_, i64>(7)?.max(0) as u64,
                        commit_sha: r.get(8)?,
                        publisher_id: r.get(9)?,
                        revoked: r.get::<_, i64>(10)? != 0,
                        created_at_ms: r.get(11)?,
                        updated_at_ms: r.get(12)?,
                    })
                },
            )
            .optional()
            .map_err(|e| BotRouterError::Internal(e.to_string()))?
            .ok_or_else(|| {
                BotRouterError::AttachmentError("Shared artifact unavailable".to_string())
            })?
        } else {
            let lp = logical_path_opt.as_deref().unwrap_or("");
            let mut candidates = conn
                .prepare(
                    "SELECT entry_id, department_id, project_id, task_id, logical_path,
                            latest_version, latest_digest, byte_size, commit_sha, publisher_id,
                            revoked, created_at_ms, updated_at_ms
                     FROM shared_entries WHERE logical_path = ?1",
                )
                .map_err(|e| BotRouterError::Internal(e.to_string()))?
                .query_map([lp], |r| {
                    Ok(SharedEntryView {
                        entry_id: r.get(0)?,
                        department_id: r.get(1)?,
                        project_id: r.get(2)?,
                        task_id: r.get(3)?,
                        logical_path: r.get(4)?,
                        latest_version: r.get(5)?,
                        latest_digest: r.get(6)?,
                        byte_size: r.get::<_, i64>(7)?.max(0) as u64,
                        commit_sha: r.get(8)?,
                        publisher_id: r.get(9)?,
                        revoked: r.get::<_, i64>(10)? != 0,
                        created_at_ms: r.get(11)?,
                        updated_at_ms: r.get(12)?,
                    })
                })
                .map_err(|e| BotRouterError::Internal(e.to_string()))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| BotRouterError::Internal(e.to_string()))?;
            candidates.retain(|e| {
                scope.allows_department(&e.department_id)
                    && e.project_id.as_deref().filter(|s| !s.is_empty()) == project.as_deref()
                    && session_dept_id
                        .as_ref()
                        .is_none_or(|d| d == &e.department_id)
            });
            candidates.into_iter().next().ok_or_else(|| {
                BotRouterError::AttachmentError("Shared artifact unavailable".to_string())
            })?
        };

        if entry.project_id.as_deref().filter(|s| !s.is_empty()) != project.as_deref()
            || session_dept_id
                .as_ref()
                .is_some_and(|d| d != &entry.department_id)
            || entry.revoked
            || !can_access_shared_entry(
                &conn,
                &scope,
                &entry.department_id,
                &entry.entry_id,
                &entry.publisher_id,
                session_agent_id.as_deref(),
            )?
        {
            return Err(BotRouterError::AttachmentError(
                "Shared artifact unavailable or revoked".to_string(),
            ));
        }

        let mut target_version = req.version;
        if let Some(conv_id) = req
            .conversation_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            let viewer = session_agent_id
                .as_deref()
                .or(scope.service_agent_id.as_deref());
            let pin=conn.query_row(
                "SELECT ma.version FROM message_artifacts ma JOIN bot_messages m USING(message_id)
                 WHERE m.conversation_id=?1 AND ma.entry_id=?2 AND (?3 IS NULL OR ma.version=?3)
                 AND (?4 IS NULL OR EXISTS(SELECT 1 FROM bot_conversation_members b
                     WHERE b.conversation_id=?1 AND b.agent_id=?4 AND b.left_at_ms IS NULL AND b.visible_from_seq<=m.seq))
                 ORDER BY m.seq DESC LIMIT 1",params![conv_id,entry.entry_id,target_version,viewer],|r|r.get(0))
                .optional().map_err(storage)?;
            if pin.is_none() && viewer.is_some() {
                return Err(BotRouterError::TargetNotFound(
                    "Shared artifact unavailable".into(),
                ));
            }
            target_version = target_version.or(pin);
        }
        if target_version.is_none() && !req.session_id.trim().is_empty() {
            target_version = conn
                .query_row(
                    "SELECT ma.version
                     FROM bot_deliveries d
                     JOIN bot_messages m ON m.message_id = d.message_id
                     JOIN message_artifacts ma ON ma.message_id = d.message_id
                     JOIN bot_conversation_members b ON b.conversation_id=d.conversation_id AND b.agent_id=d.target_agent_id
                     WHERE d.worker_session_id = ?1 AND ma.entry_id = ?2 AND b.left_at_ms IS NULL AND m.seq>=b.visible_from_seq
                     ORDER BY CASE WHEN d.status = 'processing' THEN 0 ELSE 1 END,
                              m.seq DESC, d.updated_at_ms DESC
                     LIMIT 1",
                    params![req.session_id, entry.entry_id],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        }
        let version = target_version.unwrap_or(entry.latest_version);

        let (vrow, blob_rel, digest): (SharedVersionView, String, String) = conn
            .query_row(
                "SELECT version, logical_path, blob_rel_path, digest, byte_size, commit_sha,
                        source_run_id, publisher_id, revoked, expires_at_ms, created_at_ms
                 FROM shared_versions
                 WHERE entry_id = ?1 AND version = ?2",
                params![entry.entry_id, version],
                |r| {
                    let digest: String = r.get(3)?;
                    let view = SharedVersionView {
                        entry_id: entry.entry_id.clone(),
                        version: r.get(0)?,
                        logical_path: r.get(1)?,
                        digest: digest.clone(),
                        byte_size: r.get::<_, i64>(4)?.max(0) as u64,
                        commit_sha: r.get(5)?,
                        source_run_id: r.get(6)?,
                        publisher_id: r.get(7)?,
                        revoked: r.get::<_, i64>(8)? != 0,
                        expires_at_ms: r.get(9)?,
                        created_at_ms: r.get(10)?,
                    };
                    Ok((view, r.get(2)?, digest))
                },
            )
            .optional()
            .map_err(|e| BotRouterError::Internal(e.to_string()))?
            .ok_or_else(|| {
                BotRouterError::AttachmentError("Shared artifact version unavailable".to_string())
            })?;

        if vrow.revoked {
            return Err(BotRouterError::AttachmentError(
                "Shared artifact version has been revoked".to_string(),
            ));
        }
        (entry, vrow, blob_rel, digest)
    };

    let raw_bytes = read_verified_blob(&state.data_dir, &blob_rel_path, &digest)?;
    let full_text = String::from_utf8_lossy(&raw_bytes);
    let (content, truncated) = if req.start_line.is_some() || req.end_line.is_some() {
        let lines: Vec<&str> = full_text.lines().collect();
        let start_idx = req.start_line.unwrap_or(1).saturating_sub(1);
        let end_idx = req.end_line.unwrap_or(lines.len()).min(lines.len());
        let slice = if start_idx < end_idx {
            lines[start_idx..end_idx].join("\n")
        } else {
            String::new()
        };
        let is_trunc = start_idx > 0 || end_idx < lines.len();
        (slice, is_trunc)
    } else {
        (full_text.into_owned(), false)
    };

    Ok(SharedReadResponse {
        entry_id: entry.entry_id,
        logical_path: version_row.logical_path,
        version: version_row.version,
        digest: version_row.digest,
        byte_size: version_row.byte_size,
        commit_sha: version_row.commit_sha,
        content,
        truncated,
    })
}

fn find_agent_in_department(
    conn: &Connection,
    dept_id: &str,
    target: &str,
    exclude_agent_id: Option<&str>,
) -> Result<Option<(String, String, String)>, BotRouterError> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    // 1. Exact agent_id lookup inside the department.
    if let Some(exact_id) = conn
        .query_row(
            "SELECT b.agent_id, b.job_code, b.status
             FROM department_bots b
             WHERE b.department_id = ?1 AND b.agent_id = ?2",
            params![dept_id, trimmed],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| BotRouterError::Internal(e.to_string()))?
    {
        return Ok(Some(exact_id));
    }

    // 2. Lookup by handle or name (from agents table joined with department_bots).
    let handle_needle = trimmed
        .strip_prefix('@')
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    let mut handle_stmt = conn
        .prepare(
            "SELECT b.agent_id, b.job_code, b.status,
                    coalesce(json_extract(a.profile_json, '$.handle'), ''),
                    coalesce(json_extract(a.profile_json, '$.name'), '')
             FROM department_bots b
             JOIN agents a ON a.id = b.agent_id
             WHERE b.department_id = ?1 AND (?2 IS NULL OR b.agent_id != ?2)
             ORDER BY CASE WHEN b.status = 'active' THEN 0 ELSE 1 END, b.agent_id ASC",
        )
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;
    let all_rows = handle_stmt
        .query_map(params![dept_id, exclude_agent_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .map_err(|e| BotRouterError::Internal(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;

    if let Some((aid, jc, st, _, _)) = all_rows.iter().find(|(_, _, _, h, n)| {
        h.eq_ignore_ascii_case(&handle_needle) || n.eq_ignore_ascii_case(trimmed)
    }) {
        return Ok(Some((aid.clone(), jc.clone(), st.clone())));
    }

    // 3. Job code exact match, then prefix/substring match.
    if let Some((aid, jc, st, _, _)) = all_rows
        .iter()
        .find(|(_, jc, _, _, _)| jc.eq_ignore_ascii_case(&handle_needle))
    {
        return Ok(Some((aid.clone(), jc.clone(), st.clone())));
    }
    Ok(all_rows
        .into_iter()
        .find(|(_, jc, _, _, _)| {
            let jcl = jc.to_ascii_lowercase();
            jcl.starts_with(&handle_needle) || jcl.contains(&handle_needle)
        })
        .map(|(aid, jc, st, _, _)| (aid, jc, st)))
}

fn kind_to_db(kind: BotMessageKind) -> &'static str {
    match kind {
        BotMessageKind::Notice => "notice",
        BotMessageKind::Question => "question",
        BotMessageKind::Reply => "reply",
        BotMessageKind::Delegation => "delegation",
        BotMessageKind::Result => "result",
    }
}

fn kind_from_db(raw: &str) -> BotMessageKind {
    match raw {
        "notice" => BotMessageKind::Notice,
        "question" => BotMessageKind::Question,
        "delegation" => BotMessageKind::Delegation,
        "result" => BotMessageKind::Result,
        _ => BotMessageKind::Reply,
    }
}

mod requests;
mod findings;

fn storage(error: rusqlite::Error) -> BotRouterError {
    BotRouterError::Internal(error.to_string())
}

/// Use the same connection as the mutation. In particular, a previously resolved
/// principal or a loaded worker handle does not prove a grant is still current.
pub(crate) fn authorize_bot_tx(
    tx: &Connection,
    dept: &str,
    project: Option<&str>,
    agent: &str,
    caller: &str,
    allow_archived: bool,
) -> Result<bool, BotRouterError> {
    use ea_protocol::{BotAccessRole, BotVisibility};
    let denied = || BotRouterError::Unauthorized("Bot collaboration unavailable".into());
    let (raw, status): (String, String) = tx
        .query_row(
            "SELECT a.profile_json,b.status FROM agents a JOIN department_bots b ON b.agent_id=a.id
         JOIN departments d ON d.id=b.department_id AND d.status='active'
         WHERE b.department_id=? AND a.id=?",
            params![dept, agent],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(storage)?
        .ok_or_else(denied)?;
    let bot: ea_protocol::AgentProfile =
        serde_json::from_str(&raw).map_err(|e| BotRouterError::Internal(e.to_string()))?;
    if bot.kind != AgentKind::TeamBot || bot.id != agent {
        return Err(denied());
    }
    let active = status == "active" && bot.published && bot.allow_bot_collaboration;
    if !active && !allow_archived {
        return Err(denied());
    }
    if caller.starts_with("service:") {
        let valid:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM department_bots WHERE department_id=? AND status='active'
            AND 'service:'||department_id||':'||agent_id=?)", params![dept,caller],|r|r.get(0)).map_err(storage)?;
        if !valid || project.is_some() {
            return Err(denied());
        }
    } else {
        let principal=tx.query_row("SELECT p.id,employee_id,display_name,email,role_title,department,location,manager_name,system_role
            FROM principals p JOIN department_members m ON m.principal_id=p.id AND m.department_id=? AND m.status='active'
            WHERE p.id=?",params![dept,caller],crate::agents::AgentStore::row_to_principal).optional().map_err(storage)?.ok_or_else(denied)?;
        // Department placements use the actual membership above, not an HR display label.
        match bot.effective_role_for(&principal) {
            Some(BotAccessRole::Viewer) => return Err(denied()),
            None if active && bot.visibility != BotVisibility::Department => return Err(denied()),
            _ => {}
        }
        if let Some(project) = project {
            let permitted:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM projects p JOIN project_members m ON p.id=m.project_id
                JOIN project_bots b ON b.project_id=p.id WHERE p.status='active' AND p.department_id=? AND p.id=?
                AND b.agent_id=? AND m.principal_id=? AND m.role IN ('owner','editor'))",
                params![dept,project,agent,caller],|r|r.get(0)).map_err(storage)?;
            if !permitted {
                return Err(denied());
            }
        }
    }
    Ok(active)
}

struct Destination {
    agent_id: String,
    job: String,
    depth: i64,
    thread_only: bool,
}

fn resolve_reply_destination_tx(
    tx: &Connection,
    req: &BotMessageSendRequest,
    dept: &str,
    sender: &str,
    cid: Option<&str>,
    caller: &str,
) -> Result<Destination, BotRouterError> {
    let invalid = || BotRouterError::AttachmentError("Invalid message reference or target".into());
    let conflict = || BotRouterError::Conflict {
        reason_code: "reply_target_conflict".into(),
    };
    let target = req.target.trim();
    if let Some(mid) = req.reply_to_message_id.as_deref() {
        let cid = cid.filter(|_| !mid.trim().is_empty()).ok_or_else(invalid)?;
        let (kind,id,job,depth):(String,String,String,i64)=tx.query_row(
            "SELECT m.sender_type,m.sender_id,m.sender_job_code,d.depth
             FROM bot_messages m JOIN bot_deliveries d ON d.message_id=m.message_id AND d.conversation_id=m.conversation_id
             JOIN bot_conversation_members b ON b.conversation_id=m.conversation_id AND b.agent_id=d.target_agent_id
             WHERE m.conversation_id=?1 AND m.message_id=?2 AND d.target_agent_id=?3 AND d.caller_principal_id=?4
             AND b.left_at_ms IS NULL AND b.visible_from_seq<=m.seq AND (m.expires_at_ms IS NULL OR m.expires_at_ms>?5)
             AND (m.sender_type IN ('principal','human') OR EXISTS(
                 SELECT 1 FROM bot_conversation_members s WHERE s.conversation_id=m.conversation_id
                 AND s.agent_id=m.sender_id AND s.left_at_ms IS NULL AND s.visible_from_seq<=m.seq))",
            params![cid,mid,sender,caller,now_ms()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))
            .optional().map_err(storage)?.ok_or_else(||BotRouterError::TargetNotFound("Reply reference unavailable".into()))?;
        let depth = depth.checked_add(1).ok_or_else(invalid)?;
        if matches!(kind.as_str(), "principal" | "human") {
            if id != caller || (!target.is_empty() && target != id) {
                return Err(conflict());
            }
            return Ok(Destination {
                agent_id: String::new(),
                job: "human".into(),
                depth,
                thread_only: true,
            });
        }
        if kind != "bot" {
            return Err(invalid());
        }
        if !target.is_empty()
            && target != id
            && !find_agent_in_department(tx, dept, target, Some(sender))?.is_some_and(|t| t.0 == id)
        {
            return Err(conflict());
        }
        let job = tx
            .query_row(
                "SELECT job_code FROM department_bots WHERE department_id=? AND agent_id=?",
                params![dept, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?
            .unwrap_or(job);
        return Ok(Destination {
            agent_id: id,
            job,
            depth,
            thread_only: false,
        });
    }
    if target.is_empty() {
        return Err(invalid());
    }
    let (agent_id, job, _) = find_agent_in_department(tx, dept, target, Some(sender))?
        .ok_or_else(|| BotRouterError::TargetNotFound("Target Bot unavailable".into()))?;
    let depth = tx
        .query_row(
            "SELECT COALESCE(MAX(depth)+1,0) FROM bot_deliveries WHERE conversation_id=?",
            [cid],
            |r| r.get(0),
        )
        .map_err(storage)?;
    Ok(Destination {
        agent_id,
        job,
        depth,
        thread_only: false,
    })
}

/// Sends a new cross-Bot message or replies inside an existing Bot conversation with durable inbox persistence.
pub async fn send_bot_message(
    state: &Arc<GatewayState>,
    req: BotMessageSendRequest,
) -> Result<BotMessageSendResult, BotRouterError> {
    if req.reply_to_message_id.as_deref().is_some_and(|mid| {
        mid.trim().is_empty()
            || req
                .conversation_id
                .as_deref()
                .is_none_or(|c| c.trim().is_empty())
    }) {
        return Err(BotRouterError::AttachmentError(
            "Invalid reply reference".into(),
        ));
    }
    if req.body.trim().is_empty() {
        return Err(BotRouterError::AttachmentError(
            "bot message body cannot be empty".to_string(),
        ));
    }
    let (session_agent_id, session_dept_id, project) = resolve_session_context(
        state,
        &req.sender_session_id,
        req.sender_agent_id.as_deref(),
        &req.caller_principal_id,
        true,
    )?;
    let scope = resolve_caller_scope(state, &req.caller_principal_id, session_agent_id.as_deref())?;

    let session_agent_id = session_agent_id.or_else(|| scope.service_agent_id.clone());
    let sender_id = session_agent_id
        .clone()
        .unwrap_or_else(|| scope.actor_id.clone());

    if req.dispute_kind==Some(ea_protocol::DisputeKind::EvidenceMismatch) && (req.kind!=BotMessageKind::Reply ||
        ea_llm::Run::current().is_none_or(|r|!r.evidence().tools.iter().any(|t|!t.output_digest.is_empty()))){
        return Err(BotRouterError::AttachmentError("machine_evidence_required".into()));
    }
    let deployment_config = state.config.read().clone();
    let mut escalated_to_owner: Option<(String, String, String)> = None;
    let outcome = {
        let mut conn = state.departments.database();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;

        let (dept_id, sender_type, sender_job): (String, String, String) = if let Some(aid) =
            &session_agent_id
        {
            let info: Option<(String, String, String)> = tx
                .query_row(
                    "SELECT b.department_id, b.job_code, d.status
                     FROM department_bots b JOIN departments d ON d.id = b.department_id
                     WHERE b.agent_id = ?1",
                    [aid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()
                .map_err(|e| BotRouterError::Internal(e.to_string()))?;
            let (dept, job, dstatus) = info.ok_or_else(|| {
                BotRouterError::Unauthorized("Sender Bot is not bound to a department".to_string())
            })?;
            if dstatus != "active" {
                return Err(BotRouterError::Unauthorized(format!(
                    "Department `{dept}` is not active"
                )));
            }
            if let Some(sd) = &session_dept_id
                && sd != &dept
            {
                return Err(BotRouterError::Unauthorized(
                    "Session department mismatch".to_string(),
                ));
            }
            (dept, "bot".to_string(), job)
        } else if let Some(cid) = req
            .conversation_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            let dept: String = tx
                .query_row(
                    "SELECT department_id FROM bot_conversations WHERE conversation_id = ?1",
                    [cid],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| BotRouterError::Internal(e.to_string()))?
                .ok_or_else(|| {
                    BotRouterError::TargetNotFound(format!("Conversation `{cid}` not found"))
                })?;
            if !scope.allows_department(&dept) {
                return Err(BotRouterError::Unauthorized(
                    "Caller cannot message inside another department's conversation".to_string(),
                ));
            }
            (dept, "human".to_string(), "human".to_string())
        } else {
            let dept = session_dept_id
                .as_deref()
                .or_else(|| scope.primary_department())
                .map(ToOwned::to_owned)
                .ok_or_else(|| BotRouterError::Unauthorized("Department required".to_string()))?;
            (dept, "human".to_string(), "human".to_string())
        };

        let existing_conv_id = req
            .conversation_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if !scope.allows_department(&dept_id)
            || session_dept_id.as_ref().is_some_and(|d| d != &dept_id)
        {
            return Err(BotRouterError::Unauthorized("Department mismatch".into()));
        }
        if req.action_required == Some(true)
            && (existing_conv_id.is_none() || req.request_version.unwrap_or(1) != 1)
        {
            return Err(BotRouterError::AttachmentError(
                "Use a question or delegation to request action".into(),
            ));
        }
        check_conversation(&tx, existing_conv_id, &dept_id, project.as_deref())?;
        if let Some(agent) = &session_agent_id {
            if req.sender_session_id.is_empty()
                && scope.service_agent_id.as_ref().is_some_and(|s| s != agent)
            {
                return Err(BotRouterError::Unauthorized(
                    "Invalid service sender".into(),
                ));
            }
            authorize_bot_tx(
                &tx,
                &dept_id,
                project.as_deref(),
                agent,
                &scope.actor_id,
                false,
            )?;
            if let Some(cid) = existing_conv_id {
                let member:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM bot_conversation_members WHERE conversation_id=? AND agent_id=? AND left_at_ms IS NULL)",
                    params![cid,agent],|r|r.get(0)).map_err(storage)?;
                if !member {
                    return Err(BotRouterError::TargetNotFound(
                        "Conversation unavailable".into(),
                    ));
                }
            }
        }
        if let Some(payload)=req.payload_ref.clone(){
            let receipt=findings::from_tool(&tx,&req,&dept_id,&scope.actor_id,payload,&state.executions.owner)?;
            tx.commit().map_err(storage)?;
            return Ok(receipt)
        }
        if req.sender_session_id.starts_with("wfs_rd_") && tx.prepare("SELECT 1 FROM rd_gate_sessions WHERE session_id=? AND job_code IN ('qa','secops')").map_err(storage)?.exists([&req.sender_session_id]).map_err(storage)?{
            return Err(BotRouterError::Unauthorized("finding_only".into()))
        }
        let identity =
            requests::Identity::new(&req, &scope, &dept_id, &sender_id, project.as_deref())?;
        if let Some(key) = &identity
            && let Some(result) = key.replay(
                &tx,
                existing_conv_id,
                &sender_id,
                &scope,
                &dept_id,
                project.as_deref(),
            )?
        {
            return Ok(result);
        }
        let Destination {
            agent_id: target_agent_id,
            job: target_job_code,
            depth: parent_depth,
            thread_only,
        } = resolve_reply_destination_tx(
            &tx,
            &req,
            &dept_id,
            &sender_id,
            existing_conv_id,
            &scope.actor_id,
        )?;
        let target_is_active = !thread_only
            && authorize_bot_tx(
                &tx,
                &dept_id,
                project.as_deref(),
                &target_agent_id,
                &scope.actor_id,
                true,
            )?;
        if target_agent_id == sender_id {
            return Err(BotRouterError::AttachmentError(
                "Sender Bot cannot message itself".to_string(),
            ));
        }

        let policy = resolve_collab_policy(&tx, &dept_id, &sender_job, &target_job_code)?;
        if !policy.allowed {
            return Err(BotRouterError::Unauthorized(format!(
                "collaboration_policy_denied: `{sender_job}` -> `{target_job_code}` is disabled in department `{dept_id}`"
            )));
        }
        if scope.is_service && !policy.allow_service_trigger {
            return Err(BotRouterError::Unauthorized(format!(
                "service_trigger_denied: headless service triggers are disabled for `{sender_job}` -> `{target_job_code}`"
            )));
        }
        if parent_depth > policy.max_depth {
            if let Some(cid) = existing_conv_id {
                let _ = tx.execute(
                    "UPDATE bot_conversations SET status = 'escalated', updated_at_ms = ?2 WHERE conversation_id = ?1",
                    params![cid, now_ms()],
                );
                tx.commit()
                    .map_err(|e| BotRouterError::Internal(e.to_string()))?;
            }
            return Err(BotRouterError::QuotaExceeded {
                kind: "conversation_depth".to_string(),
                current: parent_depth as usize,
                limit: policy.max_depth.max(0) as usize,
                detail: "Cross-bot delegation depth limit exceeded".to_string(),
            });
        }

        let now = now_ms();
        let (conversation_id, seq, budget_limit) = if let Some(cid) = existing_conv_id {
            let (c_dept, c_status, next_seq, used, limit, owner): (
                String,
                String,
                i64,
                i64,
                i64,
                String,
            ) = tx
                .query_row(
                    "SELECT c.department_id, c.status, c.next_seq, c.budget_used, c.budget_limit, d.owner_principal_id
                     FROM bot_conversations c JOIN departments d ON d.id = c.department_id
                     WHERE c.conversation_id = ?1",
                    [cid],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    },
                )
                .optional()
                .map_err(|e| BotRouterError::Internal(e.to_string()))?
                .ok_or_else(|| {
                    BotRouterError::TargetNotFound(format!("Conversation `{cid}` not found"))
                })?;
            if c_dept != dept_id {
                return Err(BotRouterError::Unauthorized(
                    "Cross-department conversation access denied".to_string(),
                ));
            }
            if c_status == "closed" {
                return Err(BotRouterError::AttachmentError(format!(
                    "Conversation `{cid}` is closed"
                )));
            }
            if c_status == "escalated" || used >= limit {
                tx.execute(
                    "UPDATE bot_conversations SET status = 'escalated', updated_at_ms = ?2 WHERE conversation_id = ?1",
                    params![cid, now],
                )
                .map_err(|e| BotRouterError::Internal(e.to_string()))?;
                tx.commit()
                    .map_err(|e| BotRouterError::Internal(e.to_string()))?;
                return Err(BotRouterError::QuotaExceeded {
                    kind: "conversation_budget".to_string(),
                    current: used.max(0) as usize,
                    limit: limit.max(0) as usize,
                    detail: format!(
                        "Conversation `{cid}` budget exhausted and escalated to `{owner}`"
                    ),
                });
            }
            (cid.to_string(), next_seq, limit)
        } else {
            let cid = format!("bconv_{}", &Uuid::new_v4().simple().to_string()[..14]);
            let title = format!("{sender_job} -> {target_job_code}");
            let limit = policy.max_turns_per_task.max(1);
            tx.execute(
                "INSERT INTO bot_conversations (
                    conversation_id, department_id, project_id, root_task_id, root_run_id,
                    title, status, next_seq, budget_used, budget_limit,
                    created_by_principal, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?9, ?3, ?4, ?5, 'open', 1, 0, ?6, ?7, ?8, ?8)",
                params![
                    cid,
                    dept_id,
                    req.task_id,
                    req.root_run_id,
                    title,
                    limit,
                    scope.actor_id,
                    now,
                    project,
                ],
            )
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
            (cid, 1, limit)
        };

        if session_agent_id.is_some() || scope.service_agent_id.is_some() {
            tx.execute(
                "INSERT INTO bot_conversation_members (conversation_id, agent_id, job_code, role, joined_at_ms, left_at_ms, visible_from_seq)
                 VALUES (?1, ?2, ?3, 'initiator', ?4, NULL, 1)
                 ON CONFLICT(conversation_id, agent_id) DO NOTHING",
                params![conversation_id, sender_id, sender_job, now],
            )
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        }
        if target_is_active {
            tx.execute(
            "INSERT INTO bot_conversation_members (conversation_id, agent_id, job_code, role, joined_at_ms, left_at_ms, visible_from_seq)
             VALUES (?1, ?2, ?3, 'participant', ?4, NULL, ?5)
             ON CONFLICT(conversation_id, agent_id) DO UPDATE SET left_at_ms = NULL,
                visible_from_seq=excluded.visible_from_seq,joined_at_ms=excluded.joined_at_ms
                WHERE bot_conversation_members.left_at_ms IS NOT NULL",
            params![conversation_id, target_agent_id, target_job_code, now, seq],
        )
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;
        }
        let mut pinned_artifacts: Vec<SharedArtifactRef> = Vec::new();
        let mut seen_entries: HashSet<String> = HashSet::new();
        for art in &req.artifacts {
            let lp = normalize_shared_logical_path(&art.path)?;
            let resolved: Option<(String, String, i64, String, i64, Option<String>, i64)> = if art
                .version
                > 0
            {
                tx.query_row(
                        "SELECT e.entry_id, e.department_id, v.version, v.digest, v.byte_size, v.commit_sha,
                                (e.revoked != 0 OR v.revoked != 0 OR COALESCE(v.expires_at_ms,9223372036854775807)<=?5)
                         FROM shared_entries e
                         JOIN shared_versions v ON v.entry_id = e.entry_id AND v.version = ?2
                         WHERE e.department_id = ?3 AND e.logical_path = ?1 AND NULLIF(e.project_id,'') IS ?4",
                        params![lp, art.version, dept_id,project,now],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(|e| BotRouterError::Internal(e.to_string()))?
            } else {
                tx.query_row(
                        "SELECT e.entry_id, e.department_id, v.version, v.digest, v.byte_size, v.commit_sha,
                                (e.revoked != 0 OR v.revoked != 0 OR COALESCE(v.expires_at_ms,9223372036854775807)<=?4)
                         FROM shared_entries e
                         JOIN shared_versions v ON v.entry_id = e.entry_id AND v.version = e.latest_version
                         WHERE e.department_id = ?2 AND e.logical_path = ?1 AND NULLIF(e.project_id,'') IS ?3",
                        params![lp, dept_id,project,now],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                                r.get(6)?,
                            ))
                        },
                    )
                    .optional()
                    .map_err(|e| BotRouterError::Internal(e.to_string()))?
            };
            let (entry_id, entry_dept, ver, digest, byte_size, commit_sha, revoked) = resolved
                .ok_or_else(|| {
                    BotRouterError::AttachmentError(format!(
                        "Referenced shared artifact `{lp}` not found"
                    ))
                })?;
            if revoked != 0 || entry_dept != dept_id {
                return Err(BotRouterError::AttachmentError(format!(
                    "Referenced shared artifact `{lp}` is unavailable or revoked"
                )));
            }
            let publisher: String = tx
                .query_row(
                    "SELECT publisher_id FROM shared_entries WHERE entry_id=?",
                    [&entry_id],
                    |r| r.get(0),
                )
                .map_err(storage)?;
            if !can_access_shared_entry(
                &tx,
                &scope,
                &dept_id,
                &entry_id,
                &publisher,
                session_agent_id.as_deref(),
            )? || (thread_only
                && !can_access_shared_entry(&tx, &scope, &dept_id, &entry_id, &publisher, None)?)
                || (!art.entry_id.is_empty() && art.entry_id != entry_id)
                || (!art.digest.is_empty() && art.digest != digest)
            {
                return Err(BotRouterError::Unauthorized(
                    "Attachment unavailable".into(),
                ));
            }
            if seen_entries.insert(format!("{entry_id}@{ver}")) {
                pinned_artifacts.push(SharedArtifactRef {
                    entry_id,
                    path: lp,
                    version: ver,
                    digest,
                    byte_size: byte_size.max(0) as u64,
                    commit_sha,
                });
            }
        }

        let message_id = format!("bmsg_{}", &Uuid::new_v4().simple().to_string()[..14]);
        let envelope = if req.kind == BotMessageKind::Result || req.dispute_kind==Some(ea_protocol::DisputeKind::EvidenceMismatch) {
            let evidence = ea_llm::Run::current()
                .map(|run| json!(run.evidence()))
                .unwrap_or(Value::Null);
            Some(
                json!(crate::evidence::envelope(
                    &evidence,
                    &Value::Null,
                    &req.body
                ))
                .to_string(),
            )
        } else {
            None
        };
        let body = envelope.as_deref().unwrap_or(&req.body);
        let payload_hash = sha256_hex(body.as_bytes());
        let delivery_id = format!("bdel_{}", &Uuid::new_v4().simple().to_string()[..14]);
        let delivery_status = if thread_only {
            "persisted"
        } else if target_is_active {
            "queued"
        } else {
            "needs_human_review"
        };
        let last_error = (!target_is_active).then_some("target_bot_archived");

        tx.execute(
            "INSERT INTO bot_messages (
                message_id, conversation_id, seq, sender_type, sender_id, sender_job_code,
                reply_to_message_id, kind, body, payload_ref, request_key, payload_hash, status,
                created_at_ms, expires_at_ms, action_required
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, ?11, 'persisted', ?12, NULL, ?13)",
            params![
                message_id,
                conversation_id,
                seq,
                sender_type,
                sender_id,
                sender_job,
                req.reply_to_message_id,
                kind_to_db(req.kind),
                body,
                req.request_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
                payload_hash,
                now,
                req.action_required.unwrap_or(false),
            ],
        )
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;

        tx.execute(
            "UPDATE bot_conversations
             SET next_seq = next_seq + 1, budget_used = budget_used + 1, budget_limit = ?2, updated_at_ms = ?3
             WHERE conversation_id = ?1",
            params![conversation_id, budget_limit, now],
        )
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;

        if let Some(identity) = identity {
            identity.register(
                &tx,
                existing_conv_id.is_none(),
                &conversation_id,
                &message_id,
                now,
            )?;
        }
        for art in &pinned_artifacts {
            tx.execute(
                "INSERT INTO message_artifacts (message_id, entry_id, version, digest, logical_path, byte_size)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    message_id,
                    art.entry_id,
                    art.version,
                    art.digest,
                    art.path,
                    art.byte_size as i64,
                ],
            )
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;

            if !target_is_active {
                continue;
            }
            for (sub_kind, sub_id) in [
                ("agent", &target_agent_id),
                ("conversation", &conversation_id),
            ] {
                tx.execute(
                    "INSERT INTO shared_grants (grant_id, entry_id, version, subject_kind, subject_id, permission, granted_by, expires_at_ms, revoked, created_at_ms)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'read', ?6, NULL, 0, ?7)",
                    params![
                        format!("sgr_{}", &Uuid::new_v4().simple().to_string()[..14]),
                        art.entry_id,
                        art.version,
                        sub_kind,
                        sub_id,
                        scope.actor_id,
                        now,
                    ],
                )
                .map_err(|e| BotRouterError::Internal(e.to_string()))?;
            }
        }

        if !thread_only {
            tx.execute(
                "INSERT INTO bot_deliveries (
                delivery_id, message_id, conversation_id, target_agent_id, target_job_code,
                caller_principal_id, depth, status, attempts, max_attempts, lease_epoch,
                lease_until_ms, run_id, worker_session_id, last_error, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, 3, 0, NULL, NULL, NULL, ?9, ?10, ?10)",
                params![
                    delivery_id,
                    message_id,
                    conversation_id,
                    target_agent_id,
                    target_job_code,
                    scope.actor_id,
                    parent_depth,
                    delivery_status,
                    last_error,
                    now,
                ],
            )
            .map_err(|e| BotRouterError::Internal(e.to_string()))?;

            if !target_is_active {
                let owner: String = tx
                    .query_row(
                        "SELECT owner_principal_id FROM departments WHERE id = ?1",
                        [&dept_id],
                        |r| r.get(0),
                    )
                    .unwrap_or_else(|_| scope.actor_id.clone());
                escalated_to_owner =
                    Some((owner, conversation_id.clone(), target_agent_id.clone()));
            }
        }
        let (root, work) = crate::collaboration::admit_message(
            &tx,
            &deployment_config,
            &req,
            &dept_id,
            project.as_deref(),
            &sender_id,
            &sender_job,
            &target_agent_id,
            &target_job_code,
            &message_id,
            target_is_active,
        )
        .map_err(|e| BotRouterError::Conflict {
            reason_code: e.to_string(),
        })?;
        let held=crate::collaboration::progress::message(&tx,&root,&work,&req,&message_id,&target_agent_id,target_is_active && !thread_only)
            .map_err(|e|BotRouterError::Conflict{reason_code:e.to_string()})?;
        let delivery_status=if held{"needs_human_review"}else{delivery_status};
        tx.commit().map_err(storage)?;

        BotMessageSendResult {
            collab_root_id: Some(root),
            work_id: Some(work),
            destination_kind: Some(if thread_only { "thread" } else { "bot" }.into()),
            conversation_id,
            message_id,
            seq,
            delivery_id: if thread_only {
                String::new()
            } else {
                delivery_id
            },
            target_agent_id,
            target_job_code,
            status: delivery_status.to_string(),
            deduplicated: false,
        }
    };

    if outcome.status=="needs_human_review" && let Some(root)=&outcome.collab_root_id{
        crate::collaboration::progress::notify(state,root).await;
    }
    if let Some((owner, cid, archived_bot)) = escalated_to_owner {
        let _ = state.notifications.insert(
            &owner,
            "bot_collab_needs_review",
            ea_protocol::NotificationPriority::Warning,
            "Bot collaboration needs review",
            &format!(
                "Message `{}` in conversation `{cid}` targeted non-active Bot `{archived_bot}`.",
                outcome.message_id
            ),
            Some(&archived_bot),
            None,
            None,
            None,
            None,
        );
    }

    let audit_session = if req.sender_session_id.is_empty() {
        outcome.conversation_id.as_str()
    } else {
        req.sender_session_id.as_str()
    };
    let _ = state.audit_store.record(
        audit_session,
        &scope.actor_id,
        "bot_conversation",
        &outcome.conversation_id,
        "message",
        &format!("sent {} to {}", outcome.message_id, outcome.target_agent_id),
    );
    if let Some(aid) = &session_agent_id {
        state.notify_agent_state_changed(aid, &["bot_conversations"]);
    }
    if !outcome.target_agent_id.is_empty() {
        state.notify_agent_state_changed(&outcome.target_agent_id, &["bot_conversations"]);
    }

    Ok(outcome)
}

pub async fn reply_bot_message(
    state: &Arc<GatewayState>,
    req: BotMessageReplyRequest,
) -> Result<BotMessageSendResult, BotRouterError> {
    send_bot_message(
        state,
        BotMessageSendRequest {
            dispute_kind:req.dispute_kind,
            payload_ref:None,
            sender_session_id: req.sender_session_id,
            sender_agent_id: req.sender_agent_id,
            sender_attempt_id: req.sender_attempt_id,
            caller_principal_id: req.caller_principal_id,
            target: String::new(),
            kind: req.kind,
            body: req.body,
            conversation_id: Some(req.conversation_id),
            reply_to_message_id: Some(req.reply_to_message_id),
            artifacts: req.artifacts,
            request_key: req.request_key,
            request_version: req.request_version,
            action_required: None,
            root_run_id: req.root_run_id,
            task_id: None,
        },
    )
    .await
}

/// Check the durable edge, including its current grants and department policy.
/// Callers doing admission or retry hold their own immediate transaction.
pub(crate) fn check_dispatch_tx(tx: &Connection, did: &str) -> Result<(), BotRouterError> {
    let denied = || BotRouterError::Unauthorized("Delivery authorization expired".into());
    if tx.prepare("SELECT 1 FROM bot_deliveries d JOIN bot_messages m USING(message_id) JOIN collab_escalations e ON e.root_id=m.collab_root_id WHERE delivery_id=?").map_err(storage)?.exists([did]).map_err(storage)?{
        return Err(denied())
    }
    let (dept,project,target,caller,src,dst,sender,kind,depth):(String,Option<String>,String,String,String,String,String,String,i64)=tx.query_row(
        "SELECT c.department_id,NULLIF(c.project_id,''),d.target_agent_id,d.caller_principal_id,
                m.sender_job_code,d.target_job_code,m.sender_id,m.sender_type,d.depth
         FROM bot_deliveries d JOIN bot_messages m USING(message_id)
         JOIN bot_conversations c ON c.conversation_id=d.conversation_id AND c.conversation_id=m.conversation_id
         JOIN department_bots b ON b.agent_id=d.target_agent_id AND b.job_code=d.target_job_code
         WHERE d.delivery_id=? AND c.status='open' AND (m.expires_at_ms IS NULL OR m.expires_at_ms>?)
         AND (m.sender_type IN ('human','principal') OR EXISTS(
             SELECT 1 FROM bot_conversation_members sm JOIN department_bots sb ON sb.agent_id=sm.agent_id
             WHERE sm.conversation_id=c.conversation_id AND sm.agent_id=m.sender_id AND sb.job_code=m.sender_job_code
             AND sm.left_at_ms IS NULL AND sm.visible_from_seq<=m.seq))
         AND NOT EXISTS(SELECT 1 FROM bot_conversation_members x WHERE x.conversation_id=c.conversation_id
             AND x.agent_id=d.target_agent_id AND (x.left_at_ms IS NOT NULL OR x.visible_from_seq>m.seq))
         AND NOT EXISTS(SELECT 1 FROM message_artifacts a LEFT JOIN shared_entries e USING(entry_id)
             LEFT JOIN shared_versions v ON v.entry_id=a.entry_id AND v.version=a.version
             WHERE a.message_id=d.message_id AND (e.revoked IS NOT 0 OR v.revoked IS NOT 0
             OR v.digest<>a.digest OR v.expires_at_ms<=? OR e.department_id<>c.department_id
             OR NULLIF(e.project_id,'') IS NOT NULLIF(c.project_id,'')))",
        params![did,now_ms(),now_ms()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?)))
        .optional().map_err(storage)?.ok_or_else(denied)?;
    authorize_bot_tx(tx, &dept, project.as_deref(), &target, &caller, false)?;
    if kind == "bot" {
        authorize_bot_tx(tx, &dept, project.as_deref(), &sender, &caller, false)?;
    } else if sender != caller {
        return Err(denied());
    }
    let policy = resolve_collab_policy(tx, &dept, &src, &dst)?;
    if !policy.allowed
        || (caller.starts_with("service:") && !policy.allow_service_trigger)
        || depth > policy.max_depth
    {
        return Err(denied());
    }
    Ok(())
}

fn retry_allowed_tx(
    tx: &Connection,
    did: &str,
    scope: &CallerScope,
) -> Result<bool, BotRouterError> {
    let (dept,caller,status,attempts,max,bound,reason):(String,String,String,i64,i64,bool,Option<String>)=tx.query_row(
        "SELECT c.department_id,d.caller_principal_id,d.status,d.attempts,d.max_attempts,
          d.run_id IS NOT NULL OR EXISTS(SELECT 1 FROM task_runs r WHERE r.source='delegation' AND r.request_key='bc_deliv_'||d.delivery_id),
          d.last_error FROM bot_deliveries d JOIN bot_conversations c USING(conversation_id) WHERE d.delivery_id=?",
        [did],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).map_err(storage)?;
    let operator:bool=tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM department_members m JOIN principals p ON p.id=m.principal_id
         WHERE m.principal_id=?1 AND m.department_id=?2 AND m.status='active'
         AND (m.principal_id=?3 OR m.role='admin' OR p.system_role='system_admin'))",
        params![scope.actor_id,dept,caller],|r|r.get(0)).map_err(storage)?;
    if !operator {
        return Ok(false);
    }
    if !projection::retryable(&status, attempts, max, bound, reason.as_deref()) {
        return Ok(false);
    }
    match check_dispatch_tx(tx, did) {
        Ok(()) => Ok(true),
        Err(BotRouterError::Unauthorized(_)) => Ok(false),
        Err(e) => Err(e),
    }
}

/// Reads a single Bot conversation thread including members, messages, pinned artifacts, and deliveries.
pub async fn read_bot_thread(
    state: &Arc<GatewayState>,
    req: BotThreadReadRequest,
) -> Result<BotConversationDetailView, BotRouterError> {
    let (_, dept, project) = resolve_session_context(
        state,
        &req.session_id,
        req.caller_agent_id.as_deref(),
        &req.caller_principal_id,
        false,
    )?;
    let scope = resolve_caller_scope(
        state,
        &req.caller_principal_id,
        req.caller_agent_id.as_deref(),
    )?;

    let mut db = state.departments.database();
    let conn = db.transaction().map_err(storage)?;
    let mut conversation: BotConversationView = conn
        .query_row(
            "SELECT conversation_id, department_id, project_id, root_task_id, root_run_id,
                    title, status, next_seq, budget_used, budget_limit,
                    created_at_ms, updated_at_ms
             FROM bot_conversations WHERE conversation_id = ?1",
            [&req.conversation_id],
            |r| {
                Ok(BotConversationView {
                    conversation_id: r.get(0)?,
                    department_id: r.get(1)?,
                    project_id: r.get(2)?,
                    root_task_id: r.get(3)?,
                    root_run_id: r.get(4)?,
                    title: r.get(5)?,
                    status: r.get(6)?,
                    next_seq: r.get(7)?,
                    members: Vec::new(),
                    message_count: 0,
                    budget_used: r.get(8)?,
                    budget_limit: r.get(9)?,
                    created_at_ms: r.get(10)?,
                    updated_at_ms: r.get(11)?,
                })
            },
        )
        .optional()
        .map_err(|e| BotRouterError::Internal(e.to_string()))?
        .ok_or_else(|| {
            BotRouterError::TargetNotFound(format!(
                "Conversation `{}` not found",
                req.conversation_id
            ))
        })?;

    if !scope.allows_department(&conversation.department_id)
        || dept
            .as_ref()
            .is_some_and(|d| d != &conversation.department_id)
        || conversation.project_id.as_deref().filter(|v| !v.is_empty()) != project.as_deref()
    {
        return Err(BotRouterError::TargetNotFound(
            "Conversation unavailable".to_string(),
        ));
    }

    let members = conn
        .prepare(
            "SELECT agent_id, job_code, role, joined_at_ms, left_at_ms, visible_from_seq
             FROM bot_conversation_members
             WHERE conversation_id = ?1 AND left_at_ms IS NULL
             ORDER BY joined_at_ms ASC",
        )
        .map_err(|e| BotRouterError::Internal(e.to_string()))?
        .query_map([&req.conversation_id], |r| {
            Ok(BotConversationMemberView {
                agent_id: r.get(0)?,
                job_code: r.get(1)?,
                role: r.get(2)?,
                joined_at_ms: r.get(3)?,
                left_at_ms: r.get(4)?,
                visible_from_seq: r.get(5)?,
            })
        })
        .map_err(|e| BotRouterError::Internal(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;

    let viewer = req
        .caller_agent_id
        .as_deref()
        .or(scope.service_agent_id.as_deref());
    let visible_from = if let Some(agent) = viewer {
        authorize_bot_tx(
            &conn,
            &conversation.department_id,
            project.as_deref(),
            agent,
            &scope.actor_id,
            false,
        )?;
        members
            .iter()
            .find(|m| m.agent_id == agent)
            .ok_or_else(|| BotRouterError::TargetNotFound("Conversation unavailable".into()))?
            .visible_from_seq
    } else {
        1
    };
    let limit = req.limit.unwrap_or(100).clamp(1, 500) as i64;
    let after_seq = req
        .after_seq
        .unwrap_or(0)
        .max(visible_from.saturating_sub(1));
    conversation.members = members;
    conversation.message_count = conn
        .query_row(
            "SELECT count(*) FROM bot_messages WHERE conversation_id=? AND seq>?",
            params![req.conversation_id, after_seq],
            |r| r.get(0),
        )
        .map_err(storage)?;
    let last_seq:i64=conn.query_row("SELECT COALESCE(MAX(seq),0) FROM (SELECT seq FROM bot_messages WHERE conversation_id=? AND seq>? ORDER BY seq LIMIT ?)",
        params![req.conversation_id,after_seq,limit],|r|r.get(0)).map_err(storage)?;

    let mut artifact_map: HashMap<String, Vec<SharedArtifactRef>> = HashMap::new();
    let art_rows = conn
        .prepare(
            "SELECT ma.message_id, ma.entry_id, ma.logical_path, ma.version, ma.digest, ma.byte_size, v.commit_sha
             FROM message_artifacts ma
             JOIN bot_messages m ON m.message_id = ma.message_id
             LEFT JOIN shared_versions v ON v.entry_id = ma.entry_id AND v.version = ma.version
             WHERE m.conversation_id = ?1 AND m.seq>?2 AND m.seq<=?3
             ORDER BY ma.logical_path ASC, ma.version DESC",
        )
        .map_err(|e| BotRouterError::Internal(e.to_string()))?
        .query_map(params![req.conversation_id,after_seq,last_seq], |r| {
            Ok((
                r.get::<_, String>(0)?,
                SharedArtifactRef {
                    entry_id: r.get(1)?,
                    path: r.get(2)?,
                    version: r.get(3)?,
                    digest: r.get(4)?,
                    byte_size: r.get::<_, i64>(5)?.max(0) as u64,
                    commit_sha: r.get(6)?,
                },
            ))
        })
        .map_err(|e| BotRouterError::Internal(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;
    for (mid, aref) in art_rows {
        artifact_map.entry(mid).or_default().push(aref);
    }

    let mut messages = conn
        .prepare(
            "SELECT message_id, conversation_id, seq, sender_type, sender_id, sender_job_code,
                    reply_to_message_id, kind, body, request_key, status, created_at_ms, expires_at_ms, dispute_kind
             FROM bot_messages
             WHERE conversation_id = ?1 AND seq > ?2
             ORDER BY seq ASC LIMIT ?3",
        )
        .map_err(|e| BotRouterError::Internal(e.to_string()))?
        .query_map(params![req.conversation_id, after_seq, limit], |r| {
            let mid: String = r.get(0)?;
            let kind_str: String = r.get(7)?;
            Ok(BotConversationMessageView {
                dispute_kind:r.get::<_,Option<String>>(13)?.and_then(|v|serde_json::from_value(json!(v)).ok()),
                artifacts: Vec::new(),
                message_id: mid,
                conversation_id: r.get(1)?,
                seq: r.get(2)?,
                sender_type: r.get(3)?,
                sender_id: r.get(4)?,
                sender_job_code: r.get(5)?,
                reply_to_message_id: r.get(6)?,
                kind: kind_from_db(&kind_str),
                body: r.get(8)?,
                request_key: r.get(9)?,
                status: r.get(10)?,
                created_at_ms: r.get(11)?,
                expires_at_ms: r.get(12)?,
            })
        })
        .map_err(|e| BotRouterError::Internal(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| BotRouterError::Internal(e.to_string()))?;

    for msg in &mut messages {
        if let Some(list) = artifact_map.remove(&msg.message_id) {
            msg.artifacts = list;
        }
    }

    let mut deliveries=conn.prepare(
        "SELECT d.delivery_id,d.message_id,d.conversation_id,d.target_agent_id,d.target_job_code,
            d.status,d.attempts,d.max_attempts,d.lease_epoch,d.run_id,d.last_error,d.created_at_ms,d.updated_at_ms,
            d.caller_principal_id,r.state,r.revision,r.result_json,
            (m.kind IN ('notice','result') AND NOT m.action_required)
         FROM bot_deliveries d JOIN bot_messages m USING(message_id,conversation_id)
         JOIN bot_conversations c USING(conversation_id)
         LEFT JOIN task_runs r ON r.run_id=d.run_id AND r.requester_id=d.caller_principal_id
            AND r.session_id=d.worker_session_id AND r.agent_id=d.target_agent_id
            AND r.source='delegation' AND r.request_key='bc_deliv_'||d.delivery_id
            AND r.department_id=c.department_id AND NULLIF(r.project_id,'') IS NULLIF(c.project_id,'')
         WHERE m.conversation_id=? AND m.seq>? AND m.seq<=? ORDER BY m.seq").map_err(storage)?
        .query_map(params![req.conversation_id,after_seq,last_seq],|r|{
            let caller:String=r.get(13)?;
            let run_id:Option<String>=r.get(9)?;
            let status:String=r.get(5)?;
            let error:Option<String>=r.get(10)?;
            let visible=scope.actor_id==caller && viewer.is_none();
            let projected=projection::project(r.get::<_,Option<String>>(14)?.as_deref(),r.get::<_,Option<String>>(16)?.as_deref(),run_id.is_some());
            let reason=error.as_deref().filter(|s|matches!(*s,"target_bot_archived"|"transport_failed"|"binding_conflict"|"target_bot_missing"|"policy_block"|"spec_ambiguity"|"no_progress_ceremony_loop"|"approval_storm_throttled"));
            let verification=if run_id.is_none() && status=="completed" && r.get::<_,bool>(17)? {"not_required"}
                else if run_id.is_none() && !matches!(status.as_str(),"queued"|"processing") {"unknown"}else{projected.verification};
            Ok(BotDeliveryReceiptView{
                delivery_id:r.get(0)?, message_id:r.get(1)?,conversation_id:r.get(2)?,target_agent_id:r.get(3)?,target_job_code:r.get(4)?,
                status,attempts:r.get(6)?,max_attempts:r.get(7)?,lease_epoch:r.get(8)?,
                run_id:if visible {run_id}else{None},last_error:reason.map(str::to_owned),
                created_at_ms:r.get(11)?,updated_at_ms:r.get(12)?,
                run_state:if visible{projected.state}else{None},
                run_revision:if visible{r.get(15)?}else{None},
                verification_status:visible.then(||verification.to_owned()),
                reason_code:if visible {projected.reason.or(reason).map(str::to_owned)}else{None},
                can_retry:Some(false),
            })
        }).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
    if viewer.is_none() {
        for d in &mut deliveries {
            if matches!(
                d.status.as_str(),
                "failed" | "dead_letter" | "needs_human_review"
            ) && d.run_id.is_none()
            {
                d.can_retry = Some(retry_allowed_tx(&conn, &d.delivery_id, &scope)?);
            }
        }
    }

    Ok(BotConversationDetailView {
        conversation,
        messages,
        deliveries,
    })
}

/// Only unaccepted deliveries return to the inbox. The queue owns accepted work.
pub fn recover_bot_deliveries_on_startup(state: &GatewayState) -> anyhow::Result<usize> {
    projection::reconcile_pending(state)?;
    let conn = state.departments.database();
    let changed = conn.execute(
        "UPDATE bot_deliveries
         SET status = 'queued', lease_until_ms = NULL, updated_at_ms = ?1
         WHERE status = 'processing' AND run_id IS NULL AND NOT EXISTS(
            SELECT 1 FROM task_runs r WHERE r.source='delegation' AND r.request_key='bc_deliv_'||bot_deliveries.delivery_id)",
        [now_ms()],
    )?;
    Ok(changed)
}

#[derive(Debug, Clone)]
struct ClaimedDelivery {
    delivery_id: String,
    message_id: String,
    conversation_id: String,
    department_id: String,
    target_agent_id: String,
    caller_principal_id: String,
    lease_epoch: i64,
    attempts: i64,
    max_attempts: i64,
    sender_id: String,
    sender_job_code: String,
    kind: String,
    informational: bool,
    body: String,
    reply_to_message_id: Option<String>,
    project_id: Option<String>,
    existing_worker_session_id: Option<String>,
    artifacts: Vec<(String, i64)>,
}

fn release_busy_delivery(state: &GatewayState, delivery_id: &str, lease_epoch: i64) {
    let conn = state.departments.database();
    let _ = conn.execute(
        "UPDATE bot_deliveries
         SET status = 'queued',
             attempts = CASE WHEN attempts > 0 THEN attempts - 1 ELSE 0 END,
             lease_until_ms = NULL,
             updated_at_ms = ?3
         WHERE delivery_id = ?1 AND lease_epoch = ?2 AND status = 'processing' AND run_id IS NULL",
        params![delivery_id, lease_epoch, now_ms()],
    );
}

fn finish_delivery_status(
    state: &GatewayState,
    delivery_id: &str,
    lease_epoch: i64,
    new_status: &str,
    last_error: Option<&str>,
) {
    let conn = state.departments.database();
    let _ = conn.execute(
        "UPDATE bot_deliveries
         SET status = ?3, lease_until_ms = NULL, last_error = ?4, updated_at_ms = ?5
         WHERE delivery_id = ?1 AND lease_epoch = ?2 AND status = 'processing' AND run_id IS NULL",
        params![delivery_id, lease_epoch, new_status, last_error, now_ms()],
    );
}

async fn watch_delivery_turn(
    state: Arc<GatewayState>,
    delivery_id: String,
    target_agent_id: String,
    lease_epoch: i64,
    mut rx: broadcast::Receiver<Event>,
) {
    let mut active = None;
    let key = format!("bc_deliv_{delivery_id}");
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(300);
    let mut renew = tokio::time::interval(std::time::Duration::from_millis(
        DEFAULT_LEASE_MS as u64 / 3,
    ));
    loop {
        tokio::select! {
            _=tokio::time::sleep_until(deadline)=>break,
            _=renew.tick()=>{
                let now=now_ms();
                if state.departments.database().execute("UPDATE bot_deliveries SET lease_until_ms=?3,updated_at_ms=?4
                    WHERE delivery_id=?1 AND lease_epoch=?2 AND status='processing' AND run_id IS NOT NULL",
                    params![delivery_id,lease_epoch,now+DEFAULT_LEASE_MS,now])!=Ok(1){break}
            }
            event=rx.recv()=>match event {
                Ok(Event{msg:EventMsg::TurnStarted{client_turn_id:Some(k),turn_id,..},..}) if k==key=>active=Some(turn_id),
                Ok(Event{msg:EventMsg::TurnCompleted{turn_id,..},..})
                |Ok(Event{msg:EventMsg::Error{..},turn_id:Some(turn_id),..}) if active.as_ref()==Some(&turn_id)=>{
                    // The queue may persist the result just after the broadcast.
                    for delay in [0,10,50,200] {
                        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                        if matches!(projection::observe(&state,&delivery_id,lease_epoch),Ok(true)){
                            state.notify_agent_state_changed(&target_agent_id,&["bot_conversations"]);
                            return
                        }
                    }
                }
                Err(broadcast::error::RecvError::Closed)=>break,
                Err(broadcast::error::RecvError::Lagged(_))=>{let _=projection::observe(&state,&delivery_id,lease_epoch);}
                _=>{}
            }
        }
    }
    let _ = projection::observe(&state, &delivery_id, lease_epoch);
    state.notify_agent_state_changed(&target_agent_id, &["bot_conversations"]);
}

/// Claims due queued Bot inbox deliveries and dispatches them to isolated worker sessions.
pub async fn drain_bot_deliveries_once(state: &Arc<GatewayState>) -> usize {
    if state.is_draining() {
        return 0;
    }
    if let Err(error) = crate::collaboration::reconcile(state) {
        tracing::warn!(%error,"Collaboration reconciliation failed");
        return 0;
    }
    if let Err(error) = projection::reconcile_pending(state) {
        tracing::warn!(%error,"Inbox reconciliation failed");
        return 0;
    }
    let claimed: Vec<ClaimedDelivery> = {
        let now = now_ms();
        let mut conn = state.departments.database();
        let Ok(tx) = conn.transaction_with_behavior(TransactionBehavior::Immediate) else {
            return 0;
        };

        let _ = tx.execute(
            "UPDATE bot_deliveries
             SET status = 'dead_letter', lease_until_ms = NULL, updated_at_ms = ?1
             WHERE (status = 'queued' OR (status = 'processing' AND lease_until_ms IS NOT NULL AND lease_until_ms < ?1))
               AND attempts >= max_attempts AND run_id IS NULL
               AND NOT EXISTS(SELECT 1 FROM task_runs r WHERE r.source='delegation' AND r.request_key='bc_deliv_'||bot_deliveries.delivery_id)",
            [now],
        );

        let Ok(mut stmt) = tx.prepare(
            "SELECT d.delivery_id, d.message_id, d.conversation_id, c.department_id,
                    d.target_agent_id, d.caller_principal_id, d.lease_epoch, d.attempts,
                    d.max_attempts, m.sender_id, m.sender_job_code, m.kind, m.body,
                    m.reply_to_message_id, NULLIF(c.project_id,''), (m.kind IN ('notice','result') AND NOT m.action_required)
             FROM bot_deliveries d
             JOIN bot_messages m ON m.message_id = d.message_id
             JOIN bot_conversations c ON c.conversation_id = d.conversation_id
             WHERE c.status = 'open'
               AND (d.status = 'queued' OR (d.status = 'processing' AND d.lease_until_ms IS NOT NULL AND d.lease_until_ms < ?1))
               AND d.attempts < d.max_attempts AND d.run_id IS NULL
               AND NOT EXISTS(SELECT 1 FROM task_runs r WHERE r.source='delegation' AND r.request_key='bc_deliv_'||d.delivery_id)
             ORDER BY d.created_at_ms ASC
             LIMIT ?2",
        ) else {
            return 0;
        };

        let Ok(rows) = stmt.query_map(params![now, MAX_DRAIN_BATCH as i64], |r| {
            Ok(ClaimedDelivery {
                delivery_id: r.get(0)?,
                message_id: r.get(1)?,
                conversation_id: r.get(2)?,
                department_id: r.get(3)?,
                target_agent_id: r.get(4)?,
                caller_principal_id: r.get(5)?,
                lease_epoch: r.get::<_, i64>(6)? + 1,
                attempts: r.get::<_, i64>(7)? + 1,
                max_attempts: r.get(8)?,
                sender_id: r.get(9)?,
                sender_job_code: r.get(10)?,
                kind: r.get(11)?,
                body: r.get(12)?,
                reply_to_message_id: r.get(13)?,
                project_id: r.get(14)?,
                informational: r.get(15)?,
                existing_worker_session_id: None,
                artifacts: Vec::new(),
            })
        }) else {
            return 0;
        };
        let mut list = rows.filter_map(Result::ok).collect::<Vec<_>>();
        drop(stmt);

        for item in &mut list {
            if state.is_draining()
                || tx.execute(
                    "UPDATE bot_deliveries
                 SET status = 'processing', lease_epoch = ?2, lease_until_ms = ?3,
                     attempts = ?4, updated_at_ms = ?5
                 WHERE delivery_id = ?1 AND run_id IS NULL",
                    params![
                        item.delivery_id,
                        item.lease_epoch,
                        now + DEFAULT_LEASE_MS,
                        item.attempts,
                        now,
                    ],
                ) != Ok(1)
            {
                return 0;
            }
            if item.informational {
                let (status, reason) = if check_dispatch_tx(&tx, &item.delivery_id).is_ok() {
                    ("completed", None)
                } else {
                    ("needs_human_review", Some("authorization_changed"))
                };
                // The delivery itself is the durable structured receipt for the conversation.
                if tx.execute("UPDATE bot_deliveries SET status=?,last_error=?,lease_until_ms=NULL
                    WHERE delivery_id=? AND lease_epoch=? AND status='processing' AND run_id IS NULL",
                    params![status,reason,item.delivery_id,item.lease_epoch]) != Ok(1) {
                    return 0;
                }
                continue;
            }
            item.existing_worker_session_id = tx
                .query_row(
                    "SELECT worker_session_id FROM bot_deliveries
                     WHERE conversation_id = ?1 AND target_agent_id = ?2
                       AND caller_principal_id = ?3 AND worker_session_id IS NOT NULL AND worker_session_id != ''
                     ORDER BY (delivery_id=?4) DESC, updated_at_ms DESC LIMIT 1",
                    params![item.conversation_id, item.target_agent_id,item.caller_principal_id,item.delivery_id],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten();
            if let Ok(mut astmt) = tx.prepare(
                "SELECT logical_path, version FROM message_artifacts WHERE message_id = ?1 ORDER BY logical_path ASC",
            ) && let Ok(arows) = astmt.query_map([&item.message_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            }) {
                item.artifacts = arows.filter_map(Result::ok).collect();
            }
        }
        if tx.commit().is_err() {
            return 0;
        }
        list
    };

    let mut dispatched = 0usize;
    for item in claimed {
        if item.informational {
            state.notify_agent_state_changed(&item.target_agent_id, &["bot_conversations"]);
            if item.sender_id != item.caller_principal_id {
                state.notify_agent_state_changed(&item.sender_id, &["bot_conversations"]);
            }
            continue;
        }
        let target_still_active = {
            let conn = state.departments.database();
            conn.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM departments d
                    JOIN department_bots b ON b.department_id = d.id AND b.status = 'active'
                    WHERE d.id = ?1 AND d.status = 'active' AND b.agent_id = ?2
                )",
                params![item.department_id, item.target_agent_id],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
        };
        if !target_still_active {
            finish_delivery_status(
                state,
                &item.delivery_id,
                item.lease_epoch,
                "needs_human_review",
                Some("target_bot_archived"),
            );
            continue;
        }

        if check_dispatch_tx(&state.departments.database(), &item.delivery_id).is_err() {
            finish_delivery_status(
                state,
                &item.delivery_id,
                item.lease_epoch,
                "needs_human_review",
                Some("authorization_changed"),
            );
            continue;
        }
        let target_profile = match state.agent_store.get(&item.target_agent_id) {
            Ok(Some(profile)) => profile,
            _ => {
                finish_delivery_status(
                    state,
                    &item.delivery_id,
                    item.lease_epoch,
                    "needs_human_review",
                    Some("target_bot_missing"),
                );
                continue;
            }
        };

        let existing_handle = match &item.existing_worker_session_id {
            Some(sid) => state.ensure_session_loaded(sid).await,
            None => None,
        };
        let target_handle = if let Some(h) = existing_handle {
            h
        } else {
            let meta = match state
                .create_session_for_agent_with_prefix(
                    Some(format!(
                        "Collab · {} ({})",
                        target_profile.name, item.conversation_id
                    )),
                    None,
                    None,
                    None,
                    None,
                    Some(target_profile.id.clone()),
                    Some(item.caller_principal_id.clone()),
                    None,
                    Some("bcw_"),
                    item.project_id.clone(),
                )
                .await
            {
                Ok(m) => m,
                Err(err) => {
                    tracing::warn!(%err, "Inbox session creation failed");
                    let next_status = if item.attempts >= item.max_attempts {
                        "dead_letter"
                    } else {
                        "failed"
                    };
                    finish_delivery_status(
                        state,
                        &item.delivery_id,
                        item.lease_epoch,
                        next_status,
                        Some("transport_failed"),
                    );
                    continue;
                }
            };
            match state.ensure_session_loaded(&meta.session_id).await {
                Some(h) => h,
                None => {
                    finish_delivery_status(
                        state,
                        &item.delivery_id,
                        item.lease_epoch,
                        "queued",
                        Some("worker session failed to load"),
                    );
                    continue;
                }
            }
        };

        let worker = target_handle.meta.lock().clone();
        if worker.project_id != item.project_id
            || worker.agent_id.as_ref() != Some(&item.target_agent_id)
            || worker.caller_id.as_ref() != Some(&item.caller_principal_id)
            || !state.project_access(&worker, &item.caller_principal_id, false)
        {
            finish_delivery_status(
                state,
                &item.delivery_id,
                item.lease_epoch,
                "dead_letter",
                Some("Worker scope mismatch"),
            );
            continue;
        }
        let worker_sid = worker.session_id;
        {
            let conn = state.departments.database();
            if conn.execute(
                "UPDATE bot_deliveries SET worker_session_id = ?2, updated_at_ms = ?3 WHERE delivery_id = ?1 AND status='processing' AND lease_epoch=?4 AND lease_until_ms>?3",
                params![item.delivery_id, worker_sid, now_ms(),item.lease_epoch],
            )!=Ok(1){continue;}
        }

        let client_turn_id = format!("bc_deliv_{}", item.delivery_id);
        if state.is_draining() || target_handle.is_turn_active() {
            release_busy_delivery(state, &item.delivery_id, item.lease_epoch);
            continue;
        }

        let artifact_block = if item.artifacts.is_empty() {
            String::new()
        } else {
            let lines = item
                .artifacts
                .iter()
                .map(|(lp, ver)| format!("- `{lp}` (pinned version v{ver})"))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                "\nAttached shared deliverables:\n{lines}\nUse `read_file` or `shared_read` on the logical path above to inspect exact contents."
            )
        };

        let instruction = format!(
            "When finished, reply in this same conversation using `bot_message_reply` with conversation_id `{}` and reply_to_message_id `{}`.",
            item.conversation_id, item.message_id
        );
        let inbox_prompt = format!(
            "[Bot Inbox Message]\nconversation_id: {}\nmessage_id: {}\nsender: {} (job: {})\nkind: {}\n{}\n\nMessage:\n{}{}\n\n{instruction}",
            item.conversation_id,
            item.message_id,
            item.sender_id,
            item.sender_job_code,
            item.kind,
            item.reply_to_message_id
                .as_deref()
                .map(|r| format!("reply_to_message_id: {r}"))
                .unwrap_or_default(),
            item.body,
            artifact_block,
        );

        let rx = target_handle.subscribe();
        let caller = state
            .agent_store
            .resolve_principal(&item.caller_principal_id);
        let submission = Submission {
            id: format!("bc_sub_{}", Uuid::new_v4().simple()),
            session_id: worker_sid.clone(),
            op: Op::UserTurn {
                prompt: inbox_prompt,
                author: None,
                mentioned_agent_ids: Vec::new(),
                reply_to_seq: None,
                attachments: Vec::new(),
                client_turn_id: Some(client_turn_id.clone()),
                display_text: None,
                initiator: Some("bot_delegation".to_string()),
                delivery_mode: None,
                in_reply_to_message_id: Some(item.message_id.clone()),
                client_stream_id: None,
                client_seq: None,
                pending_attachments: Vec::new(),
            },
        };

        let admission = projection::InboxAdmission {
            delivery_id: &item.delivery_id,
            worker_session_id: &worker_sid,
            lease_epoch: item.lease_epoch,
            target_agent_id: &item.target_agent_id,
            message_id: &item.message_id,
        };
        let child_run = ea_llm::Run::child(ea_llm::Purpose::Delegation);
        let submit_res = child_run.enter(|| {
            state.team_bot_queues.submit_inner_with_ids(
                state,
                &target_profile,
                &target_handle,
                &caller,
                submission,
                None,
                None,
                None,
                Some(&admission),
                None,
            )
        });
        if let Err(err) = submit_res {
            tracing::warn!(%err,"Inbox admission rejected");
            finish_delivery_status(
                state,
                &item.delivery_id,
                item.lease_epoch,
                "needs_human_review",
                Some("admission_failed"),
            );
            continue;
        }
        tokio::spawn(watch_delivery_turn(
            state.clone(),
            item.delivery_id,
            item.target_agent_id,
            item.lease_epoch,
            rx,
        ));
        dispatched += 1;
    }

    dispatched
}

// ---------------------------------------------------------------------------
// HTTP Handlers & Routes
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ConversationListQuery {
    #[serde(default)]
    session_id: String,
    department_id: Option<String>,
    agent_id: Option<String>,
}

#[derive(Deserialize)]
struct SharedListQuery {
    #[serde(default)]
    session_id: String,
    prefix: Option<String>,
    conversation_id: Option<String>,
    task_id: Option<String>,
}

#[derive(Deserialize)]
struct SharedReadQuery {
    #[serde(default)]
    session_id: String,
    version: Option<i64>,
    conversation_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HttpSendMessageReq {
    dispute_kind:Option<ea_protocol::DisputeKind>,
    payload_ref:Option<Value>,
    #[serde(default)]
    session_id: String,
    conversation_id: Option<String>,
    target: Option<String>,
    target_agent_id: Option<String>,
    target_job_code: Option<String>,
    kind: Option<BotMessageKind>,
    body: String,
    reply_to_message_id: Option<String>,
    #[serde(default)]
    artifacts: Vec<SharedArtifactRef>,
    task_id: Option<String>,
    request_key: Option<String>,
    request_version: Option<u8>,
    action_required: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HttpPublishSharedReq {
    #[serde(default)]
    session_id: String,
    logical_path: String,
    content: String,
    expected_version: Option<i64>,
    commit_sha: Option<String>,
    conversation_id: Option<String>,
    task_id: Option<String>,
    #[serde(default)]
    recipient_agent_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HttpRevokeSharedReq {
    #[serde(default)]
    session_id: String,
    version: Option<i64>,
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HttpPutCollabPoliciesReq {
    policies: Vec<BotCollabPolicyInput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BotCollabPolicyInput {
    source_job_code: String,
    target_job_code: String,
    allowed: bool,
    allow_service_trigger: bool,
    max_turns_per_task: i64,
    max_depth: i64,
    max_fanout: i64,
    max_tokens_per_task: i64,
}

fn map_bot_err(err: BotRouterError) -> HttpFailure {
    match &err {
        BotRouterError::Unauthorized(_) => http_err(StatusCode::FORBIDDEN, err.to_string()),
        BotRouterError::TargetNotFound(_) => http_err(StatusCode::NOT_FOUND, err.to_string()),
        BotRouterError::QuotaExceeded { .. } => {
            http_err(StatusCode::TOO_MANY_REQUESTS, err.to_string())
        }
        BotRouterError::AttachmentError(msg)
            if msg.contains("409") || msg.contains("version_conflict") =>
        {
            http_err(StatusCode::CONFLICT, err.to_string())
        }
        BotRouterError::AttachmentError(msg)
            if msg.contains("unavailable") || msg.contains("revoked") =>
        {
            http_err(StatusCode::NOT_FOUND, err.to_string())
        }
        BotRouterError::AttachmentError(_) => http_err(StatusCode::BAD_REQUEST, err.to_string()),
        BotRouterError::Conflict { .. } | BotRouterError::TargetBusy(_) => {
            http_err(StatusCode::CONFLICT, err.to_string())
        }
        BotRouterError::Timeout(_) => http_err(StatusCode::GATEWAY_TIMEOUT, err.to_string()),
        BotRouterError::Internal(_) => http_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()),
    }
}

async fn list_conversations_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<ConversationListQuery>,
) -> Result<Json<Vec<BotConversationView>>, HttpFailure> {
    let actor = signed(&state, &headers)?;
    let (_, dept, project) = resolve_session_context(&state, &q.session_id, None, &actor.id, false)
        .map_err(map_bot_err)?;
    let scope = resolve_caller_scope(&state, &actor.id, None).map_err(map_bot_err)?;
    let conn = state.departments.database();
    let mut rows = conn
        .prepare(
            "SELECT c.conversation_id, c.department_id, c.project_id, c.root_task_id, c.root_run_id,
                    c.title, c.status, c.next_seq, c.budget_used, c.budget_limit,
                    c.created_at_ms, c.updated_at_ms,
                    (SELECT count(*) FROM bot_messages m WHERE m.conversation_id = c.conversation_id)
             FROM bot_conversations c
             ORDER BY c.updated_at_ms DESC",
        )
        .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .query_map([], |r| {
            Ok(BotConversationView {
                conversation_id: r.get(0)?,
                department_id: r.get(1)?,
                project_id: r.get(2)?,
                root_task_id: r.get(3)?,
                root_run_id: r.get(4)?,
                title: r.get(5)?,
                status: r.get(6)?,
                next_seq: r.get(7)?,
                members: Vec::new(),
                budget_used: r.get(8)?,
                budget_limit: r.get(9)?,
                created_at_ms: r.get(10)?,
                updated_at_ms: r.get(11)?,
                message_count: r.get(12)?,
            })
        })
        .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let mut out = Vec::new();
    for mut conv in rows.drain(..) {
        if conv.project_id.as_deref().filter(|p| !p.is_empty()) != project.as_deref()
            || dept.as_ref().is_some_and(|d| d != &conv.department_id)
        {
            continue;
        }
        if !scope.allows_department(&conv.department_id) {
            continue;
        }
        if let Some(d) = q.department_id.as_deref().filter(|s| !s.is_empty())
            && conv.department_id != d
        {
            continue;
        }
        conv.members = conn
            .prepare(
                "SELECT agent_id, job_code, role, joined_at_ms, left_at_ms, visible_from_seq
                 FROM bot_conversation_members
                 WHERE conversation_id = ?1 AND left_at_ms IS NULL
                 ORDER BY joined_at_ms ASC",
            )
            .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .query_map([&conv.conversation_id], |r| {
                Ok(BotConversationMemberView {
                    agent_id: r.get(0)?,
                    job_code: r.get(1)?,
                    role: r.get(2)?,
                    joined_at_ms: r.get(3)?,
                    left_at_ms: r.get(4)?,
                    visible_from_seq: r.get(5)?,
                })
            })
            .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        if let Some(aid) = q.agent_id.as_deref().filter(|s| !s.is_empty())
            && !conv.members.iter().any(|m| m.agent_id == aid)
        {
            continue;
        }
        out.push(conv);
    }
    Ok(Json(out))
}

async fn get_conversation_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<ConversationListQuery>,
) -> Result<Json<BotConversationDetailView>, HttpFailure> {
    let actor = signed(&state, &headers)?;
    let detail = read_bot_thread(
        &state,
        BotThreadReadRequest {
            session_id: q.session_id,
            caller_principal_id: actor.id,
            caller_agent_id: None,
            conversation_id: id,
            after_seq: None,
            limit: Some(200),
        },
    )
    .await
    .map_err(map_bot_err)?;
    Ok(Json(detail))
}

async fn post_conversation_message_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<HttpSendMessageReq>,
) -> Result<Json<BotMessageSendResult>, HttpFailure> {
    let actor = signed(&state, &headers)?;
    if let Some(cid) = req
        .conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && ((id == "_new" && req.request_version == Some(2)) || (id != "_new" && cid != id))
    {
        return Err(http_err(
            StatusCode::BAD_REQUEST,
            "Conflicting conversation ID",
        ));
    }
    let mut selectors = [req.target, req.target_agent_id, req.target_job_code]
        .into_iter()
        .flatten();
    let target = selectors.next().unwrap_or_default();
    if selectors.any(|s| s.trim() != target.trim()) {
        return Err(http_err(
            StatusCode::BAD_REQUEST,
            "Conflicting target selectors",
        ));
    }
    let res = send_bot_message(
        &state,
        BotMessageSendRequest {
            sender_session_id: req.session_id,
            sender_agent_id: None,
            dispute_kind:req.dispute_kind,
            payload_ref:req.payload_ref,
            sender_attempt_id: format!("http_{}", Uuid::new_v4().simple()),
            caller_principal_id: actor.id,
            target,
            kind: req.kind.unwrap_or(BotMessageKind::Notice),
            body: req.body,
            conversation_id: if id == "_new" {
                req.conversation_id
            } else {
                Some(id)
            },
            reply_to_message_id: req.reply_to_message_id,
            artifacts: req.artifacts,
            request_key: req.request_key,
            request_version: req.request_version,
            action_required: req.action_required,
            root_run_id: None,
            task_id: req.task_id,
        },
    )
    .await
    .map_err(map_bot_err)?;
    Ok(Json(res))
}

async fn transition_conversation_status(
    state: Arc<GatewayState>,
    headers: HeaderMap,
    id: String,
    session_id: String,
    target_status: &'static str,
) -> Result<Json<Value>, HttpFailure> {
    let actor = signed(&state, &headers)?;
    let (_, _, project) =
        resolve_session_context(&state, &session_id, None, &actor.id, true).map_err(map_bot_err)?;
    let scope = resolve_caller_scope(&state, &actor.id, None).map_err(map_bot_err)?;
    let mut db = state.departments.database();
    let conn = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| map_bot_err(storage(e)))?;
    let (dept_id, creator): (String, String) = conn
        .query_row(
            "SELECT department_id, created_by_principal FROM bot_conversations WHERE conversation_id = ?1 AND NULLIF(project_id,'') IS ?2",
            params![id,project],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(hidden)?;
    if !scope.allows_department(&dept_id) {
        return Err(hidden());
    }
    if target_status == "closed" && !scope.is_dept_admin(&dept_id) && creator != scope.actor_id {
        return Err(http_err(
            StatusCode::FORBIDDEN,
            "Only department admins or conversation creator can close this thread",
        ));
    }
    conn.execute(
        "UPDATE bot_conversations SET status = ?2, updated_at_ms = ?3 WHERE conversation_id = ?1",
        params![id, target_status, now_ms()],
    )
    .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if target_status == "closed" {
        conn.execute("UPDATE bot_deliveries SET status='cancelled',lease_epoch=lease_epoch+1,lease_until_ms=NULL,updated_at_ms=?2
          WHERE conversation_id=?1 AND status IN ('queued','processing') AND run_id IS NULL
          AND NOT EXISTS(SELECT 1 FROM task_runs r WHERE r.source='delegation' AND r.request_key='bc_deliv_'||bot_deliveries.delivery_id)",
          params![id,now_ms()]).map_err(|e|map_bot_err(storage(e)))?;
        conn.execute("UPDATE task_runs SET state='cancelled',revision=revision+1,updated_at_ms=?2
          WHERE state='queued' AND run_id IN (SELECT run_id FROM bot_deliveries WHERE conversation_id=?1)",
          params![id,now_ms()]).map_err(|e|map_bot_err(storage(e)))?;
    }
    conn.commit().map_err(|e| map_bot_err(storage(e)))?;
    drop(db);
    let _ = state.audit_store.record(
        &id,
        &scope.actor_id,
        "bot_conversation",
        &id,
        target_status,
        &format!("conversation marked {target_status}"),
    );
    state.notify_agent_state_changed("*", &["bot_conversations"]);
    Ok(Json(
        json!({ "conversation_id": id, "status": target_status }),
    ))
}

async fn close_conversation_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<ConversationListQuery>,
) -> Result<Json<Value>, HttpFailure> {
    transition_conversation_status(state, headers, id, q.session_id, "closed").await
}

async fn escalate_conversation_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<ConversationListQuery>,
) -> Result<Json<Value>, HttpFailure> {
    transition_conversation_status(state, headers, id, q.session_id, "escalated").await
}

async fn retry_delivery_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(delivery_id): AxumPath<String>,
    Query(q): Query<ConversationListQuery>,
) -> Result<Json<Value>, HttpFailure> {
    let actor = signed(&state, &headers)?;
    let (_, _, project) = resolve_session_context(&state, &q.session_id, None, &actor.id, true)
        .map_err(map_bot_err)?;
    let scope = resolve_caller_scope(&state, &actor.id, None).map_err(map_bot_err)?;
    let (dept_id, target_agent_id) = {
        let mut db = state.departments.database();
        let failure = |e| map_bot_err(storage(e));
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(failure)?;
        let row:(String,String,String)=tx.query_row(
            "SELECT c.department_id,d.target_agent_id,d.caller_principal_id FROM bot_deliveries d
             JOIN bot_conversations c USING(conversation_id) WHERE d.delivery_id=? AND NULLIF(c.project_id,'') IS ?",
            params![delivery_id,project],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(failure)?.ok_or_else(hidden)?;
        if !scope.allows_department(&row.0) {
            return Err(hidden());
        }
        if row.2 != scope.actor_id && !scope.is_dept_admin(&row.0) {
            return Err(http_err(StatusCode::FORBIDDEN, "Retry denied"));
        }
        if !retry_allowed_tx(&tx, &delivery_id, &scope).map_err(map_bot_err)? {
            return Err(http_err(StatusCode::CONFLICT, "delivery_not_retryable"));
        }
        tx.execute("INSERT INTO bot_conversation_members(conversation_id,agent_id,job_code,role,joined_at_ms,visible_from_seq)
            SELECT d.conversation_id,d.target_agent_id,d.target_job_code,'participant',?2,m.seq
            FROM bot_deliveries d JOIN bot_messages m USING(message_id) WHERE d.delivery_id=?1
            ON CONFLICT(conversation_id,agent_id) DO NOTHING",params![delivery_id,now_ms()]).map_err(failure)?;
        // Initially archived targets received no grants. Grant only the original,
        // still authorized versions after reactivation, inside the retry transaction.
        for (kind, subject) in [
            ("agent", "d.target_agent_id"),
            ("conversation", "d.conversation_id"),
        ] {
            tx.execute(&format!("INSERT INTO shared_grants(grant_id,entry_id,version,subject_kind,subject_id,permission,granted_by,created_at_ms)
                SELECT 'sgr_'||hex(randomblob(12)),a.entry_id,a.version,?2,{subject},'read',d.caller_principal_id,?3
                FROM bot_deliveries d JOIN message_artifacts a USING(message_id)
                WHERE d.delivery_id=?1 AND d.last_error='target_bot_archived' AND d.attempts=0
                AND NOT EXISTS(SELECT 1 FROM shared_grants g WHERE g.subject_kind=?2 AND g.subject_id={subject}
                    AND g.entry_id=a.entry_id AND g.version=a.version)"),params![delivery_id,kind,now_ms()]).map_err(failure)?;
        }
        tx.execute("UPDATE bot_deliveries SET status='queued',lease_epoch=lease_epoch+1,lease_until_ms=NULL,last_error=NULL,updated_at_ms=?
            WHERE delivery_id=? AND run_id IS NULL",params![now_ms(),delivery_id]).map_err(failure)?;
        tx.commit().map_err(failure)?;
        (row.0, row.1)
    };
    let _ = state.audit_store.record(
        &dept_id,
        &scope.actor_id,
        "bot_delivery",
        &delivery_id,
        "retry",
        "requeued bot delivery for execution",
    );
    state.notify_agent_state_changed(&target_agent_id, &["bot_conversations"]);
    Ok(Json(
        json!({ "delivery_id": delivery_id, "status": "queued" }),
    ))
}

type PolicySnapshot = (HeaderMap, Json<Vec<BotCollabPolicyView>>);

fn policy_error(err: rusqlite::Error) -> HttpFailure {
    http_err(StatusCode::INTERNAL_SERVER_ERROR, err.to_string())
}

fn policy_etag(conn: &Connection, dept: &str) -> Result<String, HttpFailure> {
    let revision = conn
        .query_row(
            "SELECT revision FROM collab_policy_revisions WHERE department_id=?",
            [dept],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(policy_error)?
        .unwrap_or(0);
    Ok(format!(
        "\"collab-{}-{revision}\"",
        blake3::hash(dept.as_bytes()).to_hex()
    ))
}

async fn get_collab_policies_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(dept): AxumPath<String>,
) -> Result<PolicySnapshot, HttpFailure> {
    let actor = signed(&state, &headers)?;
    let scope = resolve_caller_scope(&state, &actor.id, None).map_err(map_bot_err)?;
    if !scope.allows_department(&dept) {
        return Err(hidden());
    }
    let mode = crate::collaboration::Limits::deployment(&state.config.read(), &dept).mode;
    let mut conn = state.departments.database();
    let tx = conn.transaction().map_err(policy_error)?;
    let snapshot = policy_snapshot(&tx, &dept, mode)?;
    tx.commit().map_err(policy_error)?;
    Ok(snapshot)
}

fn policy_snapshot(
    conn: &Connection,
    dept: &str,
    mode: ea_protocol::BudgetMode,
) -> Result<PolicySnapshot, HttpFailure> {
    let mut headers = HeaderMap::new();
    headers.insert(
        "x-ea-budget-mode",
        axum::http::HeaderValue::from_static(match mode {
            ea_protocol::BudgetMode::Off => "off",
            ea_protocol::BudgetMode::Observe => "observe",
            ea_protocol::BudgetMode::Enforce => "enforce",
        }),
    );
    headers.insert(
        axum::http::header::ETAG,
        policy_etag(conn, dept)?
            .parse()
            .expect("ASCII policy version"),
    );
    headers.insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    let list = conn
        .prepare(
            "SELECT department_id, source_job_code, target_job_code, allowed,
                    allow_service_trigger, max_turns_per_task, max_depth, max_fanout,
                    max_tokens_per_task, updated_at_ms, updated_by
             FROM bot_collab_policies
             WHERE department_id = ?1
             ORDER BY source_job_code ASC, target_job_code ASC",
        )
        .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .query_map([&dept], |r| {
            Ok(BotCollabPolicyView {
                department_id: r.get(0)?,
                source_job_code: r.get(1)?,
                target_job_code: r.get(2)?,
                allowed: r.get::<_, i64>(3)? != 0,
                allow_service_trigger: r.get::<_, i64>(4)? != 0,
                max_turns_per_task: r.get(5)?,
                max_depth: r.get(6)?,
                max_fanout: r.get(7)?,
                max_tokens_per_task: r.get(8)?,
                updated_at_ms: r.get(9)?,
                updated_by: r.get(10)?,
            })
        })
        .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok((headers, Json(list)))
}

async fn put_collab_policies_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(dept): AxumPath<String>,
    Json(req): Json<HttpPutCollabPoliciesReq>,
) -> Result<PolicySnapshot, HttpFailure> {
    let actor = signed(&state, &headers)?;
    let scope = resolve_caller_scope(&state, &actor.id, None).map_err(map_bot_err)?;
    if !scope.is_dept_admin(&dept) {
        return Err(http_err(
            StatusCode::FORBIDDEN,
            "Department admin or SystemAdmin role required",
        ));
    }
    let now = now_ms();
    let mode = crate::collaboration::Limits::deployment(&state.config.read(), &dept).mode;
    let snapshot = {
        let mut conn = state.departments.database();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(policy_error)?;
        if !tx.prepare("SELECT 1 FROM departments d JOIN principals p ON p.id=?1 WHERE d.id=?2 AND d.status='active'
           AND (p.system_role='system_admin' OR EXISTS(SELECT 1 FROM department_members m WHERE m.department_id=d.id
           AND m.principal_id=p.id AND m.status='active' AND m.role='admin'))").map_err(policy_error)?
           .exists(params![actor.id,dept]).map_err(policy_error)?{return Err(hidden())}
        let version = policy_etag(&tx, &dept)?;
        let provided = headers.get(axum::http::header::IF_MATCH);
        if provided.is_some_and(|h| h.as_bytes() != version.as_bytes())
            || headers.get_all(axum::http::header::IF_MATCH).iter().count() > 1
        {
            return Err(http_err(
                StatusCode::PRECONDITION_FAILED,
                "stale_policy_revision",
            ));
        }
        let mut pairs = HashSet::new();
        if req.policies.is_empty() {
            return Err(http_err(StatusCode::BAD_REQUEST, "empty_policy_batch"));
        }
        for item in &req.policies {
            let src = item.source_job_code.trim().to_ascii_lowercase();
            let dst = item.target_job_code.trim().to_ascii_lowercase();
            if !pairs.insert((src.clone(), dst.clone()))
                || [
                    item.max_tokens_per_task,
                    item.max_depth,
                    item.max_turns_per_task,
                    item.max_fanout,
                ]
                .iter()
                .any(|n| *n > 9_007_199_254_740_991)
            {
                return Err(http_err(StatusCode::BAD_REQUEST, "invalid_policy_batch"));
            }
            if provided.is_none() && tx.prepare("SELECT 1 FROM bot_collab_policies WHERE department_id=? AND source_job_code=? AND target_job_code=?
                AND (max_fanout<>? OR max_tokens_per_task<>?)").map_err(policy_error)?.exists(params![dept,src,dst,item.max_fanout,item.max_tokens_per_task]).map_err(policy_error)?{
                return Err(http_err(StatusCode::CONFLICT,"policy_revision_required"));
            }
            if src.is_empty()
                || dst.is_empty()
                || item.max_turns_per_task < 1
                || item.max_depth < 0
                || item.max_fanout < 1
                || item.max_tokens_per_task < 1000
            {
                return Err(http_err(
                    StatusCode::BAD_REQUEST,
                    "Invalid collaboration policy parameters",
                ));
            }
            tx.execute(
                "INSERT INTO bot_collab_policies (
                    department_id, source_job_code, target_job_code, allowed,
                    allow_service_trigger, max_turns_per_task, max_depth, max_fanout,
                    max_tokens_per_task, updated_at_ms, updated_by
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(department_id, source_job_code, target_job_code) DO UPDATE SET
                    allowed = excluded.allowed,
                    allow_service_trigger = excluded.allow_service_trigger,
                    max_turns_per_task = excluded.max_turns_per_task,
                    max_depth = excluded.max_depth,
                    max_fanout = excluded.max_fanout,
                    max_tokens_per_task = excluded.max_tokens_per_task,
                    updated_at_ms = excluded.updated_at_ms,
                    updated_by = excluded.updated_by",
                params![
                    dept,
                    src,
                    dst,
                    i64::from(item.allowed),
                    i64::from(item.allow_service_trigger),
                    item.max_turns_per_task,
                    item.max_depth,
                    item.max_fanout,
                    item.max_tokens_per_task,
                    now,
                    scope.actor_id,
                ],
            )
            .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
        tx.execute(
            "INSERT INTO collab_policy_revisions VALUES(?,1) ON CONFLICT(department_id)
            DO UPDATE SET revision=revision+1",
            [&dept],
        )
        .map_err(policy_error)?;
        let saved = policy_snapshot(&tx, &dept, mode)?;
        tx.commit().map_err(policy_error)?;
        saved
    };
    let _ = state.audit_store.record(
        &dept,
        &scope.actor_id,
        "bot_collab_policy",
        &dept,
        "update",
        &format!("updated {} collaboration policies", req.policies.len()),
    );
    state.notify_agent_state_changed("*", &["bot_conversations"]);
    Ok(snapshot)
}

async fn list_shared_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<SharedListQuery>,
) -> Result<Json<Vec<SharedEntryView>>, HttpFailure> {
    let actor = signed(&state, &headers)?;
    let list = list_shared_artifacts(
        &state,
        SharedListRequest {
            session_id: q.session_id,
            agent_id: None,
            caller_principal_id: actor.id,
            prefix: q.prefix,
            conversation_id: q.conversation_id,
            task_id: q.task_id,
        },
    )
    .await
    .map_err(map_bot_err)?;
    Ok(Json(list))
}

async fn publish_shared_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<HttpPublishSharedReq>,
) -> Result<Json<SharedArtifactRef>, HttpFailure> {
    let actor = signed(&state, &headers)?;
    let res = publish_shared_artifact(
        &state,
        SharedPublishRequest {
            session_id: req.session_id,
            agent_id: None,
            caller_principal_id: actor.id,
            root_run_id: None,
            logical_path: req.logical_path,
            content: req.content.into_bytes(),
            expected_version: req.expected_version,
            conversation_id: req.conversation_id,
            task_id: req.task_id,
            recipient_agent_ids: req.recipient_agent_ids,
            commit_sha: req.commit_sha,
        },
    )
    .await
    .map_err(map_bot_err)?;
    Ok(Json(res))
}

async fn read_shared_version_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((entry_id, version)): AxumPath<(String, i64)>,
    Query(q): Query<SharedReadQuery>,
) -> Result<Json<SharedReadResponse>, HttpFailure> {
    let actor = signed(&state, &headers)?;
    let res = read_shared_artifact_inner(
        &state,
        SharedReadRequest {
            session_id: q.session_id,
            agent_id: None,
            caller_principal_id: actor.id,
            logical_path: String::new(),
            version: Some(q.version.unwrap_or(version)),
            conversation_id: q.conversation_id,
            start_line: None,
            end_line: None,
        },
        Some(&entry_id),
    )
    .await
    .map_err(map_bot_err)?;
    Ok(Json(res))
}

async fn revoke_shared_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(entry_id): AxumPath<String>,
    Json(req): Json<HttpRevokeSharedReq>,
) -> Result<Json<Value>, HttpFailure> {
    let actor = signed(&state, &headers)?;
    let scope = resolve_caller_scope(&state, &actor.id, None).map_err(map_bot_err)?;
    let (_, _, project) = resolve_session_context(&state, &req.session_id, None, &actor.id, true)
        .map_err(map_bot_err)?;
    let dept_id = {
        let mut conn = state.departments.database();
        let row: (String, String) = conn
            .query_row(
                "SELECT department_id, publisher_id FROM shared_entries WHERE entry_id = ?1 AND NULLIF(project_id,'') IS ?2",
                params![entry_id,project],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or_else(hidden)?;
        if !scope.allows_department(&row.0) {
            return Err(hidden());
        }
        if !scope.is_dept_admin(&row.0) && row.1 != scope.actor_id {
            return Err(http_err(
                StatusCode::FORBIDDEN,
                "Only department admin or publisher may revoke shared artifacts",
            ));
        }
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let now = now_ms();
        if let Some(v) = req.version {
            let changed = tx
                .execute(
                    "UPDATE shared_versions SET revoked = 1 WHERE entry_id = ?1 AND version = ?2",
                    params![entry_id, v],
                )
                .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            if changed == 0 {
                return Err(hidden());
            }
            tx.execute(
                "UPDATE shared_grants SET revoked = 1 WHERE entry_id = ?1 AND version = ?2",
                params![entry_id, v],
            )
            .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        } else {
            tx.execute(
                "UPDATE shared_entries SET revoked = 1, updated_at_ms = ?2 WHERE entry_id = ?1",
                params![entry_id, now],
            )
            .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            tx.execute(
                "UPDATE shared_versions SET revoked = 1 WHERE entry_id = ?1",
                [&entry_id],
            )
            .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            tx.execute(
                "UPDATE shared_grants SET revoked = 1 WHERE entry_id = ?1",
                [&entry_id],
            )
            .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
        tx.commit()
            .map_err(|e| http_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        row.0
    };
    let _ = state.audit_store.record(
        &dept_id,
        &scope.actor_id,
        "shared_artifact",
        &entry_id,
        "revoke",
        req.reason.as_deref().unwrap_or("revoked"),
    );
    state.notify_agent_state_changed("*", &["shared_artifacts", "bot_conversations"]);
    Ok(Json(json!({
        "entry_id": entry_id,
        "version": req.version,
        "revoked": true
    })))
}

pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/departments/{id}/shared-findings",post(findings::report))
        .route("/api/bot-conversations", get(list_conversations_handler))
        .route("/api/bot-conversations/{id}", get(get_conversation_handler))
        .route(
            "/api/bot-conversations/{id}/messages",
            post(post_conversation_message_handler),
        )
        .route(
            "/api/bot-conversations/{id}/close",
            post(close_conversation_handler),
        )
        .route(
            "/api/bot-conversations/{id}/escalate",
            post(escalate_conversation_handler),
        )
        .route(
            "/api/bot-deliveries/{delivery_id}/retry",
            post(retry_delivery_handler),
        )
        .route(
            "/api/departments/{dept}/collab-policies",
            get(get_collab_policies_handler).put(put_collab_policies_handler),
        )
        .route("/api/shared-artifacts", get(list_shared_handler))
        .route(
            "/api/shared-artifacts/publish",
            post(publish_shared_handler),
        )
        .route(
            "/api/shared-artifacts/{entry_id}/versions/{version}",
            get(read_shared_version_handler),
        )
        .route(
            "/api/shared-artifacts/{entry_id}/revoke",
            post(revoke_shared_handler),
        )
}
