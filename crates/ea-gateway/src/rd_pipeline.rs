//! Enterprise R&D Phase 2: Versioned `shared/specs/*` Handoff Contract,
//! Standard Department `Dev -> Independent QA -> SecOps` Gate Workflow Templates,
//! and HMAC-Authenticated Gitea Webhook / Pull Request Gate Closed-Loop.

use std::sync::Arc;
use std::time::Duration;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{Path as AxumPath, Query, State},
    http::{HeaderMap, StatusCode},
    routing::{get, post, put},
};
use ea_core::{
    bot_router::SharedPublishRequest,
    read_rollout_events_after,
    task_state::{
        PinnedSharedSpec, extract_rd_spec_sections_and_acceptance, pin_shared_spec_in_session_dir,
    },
};
use ea_mcp::builtins::gitea::GiteaConnectorClient;
use ea_protocol::{
    EventMsg, McpTransportSpec, PinnedSharedSpecView, PrincipalRecord, RdDepartmentStatusView,
    RdPipelineGateStageView, RdPipelineRunView, SystemRole, WorkspaceKind, now_ms,
};
use regex::Regex;
use reqwest::{Client, Url};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::{
    GatewayState,
    authz::signed,
    bot_conversations::publish_shared_artifact,
    workflow_host::{WorkflowDefinitionRecord, execute_published_workflow},
    workspace_provisioner::run_host_git,
};

pub(crate) mod snapshot;
pub use snapshot::mirror_path;

type ApiErr = (StatusCode, String);

fn api_err(status: StatusCode, msg: impl Into<String>) -> ApiErr {
    (status, msg.into())
}

/// Computes RFC 2104 HMAC-SHA256 hex digest using `sha2::Sha256`.
pub fn compute_hmac_sha256_hex(secret: &[u8], payload: &[u8]) -> String {
    const BLOCK_SIZE: usize = 64;
    let mut key_block = [0u8; BLOCK_SIZE];
    if secret.len() > BLOCK_SIZE {
        let hashed = Sha256::digest(secret);
        key_block[..hashed.len()].copy_from_slice(&hashed);
    } else {
        key_block[..secret.len()].copy_from_slice(secret);
    }
    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(payload);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let digest = outer.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn verify_gitea_webhook_signature(headers: &HeaderMap, secret: &str, body: &[u8]) -> bool {
    if secret.trim().is_empty() {
        return false;
    }
    let expected_hex = compute_hmac_sha256_hex(secret.as_bytes(), body);
    let candidate = headers
        .get("x-gitea-signature")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            headers
                .get("x-hub-signature-256")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().strip_prefix("sha256="))
                .map(|s| s.trim().to_owned())
        });
    let Some(provided) = candidate else {
        return false;
    };
    let normalized = provided.to_ascii_lowercase();
    if normalized.len() != expected_hex.len() {
        return false;
    }
    bool::from(normalized.as_bytes().ct_eq(expected_hex.as_bytes()))
}

/// Protected or deleted Git references that must never be accepted as mutable delivery branches.
pub fn is_protected_or_deleted_git_ref(git_ref: &str, after_sha: Option<&str>) -> bool {
    if let Some(sha) = after_sha {
        let trimmed = sha.trim();
        if !trimmed.is_empty() && trimmed.chars().all(|c| c == '0') {
            return true;
        }
    }
    let trimmed = git_ref.trim();
    if trimmed.is_empty() || trimmed.starts_with("refs/tags/") {
        return true;
    }
    let short = trimmed.strip_prefix("refs/heads/").unwrap_or(trimmed);
    short == "main"
        || short == "master"
        || short.starts_with("release/")
        || short.starts_with("hotfix/")
}

pub fn standard_rd_gate_definition_id(department_id: &str) -> String {
    let clean: String = department_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("rd_branch_delivery_gate__{clean}")
}

pub fn standard_rd_gate_script() -> &'static str {
    r#"
let meta = #{
    name: "rd-branch-delivery-gate",
    description: "Pinned shared/specs/* handoff -> Isolated Dev Branch -> Independent QA Gate -> SecOps Audit Gate"
};

let repo = if "repo" in args && type_of(args["repo"]) == "string" { args["repo"] } else { "local/workspace" };
let branch = if "branch" in args && type_of(args["branch"]) == "string" { args["branch"] } else { "bot/dev-engineer/task" };
let target_sha = if "target_commit_sha" in args && type_of(args["target_commit_sha"]) == "string" { args["target_commit_sha"] } else { "HEAD" };
let spec_path = if "spec_path" in args && type_of(args["spec_path"]) == "string" { args["spec_path"] } else { "" };
let spec_ver = if "spec_version" in args { args["spec_version"] } else { 0 };
let skip_dev = if "skip_dev" in args { args["skip_dev"] == true } else { true };

let spec_clause = if spec_path != "" && spec_ver > 0 {
    "Pinned specification: `" + spec_path + "` at immutable version v" + spec_ver + " (consume exact version via `shared_read` with path=`" + spec_path + "` and version=" + spec_ver + "). "
} else {
    "No pinned shared/specs/* artifact supplied; inspect workspace baseline directly. "
};

let dev_out = #{ delivered: true, skipped: skip_dev };
if !skip_dev {
    phase("dev_delivery");
    let dev_res = agent(
        "[RD_GATE_DEV] " + spec_clause + "Implement and verify isolated branch `" + branch + "` for repository `" + repo + "`. Return JSON {\"delivered\": true, \"summary\": \"...\"}.",
        #{
            agent_type: "dev",
            label: "dev_branch_delivery"
        }
    );
    dev_out = dev_res.output;
}

phase("verification");
let qa_gate = #{agent_type:"qa", phase:"qa_gate", label:"independent_qa_gate", prompt:"[RD_GATE_QA] Verify pinned requirements"};
let secops_gate = #{agent_type:"secops", phase:"secops_gate", label:"secops_audit_gate", prompt:"[RD_GATE_SECOPS] Verify local snapshot"};
let checks = parallel([qa_gate, secops_gate]);
let qa_res = checks[0];
let sec_res = checks[1];

phase("verdict");
let qa_map = qa_res.output;
let sec_map = sec_res.output;
let qa_ok = qa_res.success && type_of(qa_map) == "map" && ("approved" in qa_map) && qa_map["approved"] == true;
let sec_ok = sec_res.success && type_of(sec_map) == "map" && ("approved" in sec_map) && sec_map["approved"] == true;
let gate_verdict = if qa_ok && sec_ok { "ready_for_merge" } else { "changes_requested" };

complete(#{
    verdict: gate_verdict,
    repo: repo,
    branch: branch,
    target_commit_sha: target_sha,
    spec_path: spec_path,
    spec_version: spec_ver,
    dev: dev_out,
    qa: qa_map,
    secops: sec_map,
    qa_approved: qa_ok,
    secops_approved: sec_ok
});
"#
}

/// Ensures the standard R&D Branch Delivery Gate workflow definition is registered & published for `department_id`.
pub fn ensure_standard_rd_workflow(
    state: &GatewayState,
    department_id: &str,
    approved_by: &str,
) -> anyhow::Result<String> {
    let def_id = standard_rd_gate_definition_id(department_id);
    if state
        .workflows
        .get_published_definition(department_id, &def_id, Some(2))
        .is_ok()
    {
        return Ok(def_id);
    }
    let rec = WorkflowDefinitionRecord {
        definition_id: def_id.clone(),
        version: 2,
        department_id: department_id.to_string(),
        name: "R&D Delivery Gate (Dev -> Independent QA -> SecOps)".to_string(),
        script_body: standard_rd_gate_script().to_string(),
        script_digest: String::new(),
        args_schema: json!({
            "required": ["branch", "target_commit_sha"],
            "properties": {
                "repo": { "type": "string" },
                "branch": { "type": "string" },
                "target_commit_sha": { "type": "string" },
                "spec_path": { "type": "string" },
                "spec_version": { "type": "integer" },
                "skip_dev": { "type": "boolean" }
            }
        }),
        phases: vec![
            "dev_delivery".to_string(),
            "verification".to_string(),
            "verdict".to_string(),
        ],
        allowed_jobs: vec!["dev".to_string(), "qa".to_string(), "secops".to_string()],
        allowed_tools: Vec::new(),
        budget: json!({ "max_agent_calls": 6 }),
        approved_by: Some(approved_by.to_string()),
        status: "published".to_string(),
    };
    state.workflows.register_definition(&rec)?;
    Ok(def_id)
}

/// Automatically indexes a published `shared/specs/*` artifact in `rd_pinned_specs` so both
/// model-driven `shared_publish` calls and one-click UI pins appear in the R&D Pipeline Board.
#[allow(clippy::too_many_arguments)]
pub fn record_published_rd_spec_index(
    state: &GatewayState,
    department_id: &str,
    session_id: Option<&str>,
    task_id: Option<&str>,
    entry_id: &str,
    logical_path: &str,
    version: i64,
    digest: &str,
    byte_size: u64,
    markdown_content: &str,
    pinned_by: &str,
) {
    if !logical_path.starts_with("shared/specs/") {
        return;
    }
    let (sections, acceptance) = extract_rd_spec_sections_and_acceptance(markdown_content);
    let sections_json = serde_json::to_string(&sections).unwrap_or_else(|_| "[]".to_string());
    let acceptance_json = serde_json::to_string(&acceptance).unwrap_or_else(|_| "[]".to_string());
    let _ = state.workflows.conn.lock().execute(
        "INSERT INTO rd_pinned_specs (
            entry_id, version, department_id, session_id, task_id, logical_path,
            digest, byte_size, sections_json, acceptance_json, pinned_by, pinned_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(entry_id, version) DO UPDATE SET
            session_id = COALESCE(excluded.session_id, rd_pinned_specs.session_id),
            task_id = COALESCE(excluded.task_id, rd_pinned_specs.task_id),
            sections_json = excluded.sections_json,
            acceptance_json = excluded.acceptance_json",
        params![
            entry_id,
            version,
            department_id,
            session_id.filter(|s| !s.trim().is_empty()),
            task_id.filter(|s| !s.trim().is_empty()),
            logical_path,
            digest,
            byte_size as i64,
            sections_json,
            acceptance_json,
            pinned_by,
            now_ms(),
        ],
    );
}

fn list_department_pinned_specs(
    state: &GatewayState,
    department_id: &str,
) -> anyhow::Result<Vec<PinnedSharedSpecView>> {
    let conn = state.workflows.conn.lock();
    let mut stmt = conn.prepare(
        "SELECT entry_id, version, session_id, task_id, logical_path, digest, byte_size,
                sections_json, acceptance_json, pinned_by, pinned_at_ms
         FROM rd_pinned_specs
         WHERE department_id = ?1
         ORDER BY pinned_at_ms DESC, version DESC
         LIMIT 30",
    )?;
    let rows = stmt
        .query_map([department_id], |r| {
            let sec_raw: String = r.get(7)?;
            let acc_raw: String = r.get(8)?;
            Ok(PinnedSharedSpecView {
                entry_id: r.get(0)?,
                version: r.get(1)?,
                session_id: r.get(2)?,
                task_id: r.get(3)?,
                path: r.get(4)?,
                digest: r.get(5)?,
                byte_size: r.get::<_, i64>(6)?.max(0) as u64,
                sections: serde_json::from_str(&sec_raw).unwrap_or_default(),
                acceptance_criteria: serde_json::from_str(&acc_raw).unwrap_or_default(),
                pinned_by: r.get(9)?,
                pinned_at_ms: r.get(10)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn get_pinned_spec_by_ref(
    state: &GatewayState,
    department_id: &str,
    entry_id: Option<&str>,
    path: Option<&str>,
    version: Option<i64>,
) -> Option<PinnedSharedSpecView> {
    let specs = list_department_pinned_specs(state, department_id).ok()?;
    if let Some(eid) = entry_id.filter(|s| !s.trim().is_empty()) {
        return specs
            .into_iter()
            .find(|s| s.entry_id == eid && version.is_none_or(|v| s.version == v));
    }
    if let Some(p) = path.filter(|s| !s.trim().is_empty()) {
        return specs
            .into_iter()
            .find(|s| s.path == p && version.is_none_or(|v| s.version == v));
    }
    specs.into_iter().next()
}

fn extract_spec_ref_from_text(text: &str) -> Option<(String, Option<i64>)> {
    let re = Regex::new(r"(shared/specs/[A-Za-z0-9_./-]+)(?:@v(\d+)|\s+v(\d+))?").ok()?;
    let caps = re.captures(text)?;
    let path = caps.get(1)?.as_str().to_string();
    let ver = caps
        .get(2)
        .or_else(|| caps.get(3))
        .and_then(|m| m.as_str().parse::<i64>().ok());
    Some((path, ver))
}

fn resolve_active_rd_department(
    state: &GatewayState,
    caller: &PrincipalRecord,
    requested_dept: Option<&str>,
    session_id: Option<&str>,
) -> Option<(String, String, Vec<String>)> {
    let is_sys = caller.system_role == SystemRole::SystemAdmin;
    let conn = state.departments.database();

    let mut candidate_dept: Option<String> = requested_dept
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if candidate_dept.is_none()
        && let Some(sid) = session_id.filter(|s| !s.trim().is_empty())
        && let Some(meta) = state.session_store.get(sid).ok().flatten()
    {
        if let Some(dept) = meta.department_id.filter(|s| !s.is_empty()) {
            candidate_dept = Some(dept);
        } else if let Some(aid) = meta.agent_id {
            candidate_dept = conn
                .query_row(
                    "SELECT b.department_id FROM department_bots b
                     JOIN departments d ON d.id = b.department_id
                     WHERE b.agent_id = ?1 AND b.status = 'active' AND d.status = 'active'",
                    [&aid],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten();
        }
    }

    let dept_row: Option<(String, String)> = if let Some(dept_id) = candidate_dept {
        conn.query_row(
            "SELECT d.id, d.name FROM departments d
             WHERE d.id = ?1 AND d.status = 'active'
               AND (?2 OR EXISTS(
                   SELECT 1 FROM department_members m
                   WHERE m.department_id = d.id AND m.principal_id = ?3 AND m.status = 'active'
               ))",
            params![dept_id, is_sys, caller.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten()
    } else {
        conn.query_row(
            "SELECT d.id, d.name FROM departments d
             LEFT JOIN department_members m
               ON m.department_id = d.id AND m.principal_id = ?2 AND m.status = 'active'
             WHERE d.status = 'active'
               AND (?1 OR m.principal_id IS NOT NULL)
             ORDER BY
               (EXISTS(SELECT 1 FROM department_bots b WHERE b.department_id = d.id AND lower(b.job_code) = 'qa' AND b.status = 'active')) DESC,
               COALESCE(m.is_primary, 0) DESC,
               d.created_at_ms ASC
             LIMIT 1",
            params![is_sys, caller.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten()
    };

    let (dept_id, dept_name) = dept_row?;
    let jobs: Vec<String> = conn
        .prepare(
            "SELECT lower(job_code) FROM department_bots
             WHERE department_id = ?1 AND status = 'active'
             ORDER BY job_code ASC",
        )
        .ok()?
        .query_map([&dept_id], |r| r.get::<_, String>(0))
        .ok()?
        .filter_map(Result::ok)
        .collect();
    Some((dept_id, dept_name, jobs))
}

fn is_department_member_or_admin(
    state: &GatewayState,
    department_id: &str,
    caller: &PrincipalRecord,
) -> bool {
    if state.departments.is_department_admin(department_id, caller) {
        return true;
    }
    state
        .departments
        .database()
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM departments d
                JOIN department_members m ON m.department_id = d.id
                WHERE d.id = ?1 AND d.status = 'active'
                  AND m.principal_id = ?2 AND m.status = 'active'
            )",
            params![department_id, caller.id],
            |r| r.get(0),
        )
        .unwrap_or(false)
}

/// Bootstraps (or repairs) an active 5-role R&D department binding the built-in R&D Team Bots
/// and registering the standard `rd_branch_delivery_gate` workflow.
pub fn bootstrap_standard_rd_department(
    state: &GatewayState,
    actor: &PrincipalRecord,
    target_department_id: Option<&str>,
) -> Result<String, ApiErr> {
    if let Some(dept_id) = target_department_id.map(str::trim).filter(|s| !s.is_empty()) {
        if !state.departments.is_department_admin(dept_id, actor) {
            return Err(api_err(
                StatusCode::FORBIDDEN,
                "Department admin or SystemAdmin role required",
            ));
        }
        ensure_standard_rd_workflow(state, dept_id, &actor.id)
            .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
        return Ok(dept_id.to_string());
    }

    if actor.system_role != SystemRole::SystemAdmin {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "SystemAdmin privileges required to bootstrap standard R&D department",
        ));
    }

    let principals = state
        .agent_store
        .list_principals()
        .unwrap_or_else(|_| vec![actor.clone()]);
    let builtin_bindings = [
        ("agt_team_req_analyst", "ba"),
        ("agt_team_dev_engineer", "dev"),
        ("agt_team_qa_verifier", "qa"),
        ("agt_team_secops", "secops"),
        ("agt_team_sre_ops", "sre"),
    ];
    let existing_bot_ids: Vec<(&str, &str)> = builtin_bindings
        .into_iter()
        .filter(|(aid, _)| state.agent_store.get(aid).ok().flatten().is_some())
        .collect();

    let dept_id = {
        let mut conn = state.departments.database();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        let existing_dept: Option<String> = tx
            .query_row(
                "SELECT id FROM departments WHERE status = 'active' ORDER BY created_at_ms ASC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        let now = now_ms();
        let dept_id = if let Some(id) = existing_dept {
            id
        } else {
            let id = "dept_rd_engineering".to_string();
            tx.execute(
                "INSERT OR IGNORE INTO departments(id, name, owner_principal_id, status, revision, created_at_ms, updated_at_ms)
                 VALUES(?1, 'R&D Engineering', ?2, 'draft', 1, ?3, ?3)",
                params![id, actor.id, now],
            )
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            id
        };

        let actor_has_primary: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM department_members WHERE principal_id = ?1 AND is_primary = 1 AND status = 'active' AND department_id != ?2)",
                params![actor.id, dept_id],
                |r| r.get(0),
            )
            .unwrap_or(false);
        tx.execute(
            "INSERT INTO department_members(department_id, principal_id, role, status, is_primary)
             VALUES(?1, ?2, 'admin', 'active', ?3)
             ON CONFLICT(department_id, principal_id) DO UPDATE SET role='admin', status='active'",
            params![dept_id, actor.id, i64::from(!actor_has_primary)],
        )
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

        for p in &principals {
            if p.id == actor.id {
                continue;
            }
            let has_primary: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM department_members WHERE principal_id = ?1 AND is_primary = 1 AND status = 'active')",
                    [&p.id],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            let role = if matches!(
                p.system_role,
                SystemRole::SystemAdmin | SystemRole::TeamBotAdmin
            ) {
                "admin"
            } else {
                "member"
            };
            let _ = tx.execute(
                "INSERT OR IGNORE INTO department_members(department_id, principal_id, role, status, is_primary)
                 VALUES(?1, ?2, ?3, 'active', ?4)",
                params![dept_id, p.id, role, i64::from(!has_primary)],
            );
        }

        let mut leader_candidate: Option<String> = None;
        for (aid, job_code) in &existing_bot_ids {
            let already_bound: Option<String> = tx
                .query_row(
                    "SELECT department_id FROM department_bots WHERE agent_id = ?1",
                    [aid],
                    |r| r.get(0),
                )
                .optional()
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            if already_bound.is_none() {
                let ws_kind = if matches!(*job_code, "dev" | "qa" | "secops") {
                    WorkspaceKind::ManagedGitRepo
                } else {
                    WorkspaceKind::default_for_job(job_code, "isolated")
                };
                let policy = ws_kind.to_workspace_policy();
                tx.execute(
                    "INSERT INTO department_bots(agent_id, department_id, job_code, workspace_policy, status)
                     VALUES(?1, ?2, ?3, ?4, 'active')",
                    params![aid, dept_id, job_code, policy],
                )
                .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                if matches!(*job_code, "dev" | "qa" | "secops") {
                    let (author_name, author_email) =
                        crate::workspace_provisioner::default_author_for_bot(
                            None,
                            job_code,
                            Some(&dept_id),
                        );
                    let _ = tx.execute(
                        "INSERT OR IGNORE INTO bot_workspace_configs(
                            agent_id, workspace_kind, default_project_id, pinned_baseline_ref,
                            author_name, author_email, allow_remote_git, updated_at_ms, updated_by
                         ) VALUES(?1, ?2, NULL, NULL, ?3, ?4, 0, ?5, ?6)",
                        params![
                            aid,
                            "managed_git_repo",
                            author_name,
                            author_email,
                            now,
                            actor.id
                        ],
                    );
                }
            }
            let bound_here: bool = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM department_bots WHERE department_id = ?1 AND agent_id = ?2 AND status = 'active')",
                    params![dept_id, aid],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if bound_here && (*job_code == "dev" || leader_candidate.is_none()) {
                leader_candidate = Some((*aid).to_string());
            }
        }

        if let Some(leader_id) = leader_candidate {
            tx.execute(
                "UPDATE departments
                 SET leader_agent_id = COALESCE(leader_agent_id, ?2),
                     status = 'active',
                     updated_at_ms = ?3
                 WHERE id = ?1",
                params![dept_id, leader_id, now],
            )
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }

        tx.commit()
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        dept_id
    };

    ensure_standard_rd_workflow(state, &dept_id, &actor.id)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    state.notify_agent_state_changed("*", &["departments", "workflows", "rd_pipeline"]);
    Ok(dept_id)
}

struct StepInspection {
    agent_id: Option<String>,
    status: String,
    has_clean_tool_evidence: bool,
    receipts: std::collections::HashSet<(String, String, String, String)>,
    head: Option<String>,
    verified: bool,
    approved: Option<bool>,
    summary: String,
    findings: Vec<String>,
    tokens_used: u64,
    duration_ms: u64,
}

fn inspect_ledger_step(
    state: &GatewayState,
    workflow_run_id: &str,
    target_job: &str,
) -> Option<StepInspection> {
    let conn = state.workflows.conn.lock();
    let row: Option<(String, Option<String>, String, Option<String>, i64, i64)> = conn
        .query_row(
            "SELECT agent_id, output_json, status, evidence_json, tokens_used, duration_ms
             FROM workflow_step_ledger
             WHERE workflow_run_id = ?1 AND lower(job_code) = lower(?2)
             ORDER BY recorded_at_ms DESC LIMIT 1",
            params![workflow_run_id, target_job],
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
        .ok()
        .flatten();
    let (agent_id, out_raw, status, ev_raw, tokens, duration) = row?;
    let output: Value = out_raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let evidence: Value = ev_raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);

    let tools = evidence
        .pointer("/evidence/tools")
        .or_else(|| evidence.get("tools"))
        .and_then(|v| v.as_array());
    let has_clean_tool_evidence = tools.is_some_and(|arr| {
        !arr.is_empty()
            && arr.iter().all(|t| {
                t.get("reported_error").and_then(|b| b.as_bool()) != Some(true)
                    && t.get("category_hint").and_then(|s| s.as_str()) != Some("test_fail")
            })
    });

    let approved = output.get("approved").and_then(|b| b.as_bool());
    let summary = output
        .get("summary")
        .or_else(|| output.get("text"))
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .chars()
        .take(280)
        .collect::<String>();

    let mut findings = Vec::new();
    for key in [
        "blocking_defects",
        "reachable_vulns",
        "secret_or_auth_findings",
        "checks",
    ] {
        if let Some(arr) = output.get(key).and_then(|v| v.as_array()) {
            for item in arr.iter().take(6) {
                if let Some(s) = item.as_str()
                    && !s.trim().is_empty()
                {
                    findings.push(s.trim().chars().take(200).collect());
                } else if item.is_object() {
                    findings.push(item.to_string().chars().take(200).collect());
                }
            }
        }
    }

    Some(StepInspection {
        agent_id: Some(agent_id),
        status,
        has_clean_tool_evidence,
        receipts: crate::evidence::receipt_keys(&evidence),
        head: evidence
            .pointer("/verification/engineering/head_commit")
            .or_else(|| evidence.pointer("/raw_signals/head_commit"))
            .or_else(|| evidence.pointer("/evidence/verification/engineering/head_commit"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        verified: evidence["verified"] == true
            && evidence
                .pointer("/verification/independent_evidence")
                .and_then(Value::as_bool)
                == Some(true),
        approved,
        summary: if target_job == "pregate" {
            evidence["reason"].as_str().unwrap_or_default().into()
        } else {
            summary
        },
        findings,
        tokens_used: tokens.max(0) as u64,
        duration_ms: duration.max(0) as u64,
    })
}

fn telemetry(
    state: &GatewayState,
    row: &RawPipelineRow,
) -> rusqlite::Result<ea_protocol::PipelineTelemetry> {
    let conn = state.workflows.conn.lock();
    let mut stmt=conn.prepare("SELECT job_code,duration_ms,recorded_at_ms,evidence_json FROM workflow_step_ledger WHERE workflow_run_id=?")?;
    let mut rows = stmt.query([&row.workflow_run_id])?;
    let mut t = ea_protocol::PipelineTelemetry::default();
    let (mut completion, mut prompt, mut cached, mut reasoning, mut verification) =
        (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut missing_cache = false;
    let mut missing_usage = false;
    while let Some(r) = rows.next()? {
        let job: String = r.get(0)?;
        let duration: u64 = r.get(1)?;
        if job == "pregate" {
            t.setup_ms = (r.get::<_, i64>(2)? - row.created_at_ms).max(0) as u64;
            t.setup_ms = t.setup_ms.saturating_sub(duration);
            t.tool_io_ms += duration;
            continue;
        }
        let e: Value = serde_json::from_str(&r.get::<_, Option<String>>(3)?.unwrap_or_default())
            .unwrap_or_default();
        let n = |key: &str| e[key].as_u64().unwrap_or_default();
        let u = |key: &str| e["usage"][key].as_u64().unwrap_or_default();
        t.pool_wait_ms += n("pool_wait_ms");
        t.llm_decode_ms += n("llm_decode_ms");
        t.tool_io_ms += n("tool_io_ms");
        completion += u("completion_tokens");
        prompt += u("prompt_tokens");
        cached += u("cached_tokens");
        reasoning += n("reasoning_tokens");
        missing_cache |= u("missing_cache_calls") > 0;
        missing_usage |= u("missing_usage_calls") > 0;
        if matches!(job.as_str(), "qa" | "secops") {
            verification += u("completion_tokens");
        }
    }
    let pct = |n: u64, d: u64| n.saturating_mul(100).checked_div(d).map(|p| p.min(100));
    if !missing_usage {
        t.verification_token_share_pct = pct(verification, completion);
        t.reasoning_token_share_pct = pct(reasoning, completion);
        if !missing_cache {
            t.kv_cache_hit_pct = pct(cached, prompt);
        }
    }
    Ok(t)
}

fn hydrate_pipeline_run_view(
    state: &GatewayState,
    row: &RawPipelineRow,
) -> RdPipelineRunView {
    let wf_run = state
        .workflows
        .get_workflow_run(&row.workflow_run_id)
        .ok()
        .flatten();
    let wf_state = wf_run
        .as_ref()
        .and_then(|v| v.get("state").and_then(|s| s.as_str()))
        .unwrap_or(if row.verdict == "superseded" {
            "cancelled"
        } else {
            &row.verdict
        })
        .to_string();
    let current_phase = wf_run
        .as_ref()
        .and_then(|v| v.get("current_phase").and_then(|s| s.as_str()))
        .unwrap_or("");
    let skip_dev = wf_run
        .as_ref()
        .and_then(|v| v.pointer("/args/skip_dev").and_then(|b| b.as_bool()))
        .unwrap_or(true);

    let pinned_spec = if let Some(ref path) = row.spec_path {
        get_pinned_spec_by_ref(
            state,
            &row.department_id,
            row.spec_entry_id.as_deref(),
            Some(path.as_str()),
            row.spec_version,
        )
        .or_else(|| {
            Some(PinnedSharedSpecView {
                entry_id: row.spec_entry_id.clone().unwrap_or_default(),
                path: path.clone(),
                version: row.spec_version.unwrap_or(1),
                digest: row.spec_digest.clone().unwrap_or_default(),
                ..Default::default()
            })
        })
    } else {
        None
    };

    let spec_stage = RdPipelineGateStageView {
        stage_id: "spec_pinned".to_string(),
        job_code: "ba".to_string(),
        status: if pinned_spec.is_some() {
            "passed".to_string()
        } else {
            "skipped".to_string()
        },
        agent_id: state
            .departments
            .active_bot_by_job(&row.department_id, "ba", None)
            .ok()
            .flatten(),
        verified_evidence: pinned_spec.is_some(),
        summary: pinned_spec
            .as_ref()
            .map(|s| format!("{}@v{}", s.path, s.version))
            .unwrap_or_default(),
        findings: pinned_spec
            .as_ref()
            .map(|s| s.sections.clone())
            .unwrap_or_default(),
        tokens_used: 0,
        duration_ms: 0,
    };

    let dev_inspect = inspect_ledger_step(state, &row.workflow_run_id, "dev");
    let dev_agent_fallback = state
        .departments
        .active_bot_by_job(&row.department_id, "dev", None)
        .ok()
        .flatten();
    let dev_stage = if let Some(ref dev) = dev_inspect {
        RdPipelineGateStageView {
            stage_id: "dev_branch".to_string(),
            job_code: "dev".to_string(),
            status: if dev.status == "completed" {
                "passed".to_string()
            } else if wf_state == "running" {
                "running".to_string()
            } else {
                "blocked".to_string()
            },
            agent_id: dev.agent_id.clone().or(dev_agent_fallback.clone()),
            verified_evidence: dev.has_clean_tool_evidence,
            summary: if dev.summary.is_empty() {
                format!(
                    "{} @ {}",
                    row.branch,
                    row.target_commit_sha.chars().take(8).collect::<String>()
                )
            } else {
                dev.summary.clone()
            },
            findings: dev.findings.clone(),
            tokens_used: dev.tokens_used,
            duration_ms: dev.duration_ms,
        }
    } else {
        RdPipelineGateStageView {
            stage_id: "dev_branch".to_string(),
            job_code: "dev".to_string(),
            status: if !skip_dev && wf_state == "running" && current_phase == "dev_delivery" {
                "running".to_string()
            } else {
                "passed".to_string()
            },
            agent_id: dev_agent_fallback.clone(),
            verified_evidence: true,
            summary: format!(
                "{} @ {}",
                row.branch,
                &row.target_commit_sha[..row.target_commit_sha.len().min(8)]
            ),
            findings: Vec::new(),
            tokens_used: 0,
            duration_ms: 0,
        }
    };

    let effective_dev_id = dev_stage.agent_id.as_deref().unwrap_or("");

    let qa_inspect = inspect_ledger_step(state, &row.workflow_run_id, "qa");
    let qa_stage = match &qa_inspect {
        Some(qa) => {
            let distinct_from_dev = qa
                .agent_id
                .as_deref()
                .is_some_and(|id| effective_dev_id.is_empty() || id != effective_dev_id);
            let status = if qa.status != "completed" {
                "blocked"
            } else if qa.approved == Some(false) {
                "blocked"
            } else if qa.approved == Some(true) && qa.has_clean_tool_evidence && distinct_from_dev {
                "passed"
            } else {
                "needs_review"
            };
            RdPipelineGateStageView {
                stage_id: "qa_gate".to_string(),
                job_code: "qa".to_string(),
                status: status.to_string(),
                agent_id: qa.agent_id.clone(),
                verified_evidence: qa.has_clean_tool_evidence && distinct_from_dev,
                summary: qa.summary.clone(),
                findings: qa.findings.clone(),
                tokens_used: qa.tokens_used,
                duration_ms: qa.duration_ms,
            }
        }
        None => RdPipelineGateStageView {
            stage_id: "qa_gate".to_string(),
            job_code: "qa".to_string(),
            status: if wf_state == "running"
                && (current_phase == "qa_gate" || current_phase == "verification")
            {
                "running".to_string()
            } else if wf_state == "running" {
                "pending".to_string()
            } else {
                "blocked".to_string()
            },
            agent_id: None,
            verified_evidence: false,
            summary: String::new(),
            findings: Vec::new(),
            tokens_used: 0,
            duration_ms: 0,
        },
    };

    let sec_inspect = inspect_ledger_step(state, &row.workflow_run_id, "secops");
    let sec_stage = match &sec_inspect {
        Some(sec) => {
            let status = if sec.status != "completed" {
                "blocked"
            } else if sec.approved == Some(false) {
                "blocked"
            } else if sec.approved == Some(true) && sec.has_clean_tool_evidence {
                "passed"
            } else {
                "needs_review"
            };
            RdPipelineGateStageView {
                stage_id: "secops_gate".to_string(),
                job_code: "secops".to_string(),
                status: status.to_string(),
                agent_id: sec.agent_id.clone(),
                verified_evidence: sec.has_clean_tool_evidence,
                summary: sec.summary.clone(),
                findings: sec.findings.clone(),
                tokens_used: sec.tokens_used,
                duration_ms: sec.duration_ms,
            }
        }
        None => RdPipelineGateStageView {
            stage_id: "secops_gate".to_string(),
            job_code: "secops".to_string(),
            status: if wf_state == "running"
                && (current_phase == "secops_gate" || current_phase == "verification")
            {
                "running".to_string()
            } else if wf_state == "running" {
                "pending".to_string()
            } else {
                "blocked".to_string()
            },
            agent_id: None,
            verified_evidence: false,
            summary: String::new(),
            findings: Vec::new(),
            tokens_used: 0,
            duration_ms: 0,
        },
    };

    let mut qa_stage = qa_stage;
    let mut sec_stage = sec_stage;
    let pre = inspect_ledger_step(state, &row.workflow_run_id, "pregate");
    let mut drift = false;
    for (stage, inspection) in [(&mut qa_stage, &qa_inspect), (&mut sec_stage, &sec_inspect)] {
        if let Some(inspected) = inspection {
            if !crate::run_verifiers::head_matches(
                &row.target_commit_sha,
                inspected.head.as_deref(),
            ) || pre
                .as_ref()
                .and_then(|p| p.head.as_deref())
                .is_some_and(|sha| {
                    !crate::run_verifiers::head_matches(sha, inspected.head.as_deref())
                })
            {
                stage.status = "needs_review".into();
                stage.verified_evidence = false;
                stage.findings.push("commit_sha_mismatch".into());
                drift = true;
            } else if !inspected.verified {
                stage.verified_evidence = false;
                if inspected.approved != Some(false) {
                    stage.status = "needs_review".into();
                }
            }
        }
        if let Some(reason) = pre
            .as_ref()
            .map(|p| p.summary.as_str())
            .filter(|s| !s.is_empty())
        {
            stage.findings.push(reason.to_string());
            if reason == "missing_target_commit" {
                stage.status = "needs_review".into();
            }
        }
    }
    if let (Some(qa), Some(sec)) = (&qa_inspect, &sec_inspect)
        && qa_stage.status == "passed"
        && sec_stage.status == "passed"
        && (qa.agent_id == sec.agent_id
            || qa.receipts.is_empty()
            || sec.receipts.is_empty()
            || qa.receipts == sec.receipts)
    {
        sec_stage.status = "needs_review".into();
        sec_stage.verified_evidence = false;
        sec_stage
            .findings
            .push("duplicate_or_missing_evidence".into());
    }
    let computed_verdict = match wf_state.as_str() {
        _ if row.verdict == "superseded" => "superseded",
        _ if row.verdict == "needs_review" => "needs_review",
        _ if pre.as_ref().is_some_and(|s| s.status != "completed") => {
            if row.verdict == "changes_requested" {
                "changes_requested"
            } else {
                "needs_review"
            }
        }
        _ if drift => "needs_review",
        "running" | "queued" => "running",
        "cancelled" => "cancelled",
        "failed" | "budget_exceeded" => "failed",
        _ => {
            if qa_stage.status == "passed" && sec_stage.status == "passed" && wf_state == "completed"
            {
                "ready_for_merge"
            } else if qa_inspect.as_ref().and_then(|q| q.approved) == Some(false)
                || sec_inspect.as_ref().and_then(|s| s.approved) == Some(false)
            {
                "changes_requested"
            } else {
                "needs_review"
            }
        }
    };

    let verdict_stage = RdPipelineGateStageView {
        stage_id: "merge_verdict".to_string(),
        job_code: "gate".to_string(),
        status: match computed_verdict {
            "ready_for_merge" => "passed",
            "running" => "pending",
            "changes_requested" | "failed" => "blocked",
            _ => "needs_review",
        }
        .to_string(),
        agent_id: None,
        verified_evidence: qa_stage.verified_evidence && sec_stage.verified_evidence,
        summary: computed_verdict.to_string(),
        findings: Vec::new(),
        tokens_used: qa_stage.tokens_used + sec_stage.tokens_used + dev_stage.tokens_used,
        duration_ms: qa_stage.duration_ms + sec_stage.duration_ms + dev_stage.duration_ms,
    };

    RdPipelineRunView {
        telemetry: telemetry(state, row).unwrap_or_default(),
        pipeline_id: row.pipeline_id.clone(),
        workflow_run_id: row.workflow_run_id.clone(),
        department_id: row.department_id.clone(),
        trigger_source: row.trigger_source.clone(),
        repo: row.repo.clone(),
        branch: row.branch.clone(),
        target_commit_sha: row.target_commit_sha.clone(),
        pr_number: row.pr_number,
        pr_url: row.pr_url.clone(),
        pinned_spec,
        verdict: computed_verdict.to_string(),
        workflow_state: wf_state,
        gitea_sync_status: row.gitea_sync_status.clone(),
        gitea_review_event: row.gitea_review_event.clone(),
        stages: vec![spec_stage, dev_stage, qa_stage, sec_stage, verdict_stage],
        requester_id: row.requester_id.clone(),
        created_at_ms: row.created_at_ms,
        updated_at_ms: row.updated_at_ms,
    }
}

struct RawPipelineRow {
    pipeline_id: String,
    workflow_run_id: String,
    department_id: String,
    trigger_source: String,
    repo: String,
    branch: String,
    target_commit_sha: String,
    pr_number: Option<i64>,
    pr_url: Option<String>,
    spec_entry_id: Option<String>,
    spec_path: Option<String>,
    spec_version: Option<i64>,
    spec_digest: Option<String>,
    verdict: String,
    gitea_sync_status: String,
    gitea_review_event: Option<String>,
    requester_id: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

fn load_pipeline_row(state: &GatewayState, pipeline_id: &str) -> Option<RawPipelineRow> {
    state
        .workflows
        .conn
        .lock()
        .query_row(
            "SELECT pipeline_id, workflow_run_id, department_id, trigger_source, repo, branch,
                    target_commit_sha, pr_number, pr_url, spec_entry_id, spec_path, spec_version,
                    spec_digest, verdict, gitea_sync_status, gitea_review_event, requester_id,
                    created_at_ms, updated_at_ms
             FROM rd_pipeline_runs WHERE pipeline_id = ?1",
            [pipeline_id],
            map_pipeline_row,
        )
        .optional()
        .ok()
        .flatten()
}

fn map_pipeline_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawPipelineRow> {
    Ok(RawPipelineRow {
        pipeline_id: r.get(0)?,
        workflow_run_id: r.get(1)?,
        department_id: r.get(2)?,
        trigger_source: r.get(3)?,
        repo: r.get(4)?,
        branch: r.get(5)?,
        target_commit_sha: r.get(6)?,
        pr_number: r.get(7)?,
        pr_url: r.get(8)?,
        spec_entry_id: r.get(9)?,
        spec_path: r.get(10)?,
        spec_version: r.get(11)?,
        spec_digest: r.get(12)?,
        verdict: r.get(13)?,
        gitea_sync_status: r.get(14)?,
        gitea_review_event: r.get(15)?,
        requester_id: r.get(16)?,
        created_at_ms: r.get(17)?,
        updated_at_ms: r.get(18)?,
    })
}

fn list_department_pipeline_runs(
    state: &GatewayState,
    department_id: &str,
) -> anyhow::Result<Vec<RdPipelineRunView>> {
    let raw_rows: Vec<RawPipelineRow> = {
        let conn = state.workflows.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT pipeline_id, workflow_run_id, department_id, trigger_source, repo, branch,
                    target_commit_sha, pr_number, pr_url, spec_entry_id, spec_path, spec_version,
                    spec_digest, verdict, gitea_sync_status, gitea_review_event, requester_id,
                    created_at_ms, updated_at_ms
             FROM rd_pipeline_runs
             WHERE department_id = ?1
             ORDER BY updated_at_ms DESC
             LIMIT 20",
        )?;
        let rows = stmt
            .query_map([department_id], map_pipeline_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    Ok(raw_rows
        .iter()
        .map(|row| hydrate_pipeline_run_view(state, row))
        .collect())
}

struct ResolvedGiteaEndpoint {
    base_url: String,
    access_token: String,
    default_owner: String,
    auto_post_pr_review: bool,
}

fn resolve_department_gitea_endpoint(
    state: &GatewayState,
    department_id: &str,
) -> Option<ResolvedGiteaEndpoint> {
    let cfg_row: Option<(Option<String>, Option<String>, Option<String>, i64)> = state
        .workflows
        .conn
        .lock()
        .query_row(
            "SELECT gitea_base_url, gitea_access_token, default_owner, auto_post_pr_review
             FROM rd_webhook_configs WHERE department_id = ?1",
            [department_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .ok()
        .flatten();

    let auto_post_pr_review = cfg_row.as_ref().map(|r| r.3 != 0).unwrap_or(true);
    if let Some((Some(url), Some(tok), owner, _)) = cfg_row
        && !url.trim().is_empty()
        && !tok.trim().is_empty()
    {
        return Some(ResolvedGiteaEndpoint {
            base_url: url,
            access_token: tok,
            default_owner: owner.unwrap_or_default(),
            auto_post_pr_review,
        });
    }

    let db_path = state.data_dir.join("enterprise_agent.db");
    let store = ea_mcp::store::McpStore::open(&db_path).ok()?;
    let dept_bot_ids: Vec<String> = state
        .departments
        .database()
        .prepare("SELECT agent_id FROM department_bots WHERE department_id = ?1 AND status = 'active'")
        .ok()?
        .query_map([department_id], |r| r.get::<_, String>(0))
        .ok()?
        .filter_map(Result::ok)
        .collect();

    for srv in store.list().ok()? {
        if !srv.enabled {
            continue;
        }
        let matches_scope = srv.owner_department_id.as_deref() == Some(department_id)
            || srv
                .owner_agent_id
                .as_ref()
                .is_some_and(|aid| dept_bot_ids.contains(aid));
        if !matches_scope {
            continue;
        }
        if let McpTransportSpec::BuiltinGitea {
            base_url,
            access_token,
            default_owner,
            ..
        } = srv.spec
            && !base_url.trim().is_empty()
            && !access_token.trim().is_empty()
        {
            return Some(ResolvedGiteaEndpoint {
                base_url,
                access_token,
                default_owner,
                auto_post_pr_review,
            });
        }
    }
    None
}

fn build_gitea_api_url(base: &str, segments: &[&str]) -> anyhow::Result<Url> {
    let mut url = Url::parse(base.trim())?;
    let trimmed_path = url.path().trim_end_matches('/').to_string();
    if let Some(prefix) = trimmed_path.strip_suffix("/api/v1") {
        url.set_path(prefix);
    }
    {
        let mut path_segs = url
            .path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid Gitea base URL"))?;
        path_segs.pop_if_empty();
        path_segs.extend(["api", "v1"]);
        path_segs.extend(segments);
    }
    Ok(url)
}

fn format_gitea_gate_markdown(view: &RdPipelineRunView) -> String {
    let verdict_title = match view.verdict.as_str() {
        "ready_for_merge" => "READY FOR MERGE (QA + SecOps Verified)",
        "changes_requested" => "CHANGES REQUESTED (Gate Blocked)",
        _ => "NEEDS HUMAN REVIEW (Verification Incomplete)",
    };
    let spec_line = match &view.pinned_spec {
        Some(spec) => format!(
            "- **Pinned Spec**: `{}` (`v{}`, sha256 `{}`)",
            spec.path,
            spec.version,
            &spec.digest[..spec.digest.len().min(12)]
        ),
        None => "- **Pinned Spec**: *(none bound)*".to_string(),
    };
    let mut lines = vec![
        format!("### EnterpriseAgent R&D Delivery Gate: {verdict_title}"),
        format!(
            "- **Branch / Commit**: `{}` @ `{}`",
            view.branch,
            &view.target_commit_sha[..view.target_commit_sha.len().min(12)]
        ),
        spec_line,
    ];
    for stage in &view.stages {
        if matches!(stage.stage_id.as_str(), "qa_gate" | "secops_gate") {
            let label = if stage.stage_id == "qa_gate" {
                "Independent QA Gate (`@qa-verifier`)"
            } else {
                "SecOps Audit Gate (`@secops`)"
            };
            lines.push(format!(
                "- **{}**: `{}` (tool-verified: `{}`) — {}",
                label,
                stage.status,
                stage.verified_evidence,
                if stage.summary.is_empty() {
                    "no summary"
                } else {
                    stage.summary.as_str()
                }
            ));
            for finding in &stage.findings {
                lines.push(format!("  - {}", finding));
            }
        }
    }
    lines.join("\n")
}

async fn post_verdict(
    state: &GatewayState,
    view: &RdPipelineRunView,
    http: &Client,
    url: Url,
    auth: &str,
    body: Value,
) -> bool {
    let lane = ea_mcp::builtins::gitea::outbound_lane(&url, Some(&view.department_id));
    for attempt in 0..3 {
        let Ok(slot) = lane.acquire().await else {
            return false;
        };
        if !load_pipeline_row(state, &view.pipeline_id)
            .is_some_and(|row| row.verdict != "superseded")
        {
            return false;
        }
        let result = http
            .post(url.clone())
            .header("Authorization", auth)
            .json(&body)
            .send()
            .await;
        drop(slot);
        // An ambiguous disconnect may have committed the review. Never replay it.
        let Ok(response) = result else { return false };
        let status = response.status();
        if status.is_success() {
            return true;
        }
        if !(status.as_u16() == 429 || status.is_server_error()) || attempt == 2 {
            return false;
        }
        let delay = response
            .headers()
            .get("Retry-After")
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or_default()
            .min(10)
            * 1000;
        tokio::time::sleep(Duration::from_millis(delay.max(100 << attempt))).await;
    }
    false
}

async fn sync_verdict_to_gitea(
    state: &GatewayState,
    view: &RdPipelineRunView,
) -> (String, Option<String>) {
    let Some(endpoint) = resolve_department_gitea_endpoint(state, &view.department_id) else {
        return ("not_configured".to_string(), None);
    };
    let (owner, repo_name) = match view.repo.split_once('/') {
        Some((o, r)) if !o.trim().is_empty() && !r.trim().is_empty() => {
            (o.trim().to_string(), r.trim().to_string())
        }
        _ if !endpoint.default_owner.trim().is_empty() && !view.repo.trim().is_empty() => {
            (endpoint.default_owner.trim().to_string(), view.repo.trim().to_string())
        }
        _ => return ("skipped".to_string(), None),
    };

    let Ok(http) = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
    else {
        return ("failed".to_string(), None);
    };
    let auth_header = GiteaConnectorClient::authorization(&endpoint.access_token);
    let gitea_state = match view.verdict.as_str() {
        "ready_for_merge" => "success",
        "changes_requested" | "failed" => "failure",
        _ => "warning",
    };

    let mut status_ok = false;
    if !view.target_commit_sha.trim().is_empty() && view.target_commit_sha != "HEAD"
        && let Ok(status_url) = build_gitea_api_url(
            &endpoint.base_url,
            &["repos", &owner, &repo_name, "statuses", &view.target_commit_sha],
        )
    {
        status_ok = post_verdict(
            state,
            view,
            &http,
            status_url,
            &auth_header,
            json!({
                "context":"enterprise-agent/rd-gate","state":gitea_state,
                "description":format!("R&D Gate verdict: {}",view.verdict),
            }),
        )
        .await;
    }

    let mut review_event_recorded = None;
    let mut review_ok = true;
    if let Some(pr_num) = view.pr_number.filter(|n| *n > 0)
        && endpoint.auto_post_pr_review
    {
        let review_event = match view.verdict.as_str() {
            "ready_for_merge" => "APPROVED",
            "changes_requested" => "REQUEST_CHANGES",
            _ => "COMMENT",
        };
        let pr_str = pr_num.to_string();
        if let Ok(review_url) = build_gitea_api_url(
            &endpoint.base_url,
            &["repos", &owner, &repo_name, "pulls", &pr_str, "reviews"],
        ) {
            review_ok=post_verdict(state,view,&http,review_url,&auth_header,json!({
                "event":review_event,"body":format_gitea_gate_markdown(view),"commit_id":view.target_commit_sha
            })).await;
            if review_ok {
                review_event_recorded = Some(review_event.into());
            }
        } else {
            review_ok = false;
        }
    }

    let sync_status = if (status_ok
        || view.target_commit_sha == "HEAD" && review_event_recorded.is_some())
        && review_ok
    {
        "synced"
    } else {
        "failed"
    };
    (sync_status.to_string(), review_event_recorded)
}

#[allow(clippy::too_many_arguments)]
async fn launch_rd_pipeline_execution(
    state: Arc<GatewayState>,
    pipeline_id: String,
    workflow_run_id: String,
    department_id: String,
    def_id: String,
    requester_id: String,
    args: Value,
) -> anyhow::Result<RdPipelineRunView> {
    let execution = execute_published_workflow(
        &state,
        &department_id,
        &def_id,
        Some(2),
        &requester_id,
        args,
        Some(workflow_run_id.clone()),
    )
    .await;

    if execution.is_err() {
        state.workflows.conn.lock().execute("UPDATE rd_pipeline_runs SET verdict='needs_review',updated_at_ms=? WHERE pipeline_id=? AND verdict='running'",params![now_ms(),pipeline_id])?;
    }
    let raw = load_pipeline_row(&state, &pipeline_id)
        .ok_or_else(|| anyhow::anyhow!("pipeline record `{pipeline_id}` missing"))?;
    let mut hydrated = hydrate_pipeline_run_view(&state, &raw);
    if raw.verdict == "superseded" {
        return Ok(hydrated);
    }
    let (gitea_sync, review_ev) = sync_verdict_to_gitea(&state, &hydrated).await;
    hydrated.gitea_sync_status = gitea_sync.clone();
    hydrated.gitea_review_event = review_ev.clone();
    hydrated.updated_at_ms = now_ms();

    state.workflows.conn.lock().execute(
        "UPDATE rd_pipeline_runs
         SET verdict = ?2, gitea_sync_status = ?3, gitea_review_event = ?4, updated_at_ms = ?5
         WHERE pipeline_id = ?1 AND verdict<>'superseded'",
        params![
            pipeline_id,
            hydrated.verdict,
            gitea_sync,
            review_ev,
            hydrated.updated_at_ms,
        ],
    )?;
    state.notify_agent_state_changed("*", &["workflows", "rd_pipeline"]);
    if let Some(current) = load_pipeline_row(&state, &pipeline_id)
        && current.verdict == "superseded"
    {
        return Ok(hydrate_pipeline_run_view(&state, &current));
    }
    Ok(hydrated)
}

#[derive(Debug, Default, Deserialize)]
struct StatusQuery {
    department_id: Option<String>,
    session_id: Option<String>,
}

async fn department_status(
    state: State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<RdDepartmentStatusView>, ApiErr> {
    let status = get_rd_status_handler(
        state,
        headers,
        Query(StatusQuery {
            department_id: Some(id.clone()),
            session_id: None,
        }),
    )
    .await?;
    if status.department_id.as_ref() != Some(&id) {
        return Err(api_err(StatusCode::NOT_FOUND, "Department unavailable"));
    }
    Ok(status)
}

async fn get_rd_status_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<StatusQuery>,
) -> Result<Json<RdDepartmentStatusView>, ApiErr> {
    let caller = signed(&state, &headers)?;
    let Some((dept_id, dept_name, jobs)) = resolve_active_rd_department(
        &state,
        &caller,
        q.department_id.as_deref(),
        q.session_id.as_deref(),
    ) else {
        return Ok(Json(RdDepartmentStatusView {
            ready: false,
            department_id: None,
            department_name: None,
            workflow_definition_id: String::new(),
            workflow_registered: false,
            webhook_configured: false,
            active_jobs: Vec::new(),
            pinned_specs: Vec::new(),
            recent_runs: Vec::new(),
        }));
    };

    let def_id = standard_rd_gate_definition_id(&dept_id);
    let wf_registered = state
        .workflows
        .get_published_definition(&dept_id, &def_id, Some(2))
        .is_ok();
    let webhook_configured: bool = state
        .workflows
        .conn
        .lock()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM rd_webhook_configs WHERE department_id = ?1 AND length(trim(hmac_secret)) > 0)",
            [&dept_id],
            |r| r.get(0),
        )
        .unwrap_or(false);
    let has_required_jobs = jobs.iter().any(|j| j == "dev")
        && jobs.iter().any(|j| j.starts_with("qa"))
        && jobs.iter().any(|j| j == "secops");
    let pinned_specs = list_department_pinned_specs(&state, &dept_id).unwrap_or_default();
    let recent_runs = list_department_pipeline_runs(&state, &dept_id).unwrap_or_default();

    Ok(Json(RdDepartmentStatusView {
        ready: wf_registered && has_required_jobs,
        department_id: Some(dept_id),
        department_name: Some(dept_name),
        workflow_definition_id: def_id,
        workflow_registered: wf_registered,
        webhook_configured,
        active_jobs: jobs,
        pinned_specs,
        recent_runs,
    }))
}

#[derive(Debug, Default, Deserialize)]
struct BootstrapRequest {
    department_id: Option<String>,
}

async fn bootstrap_rd_pipeline_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<BootstrapRequest>,
) -> Result<Json<RdDepartmentStatusView>, ApiErr> {
    let caller = signed(&state, &headers)?;
    let dept_id =
        bootstrap_standard_rd_department(&state, &caller, req.department_id.as_deref())?;
    get_rd_status_handler(
        State(state),
        headers,
        Query(StatusQuery {
            department_id: Some(dept_id),
            session_id: None,
        }),
    )
    .await
}

fn sanitize_spec_slug(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .trim_start_matches("shared/specs/")
        .trim_start_matches("shared/")
        .trim_end_matches(".md");
    let slug: String = trimmed
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let collapsed = slug
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if collapsed.is_empty() {
        format!("spec-{}", &Uuid::new_v4().simple().to_string()[..8])
    } else {
        collapsed.chars().take(64).collect()
    }
}

fn extract_latest_assistant_spec_from_rollout(
    state: &GatewayState,
    session_id: &str,
    target_turn_id: Option<&str>,
) -> Option<String> {
    let rollout_path = state
        .data_dir
        .join("sessions")
        .join(session_id)
        .join("rollout.jsonl");
    if !rollout_path.exists() {
        return None;
    }
    let events = read_rollout_events_after(&rollout_path, 0);
    let mut current_turn: Option<String> = None;
    let mut buf = String::new();
    let mut completed_turns: Vec<(String, String)> = Vec::new();
    for ev in events {
        if ev.turn_id.is_some() {
            continue;
        }
        match ev.msg {
            EventMsg::TurnStarted { turn_id, .. } => {
                current_turn = Some(turn_id);
                buf.clear();
            }
            EventMsg::TextDelta { delta, .. } if current_turn.is_some() => {
                buf.push_str(&delta);
            }
            EventMsg::TurnCompleted { turn_id, .. } => {
                if current_turn.as_deref() == Some(turn_id.as_str()) && !buf.trim().is_empty() {
                    completed_turns.push((turn_id, buf.trim().to_string()));
                }
                current_turn = None;
                buf.clear();
            }
            _ => {}
        }
    }
    if let Some(tid) = target_turn_id.filter(|s| !s.trim().is_empty()) {
        return completed_turns
            .into_iter()
            .rev()
            .find(|(id, _)| id == tid)
            .map(|(_, text)| text);
    }
    completed_turns.pop().map(|(_, text)| text)
}

#[derive(Debug, Default, Deserialize)]
struct PublishSessionSpecRequest {
    logical_path: Option<String>,
    slug: Option<String>,
    content: Option<String>,
    turn_id: Option<String>,
    expected_version: Option<i64>,
    department_id: Option<String>,
}

async fn publish_session_rd_spec_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(session_id): AxumPath<String>,
    Json(req): Json<PublishSessionSpecRequest>,
) -> Result<Json<PinnedSharedSpecView>, ApiErr> {
    let caller = signed(&state, &headers)?;
    let mut meta = state
        .session_store
        .get(&session_id)
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "session not found"))?;

    if meta.caller_id.as_deref() != Some(caller.id.as_str()) {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "Only the session owner may pin finalized R&D specifications from this session",
        ));
    }

    let dept_id = if let Some((id, _, _)) = resolve_active_rd_department(
        &state,
        &caller,
        req.department_id.as_deref(),
        Some(&session_id),
    ) {
        id
    } else if !state.departments.has_jobs() && caller.system_role == SystemRole::SystemAdmin {
        bootstrap_standard_rd_department(&state, &caller, None)?
    } else {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "Active R&D department context required to publish shared/specs/* artifacts",
        ));
    };

    if meta.department_id.is_none()
        && let Some(ref aid) = meta.agent_id
        && state.departments.department_of(aid).ok().flatten().as_deref() == Some(dept_id.as_str())
    {
        meta.department_id = Some(dept_id.clone());
        let _ = state.session_store.upsert(&meta);
        if let Some(handle) = state.sessions.get(&session_id) {
            handle.meta.lock().department_id = Some(dept_id.clone());
        }
    }

    let raw_content = req
        .content
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            extract_latest_assistant_spec_from_rollout(&state, &session_id, req.turn_id.as_deref())
        })
        .ok_or_else(|| {
            api_err(
                StatusCode::BAD_REQUEST,
                "No specification content provided and session has no completed assistant reply",
            )
        })?;

    let logical_path = if let Some(raw_path) = req
        .logical_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !raw_path.starts_with("shared/specs/") {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                "R&D specification logical_path must reside under `shared/specs/`",
            ));
        }
        if raw_path.ends_with(".md") {
            raw_path.to_string()
        } else {
            format!("{raw_path}.md")
        }
    } else {
        let seed = req
            .slug
            .as_deref()
            .or_else(|| (!meta.title.trim().is_empty()).then_some(meta.title.as_str()))
            .unwrap_or("requirement-spec");
        format!("shared/specs/{}.md", sanitize_spec_slug(seed))
    };

    let recipient_agent_ids: Vec<String> = state
        .departments
        .database()
        .prepare(
            "SELECT agent_id FROM department_bots
             WHERE department_id = ?1 AND status = 'active'",
        )
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .query_map([&dept_id], |r| r.get::<_, String>(0))
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .filter_map(Result::ok)
        .collect();

    let published = publish_shared_artifact(
        &state,
        SharedPublishRequest {
            session_id: session_id.clone(),
            agent_id: meta.agent_id.clone(),
            caller_principal_id: caller.id.clone(),
            root_run_id: None,
            logical_path: logical_path.clone(),
            content: raw_content.as_bytes().to_vec(),
            expected_version: req.expected_version,
            conversation_id: None,
            task_id: meta.task_id.clone(),
            recipient_agent_ids,
            commit_sha: meta.baseline_sha.clone(),
        },
    )
    .await
    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;

    let (sections, acceptance_criteria) = extract_rd_spec_sections_and_acceptance(&raw_content);
    let session_dir = state.data_dir.join("sessions").join(&session_id);
    let is_group = meta
        .agent_id
        .as_deref()
        .and_then(|aid| state.agent_store.get(aid).ok().flatten())
        .is_some_and(|a| a.is_group || a.kind == ea_protocol::AgentKind::Group);
    let task_scope = serde_json::to_string(&(is_group, caller.id.as_str()))
        .unwrap_or_else(|_| caller.id.clone());
    let fallback_title = if meta.title.trim().is_empty() {
        published.path.as_str()
    } else {
        meta.title.as_str()
    };
    let linked_task_id = pin_shared_spec_in_session_dir(
        &session_dir,
        &task_scope,
        PinnedSharedSpec {
            entry_id: published.entry_id.clone(),
            path: published.path.clone(),
            version: published.version,
            digest: published.digest.clone(),
            sections: sections.clone(),
            pinned_at_ms: now_ms(),
        },
        &acceptance_criteria,
        fallback_title,
    )
    .ok()
    .or_else(|| meta.task_id.clone());

    if let Some(ref tid) = linked_task_id {
        let _ = state.departments.database().execute(
            "UPDATE shared_entries SET task_id = COALESCE(task_id, ?2) WHERE entry_id = ?1",
            params![published.entry_id, tid],
        );
    }

    record_published_rd_spec_index(
        &state,
        &dept_id,
        Some(&session_id),
        linked_task_id.as_deref(),
        &published.entry_id,
        &published.path,
        published.version,
        &published.digest,
        published.byte_size,
        &raw_content,
        &caller.id,
    );
    state.notify_agent_state_changed("*", &["shared_artifacts", "rd_pipeline"]);

    Ok(Json(PinnedSharedSpecView {
        entry_id: published.entry_id,
        path: published.path,
        version: published.version,
        digest: published.digest,
        byte_size: published.byte_size,
        task_id: linked_task_id,
        session_id: Some(session_id),
        sections,
        acceptance_criteria,
        pinned_by: caller.id,
        pinned_at_ms: now_ms(),
    }))
}

#[derive(Debug, Deserialize)]
struct PutWebhookConfigRequest {
    hmac_secret: Option<String>,
    gitea_base_url: Option<String>,
    gitea_access_token: Option<String>,
    default_owner: Option<String>,
    #[serde(default = "default_true")]
    auto_post_pr_review: bool,
    pregate_short_circuit: Option<bool>,
}

fn default_true() -> bool {
    true
}

async fn put_webhook_config_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(department_id): AxumPath<String>,
    Json(req): Json<PutWebhookConfigRequest>,
) -> Result<Json<Value>, ApiErr> {
    let caller = signed(&state, &headers)?;
    if !state
        .departments
        .is_department_admin(&department_id, &caller)
    {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "Department admin or SystemAdmin role required",
        ));
    }
    let existing: Option<(String, Option<String>)> = state
        .workflows
        .conn
        .lock()
        .query_row(
            "SELECT hmac_secret, gitea_access_token FROM rd_webhook_configs WHERE department_id = ?1",
            [&department_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let hmac_secret = req
        .hmac_secret
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains('•'))
        .map(ToOwned::to_owned)
        .or_else(|| existing.as_ref().map(|e| e.0.clone()))
        .ok_or_else(|| {
            api_err(
                StatusCode::BAD_REQUEST,
                "Webhook HMAC secret is required on initial configuration",
            )
        })?;
    if hmac_secret.len() < 8 {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            "Webhook HMAC secret must be at least 8 characters",
        ));
    }

    let gitea_token = req
        .gitea_access_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains('•'))
        .map(ToOwned::to_owned)
        .or_else(|| existing.and_then(|e| e.1));

    if let Some(ref url_raw) = req.gitea_base_url.as_deref().map(str::trim).filter(|s| !s.is_empty())
    {
        let parsed = Url::parse(url_raw)
            .map_err(|_| api_err(StatusCode::BAD_REQUEST, "Invalid Gitea base URL"))?;
        if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
            return Err(api_err(
                StatusCode::BAD_REQUEST,
                "Gitea base URL must use http or https",
            ));
        }
    }

    let now = now_ms();
    state
        .workflows
        .conn
        .lock()
        .execute(
            "INSERT INTO rd_webhook_configs (
                department_id, hmac_secret, gitea_base_url, gitea_access_token,
                default_owner, auto_post_pr_review, updated_by, updated_at_ms, pregate_short_circuit
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, COALESCE(?9,1))
             ON CONFLICT(department_id) DO UPDATE SET
                hmac_secret = excluded.hmac_secret,
                gitea_base_url = excluded.gitea_base_url,
                gitea_access_token = excluded.gitea_access_token,
                default_owner = excluded.default_owner,
                auto_post_pr_review = excluded.auto_post_pr_review,
                pregate_short_circuit=COALESCE(?9,rd_webhook_configs.pregate_short_circuit),
                updated_by = excluded.updated_by,
                updated_at_ms = excluded.updated_at_ms",
            params![
                department_id,
                hmac_secret,
                req.gitea_base_url.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                gitea_token,
                req.default_owner.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                i64::from(req.auto_post_pr_review),
                caller.id,
                now,
                req.pregate_short_circuit,
            ],
        )
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let _ = ensure_standard_rd_workflow(&state, &department_id, &caller.id);
    state.notify_agent_state_changed("*", &["rd_pipeline"]);
    Ok(Json(json!({
        "department_id": department_id,
        "webhook_path": format!("/api/webhooks/gitea/{department_id}"),
        "configured": true,
        "auto_post_pr_review": req.auto_post_pr_review,
        "updated_at_ms": now,
    })))
}

#[derive(Debug, Default, Deserialize)]
struct StartPipelineRequest {
    repo: Option<String>,
    branch: Option<String>,
    target_commit_sha: Option<String>,
    session_id: Option<String>,
    pr_number: Option<i64>,
    pr_url: Option<String>,
    spec_entry_id: Option<String>,
    spec_path: Option<String>,
    spec_version: Option<i64>,
    #[serde(default)]
    run_dev_stage: bool,
    trigger_source: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn create_pipeline_record(
    state: &GatewayState,
    department_id: &str,
    trigger_source: &str,
    repo: &str,
    branch: &str,
    target_commit_sha: &str,
    pr_number: Option<i64>,
    pr_url: Option<&str>,
    spec: Option<&PinnedSharedSpecView>,
    requester_id: &str,
    webhook: Option<(&str, &str, &str, &str)>,
) -> anyhow::Result<(String, String, bool)> {
    anyhow::ensure!(
        target_commit_sha == "HEAD"
            || ((7..=40).contains(&target_commit_sha.len())
                && target_commit_sha.bytes().all(|c| c.is_ascii_hexdigit())),
        "Invalid target SHA"
    );
    let pipeline_id = format!("rdp_{}", &Uuid::new_v4().simple().to_string()[..16]);
    let workflow_run_id = format!("wfr_rd_{}", &Uuid::new_v4().simple().to_string()[..16]);
    let now = now_ms();
    let mut conn = state.workflows.conn.lock();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let authorized:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM departments d JOIN principals p ON p.id=?2
        LEFT JOIN department_members m ON m.department_id=d.id AND m.principal_id=p.id
        WHERE d.id=?1 AND d.status='active' AND (m.status='active' OR p.system_role='system_admin'))",
        params![department_id,requester_id],|r|r.get(0))?;
    anyhow::ensure!(authorized, "Department access expired");
    if let Some((delivery, event, digest, secret)) = webhook {
        let live:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM rd_webhook_configs c JOIN departments d ON d.id=c.department_id
            WHERE c.department_id=? AND c.hmac_secret=? AND d.owner_principal_id=?)",
            params![department_id,secret,requester_id],|r|r.get(0))?;
        anyhow::ensure!(live, "Webhook configuration changed");
        if let Some(pair)=tx.query_row("SELECT p.pipeline_id,p.workflow_run_id FROM rd_webhook_deliveries d JOIN rd_pipeline_runs p USING(pipeline_id)
            WHERE d.department_id=? AND d.delivery_id=?",params![department_id,delivery],|r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()? {
            return Ok((pair.0,pair.1,true));
        }
        tx.execute("INSERT INTO rd_webhook_deliveries(department_id,delivery_id,event_type,payload_digest,pipeline_id,status,received_at_ms)
            VALUES (?,?,?,?,?,'accepted',?)",params![department_id,delivery,event,digest,pipeline_id,now])?;
    }
    let stale = tx
        .prepare(
            "SELECT workflow_run_id FROM rd_pipeline_runs
        WHERE department_id=? AND lower(repo)=lower(?) AND (branch=? OR pr_number=?)
        AND lower(target_commit_sha)<>lower(?) AND verdict IN ('queued','running')",
        )?
        .query_map(
            params![department_id, repo, branch, pr_number, target_commit_sha],
            |r| r.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut queues = Vec::new();
    for wf in &stale {
        tx.execute("UPDATE rd_pipeline_runs SET verdict='superseded',updated_at_ms=? WHERE workflow_run_id=?",params![now,wf])?;
        tx.execute("UPDATE workflow_runs SET state='cancelled',result_json='{\"reason\":\"superseded\"}',updated_at_ms=? WHERE workflow_run_id=? AND state IN ('running','queued','waiting_approval')",params![now,wf])?;
        queues.extend(
            tx.prepare(
                "SELECT r.agent_id,q.queue_id FROM task_runs r JOIN queue_entries q USING(run_id)
            JOIN rd_gate_sessions s USING(session_id) WHERE s.workflow_run_id=?",
            )?
            .query_map([wf], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        );
        tx.execute("UPDATE task_runs SET state='cancelled',revision=revision+1,updated_at_ms=?
            WHERE session_id IN (SELECT session_id FROM rd_gate_sessions WHERE workflow_run_id=?)
            AND state IN ('accepted','queued','running','waiting_input','waiting_child','waiting_approval','verifying')",params![now,wf])?;
    }
    tx.execute(
        "INSERT INTO rd_pipeline_runs (
            pipeline_id, workflow_run_id, department_id, trigger_source, repo, branch,
            target_commit_sha, pr_number, pr_url, spec_entry_id, spec_path, spec_version,
            spec_digest, verdict, gitea_sync_status, gitea_review_event, requester_id,
            created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, 'running', 'not_configured', NULL, ?14, ?15, ?15)",
        params![
            pipeline_id,
            workflow_run_id,
            department_id,
            trigger_source,
            repo,
            branch,
            target_commit_sha,
            pr_number,
            pr_url,
            spec.map(|s| s.entry_id.as_str()),
            spec.map(|s| s.path.as_str()),
            spec.map(|s| s.version),
            spec.map(|s| s.digest.as_str()),
            requester_id,
            now,
        ],
    )?;
    tx.commit()?;
    drop(conn);
    for wf in stale {
        state.workflows.cancel_workflow_run(&wf);
    }
    for (agent, id) in queues {
        state.team_bot_queues.cancel_run(&agent, &id);
    }
    state.notify_agent_state_changed("*", &["workflows", "rd_pipeline"]);
    Ok((pipeline_id, workflow_run_id, false))
}

async fn start_rd_pipeline_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(department_id): AxumPath<String>,
    Json(req): Json<StartPipelineRequest>,
) -> Result<Json<RdPipelineRunView>, ApiErr> {
    let caller = signed(&state, &headers)?;
    if state.is_draining() {
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Daemon is draining for maintenance",
        ));
    }
    if !is_department_member_or_admin(&state, &department_id, &caller) {
        return Err(api_err(
            StatusCode::FORBIDDEN,
            "Active department membership required",
        ));
    }

    let mut branch = req
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let mut sha = req
        .target_commit_sha
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if let Some(sid) = req.session_id.as_deref() {
        let meta = state
            .session_store
            .get(sid)
            .ok()
            .flatten()
            .filter(|meta| {
                meta.department_id.as_deref() == Some(&department_id)
                    && meta.project_id.is_none()
                    && state.can_read_session(&caller, meta)
            })
            .ok_or_else(|| api_err(StatusCode::FORBIDDEN, "Managed department session required"))?;
        if branch.is_none() {
            branch = meta
                .task_branch
                .clone()
                .or_else(|| {
                    run_host_git(&meta.cwd, &["rev-parse", "--abbrev-ref", "HEAD"], None).ok()
                });
        }
        if sha.is_none() {
            sha = run_host_git(&meta.cwd, &["rev-parse", "--verify", "HEAD"], None)
                .ok()
                .or(meta.baseline_sha);
        }
    }

    let branch = branch.unwrap_or_else(|| "bot/dev-engineer/delivery".to_string());
    let sha = sha.unwrap_or_else(|| "HEAD".to_string());
    if is_protected_or_deleted_git_ref(&branch, Some(&sha)) {
        return Err(api_err(
            StatusCode::BAD_REQUEST,
            format!(
                "R&D gate requires an isolated delivery branch; protected or deleted ref `{branch}` is blocked"
            ),
        ));
    }

    let repo = req
        .repo
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("local/workspace")
        .to_string();

    let pinned_spec = get_pinned_spec_by_ref(
        &state,
        &department_id,
        req.spec_entry_id.as_deref(),
        req.spec_path.as_deref(),
        req.spec_version,
    );

    let def_id = ensure_standard_rd_workflow(&state, &department_id, &caller.id)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
    let trigger_source = req
        .trigger_source
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("branch_commit");

    let (pipeline_id, wf_run_id, _) = create_pipeline_record(
        &state,
        &department_id,
        trigger_source,
        &repo,
        &branch,
        &sha,
        req.pr_number,
        req.pr_url.as_deref(),
        pinned_spec.as_ref(),
        &caller.id,
        None,
    )
    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let dev_agent_id = state
        .departments
        .active_bot_by_job(&department_id, "dev", None)
        .ok()
        .flatten();

    let wf_args = json!({
        "repo": repo,
        "branch": branch,
        "target_commit_sha": sha,
        "pr_number": req.pr_number,
        "spec_path": pinned_spec.as_ref().map(|s| s.path.clone()).unwrap_or_default(),
        "spec_version": pinned_spec.as_ref().map(|s| s.version).unwrap_or(0),
        "skip_dev": !req.run_dev_stage,
        "source_session":req.session_id,
        "dev_agent_id": dev_agent_id,
    });

    let view = launch_rd_pipeline_execution(
        state,
        pipeline_id,
        wf_run_id,
        department_id,
        def_id,
        caller.id,
        wf_args,
    )
    .await
    .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;

    Ok(Json(view))
}

#[derive(Debug, Default, Deserialize)]
struct WebhookQuery {
    #[serde(default)]
    wait: bool,
}

async fn gitea_webhook_handler(
    State(state): State<Arc<GatewayState>>,
    AxumPath(department_id): AxumPath<String>,
    headers: HeaderMap,
    Query(q): Query<WebhookQuery>,
    body: Bytes,
) -> Result<(StatusCode, Json<Value>), ApiErr> {
    if state.is_draining() {
        return Err(api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "Daemon is draining for maintenance",
        ));
    }

    let hmac_secret: String = state
        .workflows
        .conn
        .lock()
        .query_row(
            "SELECT hmac_secret FROM rd_webhook_configs WHERE department_id = ?1",
            [&department_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| api_err(StatusCode::UNAUTHORIZED, "Webhook secret not configured"))?;

    if !verify_gitea_webhook_signature(&headers, &hmac_secret, &body) {
        return Err(api_err(
            StatusCode::UNAUTHORIZED,
            "Invalid or missing X-Gitea-Signature HMAC-SHA256 digest",
        ));
    }

    let event_type = headers
        .get("x-gitea-event")
        .or_else(|| headers.get("x-github-event"))
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "push".to_string());

    let payload_digest = blake3::hash(&body).to_hex().to_string();
    let delivery_id = headers
        .get("x-gitea-delivery")
        .or_else(|| headers.get("x-github-delivery"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("digest_{}", &payload_digest[..24]));

    {
        let conn = state.workflows.conn.lock();
        if let Some((existing_pid, existing_status)) = conn
            .query_row(
                "SELECT pipeline_id, status FROM rd_webhook_deliveries
                 WHERE department_id = ?1 AND delivery_id = ?2",
                params![department_id, delivery_id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        {
            return Ok((
                StatusCode::OK,
                Json(json!({
                    "deduplicated": true,
                    "delivery_id": delivery_id,
                    "status": existing_status,
                    "pipeline_id": existing_pid,
                })),
            ));
        }
    }

    let payload: Value = serde_json::from_slice(&body)
        .map_err(|_| api_err(StatusCode::BAD_REQUEST, "Malformed JSON webhook payload"))?;

    let dept_owner: String = state
        .departments
        .database()
        .query_row(
            "SELECT owner_principal_id FROM departments WHERE id = ?1 AND status = 'active'",
            [&department_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or_else(|| api_err(StatusCode::NOT_FOUND, "Active department not found"))?;

    let repo = payload
        .pointer("/repository/full_name")
        .and_then(|v| v.as_str())
        .unwrap_or("gitea/repository")
        .to_string();

    let (trigger_source, branch, target_sha, pr_number, pr_url, context_text) =
        match event_type.as_str() {
            "pull_request" => {
                let action = payload
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if !matches!(action, "opened" | "synchronized" | "synchronize" | "reopened") {
                    state
                        .workflows
                        .conn
                        .lock()
                        .execute(
                            "INSERT OR IGNORE INTO rd_webhook_deliveries
                             (department_id, delivery_id, event_type, payload_digest, pipeline_id, status, received_at_ms)
                             VALUES (?1, ?2, ?3, ?4, NULL, 'ignored_pr_action', ?5)",
                            params![department_id, delivery_id, event_type, payload_digest, now_ms()],
                        )
                        .ok();
                    return Ok((
                        StatusCode::OK,
                        Json(json!({
                            "ignored": true,
                            "reason": format!("non_trigger_pr_action:{action}"),
                        })),
                    ));
                }
                let head_ref = payload
                    .pointer("/pull_request/head/ref")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let head_sha = payload
                    .pointer("/pull_request/head/sha")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let pr_num = payload
                    .pointer("/pull_request/number")
                    .or_else(|| payload.get("number"))
                    .and_then(|v| v.as_i64());
                let html_url = payload
                    .pointer("/pull_request/html_url")
                    .and_then(|v| v.as_str())
                    .map(ToOwned::to_owned);
                let body_text = payload
                    .pointer("/pull_request/body")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                (
                    "gitea_pull_request",
                    head_ref,
                    head_sha,
                    pr_num,
                    html_url,
                    body_text,
                )
            }
            "push" => {
                let git_ref = payload.get("ref").and_then(|v| v.as_str()).unwrap_or("");
                let after_sha = payload.get("after").and_then(|v| v.as_str()).unwrap_or("");
                if is_protected_or_deleted_git_ref(git_ref, Some(after_sha)) {
                    state
                        .workflows
                        .conn
                        .lock()
                        .execute(
                            "INSERT OR IGNORE INTO rd_webhook_deliveries
                             (department_id, delivery_id, event_type, payload_digest, pipeline_id, status, received_at_ms)
                             VALUES (?1, ?2, ?3, ?4, NULL, 'ignored_protected_or_deleted_ref', ?5)",
                            params![department_id, delivery_id, event_type, payload_digest, now_ms()],
                        )
                        .ok();
                    return Ok((
                        StatusCode::OK,
                        Json(json!({
                            "ignored": true,
                            "reason": "protected_or_deleted_ref",
                            "ref": git_ref,
                        })),
                    ));
                }
                let branch = git_ref
                    .strip_prefix("refs/heads/")
                    .unwrap_or(git_ref)
                    .to_string();
                let commit_msg = payload
                    .pointer("/head_commit/message")
                    .or_else(|| payload.pointer("/commits/0/message"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                (
                    "gitea_push",
                    branch,
                    after_sha.to_string(),
                    None,
                    None,
                    commit_msg,
                )
            }
            other => {
                return Ok((
                    StatusCode::OK,
                    Json(json!({
                        "ignored": true,
                        "reason": format!("unsupported_event:{other}"),
                    })),
                ));
            }
        };

    if is_protected_or_deleted_git_ref(&branch, Some(&target_sha)) || target_sha.trim().is_empty() {
        return Ok((
            StatusCode::OK,
            Json(json!({
                "ignored": true,
                "reason": "protected_or_empty_head",
            })),
        ));
    }

    let pinned_spec = if let Some((spec_path, spec_ver)) = extract_spec_ref_from_text(&context_text)
    {
        get_pinned_spec_by_ref(&state, &department_id, None, Some(&spec_path), spec_ver)
    } else {
        get_pinned_spec_by_ref(&state, &department_id, None, None, None)
    };

    let def_id = ensure_standard_rd_workflow(&state, &department_id, &dept_owner)
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;

    let (pipeline_id, wf_run_id, duplicate) = create_pipeline_record(
        &state,
        &department_id,
        trigger_source,
        &repo,
        &branch,
        &target_sha,
        pr_number,
        pr_url.as_deref(),
        pinned_spec.as_ref(),
        &dept_owner,
        Some((&delivery_id, &event_type, &payload_digest, &hmac_secret)),
    )
    .map_err(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    if duplicate {
        return Ok((
            StatusCode::OK,
            Json(
                json!({"deduplicated":true,"delivery_id":delivery_id,"pipeline_id":pipeline_id,"status":"accepted"}),
            ),
        ));
    }

    let dev_agent_id = state
        .departments
        .active_bot_by_job(&department_id, "dev", None)
        .ok()
        .flatten();

    let wf_args = json!({
        "repo": repo,
        "branch": branch,
        "target_commit_sha": target_sha,
        "pr_number": pr_number,
        "spec_path": pinned_spec.as_ref().map(|s| s.path.clone()).unwrap_or_default(),
        "spec_version": pinned_spec.as_ref().map(|s| s.version).unwrap_or(0),
        "skip_dev": true,
        "base_sha":payload.pointer("/pull_request/base/sha").or_else(||payload.get("before")),
        "dev_agent_id": dev_agent_id,
    });

    if q.wait {
        let view = launch_rd_pipeline_execution(
            state,
            pipeline_id,
            wf_run_id,
            department_id,
            def_id,
            dept_owner,
            wf_args,
        )
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e.to_string()))?;
        return Ok((
            StatusCode::OK,
            Json(json!({
                "accepted": true,
                "deduplicated": false,
                "delivery_id": delivery_id,
                "pipeline": view,
            })),
        ));
    }

    let bg_state = state.clone();
    let pid_clone = pipeline_id.clone();
    let wfid_clone = wf_run_id.clone();
    tokio::spawn(async move {
        let _ = launch_rd_pipeline_execution(
            bg_state,
            pid_clone,
            wfid_clone,
            department_id,
            def_id,
            dept_owner,
            wf_args,
        )
        .await;
    });

    Ok((
        StatusCode::ACCEPTED,
        Json(json!({
            "accepted": true,
            "deduplicated": false,
            "delivery_id": delivery_id,
            "pipeline_id": pipeline_id,
            "workflow_run_id": wf_run_id,
            "verdict": "running",
        })),
    ))
}

pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route(
            "/api/departments/{department_id}/rd-pipeline/status",
            get(department_status),
        )
        .route("/api/rd-pipeline/status", get(get_rd_status_handler))
        .route(
            "/api/rd-pipeline/bootstrap",
            post(bootstrap_rd_pipeline_handler),
        )
        .route(
            "/api/sessions/{session_id}/rd-specs/publish",
            post(publish_session_rd_spec_handler),
        )
        .route(
            "/api/departments/{department_id}/rd-pipeline/webhook-config",
            put(put_webhook_config_handler),
        )
        .route(
            "/api/departments/{department_id}/rd-pipeline/runs",
            post(start_rd_pipeline_handler),
        )
        .route(
            "/api/webhooks/gitea/{department_id}",
            post(gitea_webhook_handler),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4231_hmac_sha256_and_protected_ref_filtering() {
        // RFC 4231 Test Case 2: Key = "Jefe", Data = "what do ya want for nothing?"
        let mac = compute_hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            mac,
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );

        assert!(is_protected_or_deleted_git_ref("refs/heads/main", None));
        assert!(is_protected_or_deleted_git_ref("master", None));
        assert!(is_protected_or_deleted_git_ref("refs/heads/release/2.1", None));
        assert!(is_protected_or_deleted_git_ref("refs/heads/hotfix/cve", None));
        assert!(is_protected_or_deleted_git_ref("refs/tags/v1.0.0", None));
        assert!(is_protected_or_deleted_git_ref(
            "refs/heads/bot/dev-engineer/feat",
            Some("0000000000000000000000000000000000000000")
        ));
        assert!(!is_protected_or_deleted_git_ref(
            "refs/heads/bot/dev-engineer/bulk-transfer",
            Some("a1b2c3d4e5f60718293a4b5c6d7e8f9012345678")
        ));
    }
}
