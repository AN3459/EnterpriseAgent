//! Rhai Workflow Store, Gateway `WorkflowHost` implementation, and routine bindings.

use std::path::Path;
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Json, Router, routing::post};
use dashmap::DashMap;
use ea_core::workflow::{
    AgentOpts, AgentResult, HostError, WorkflowHost, WorkflowOutcome,
    run_enterprise_workflow_with_host, validate_script,
};
use ea_protocol::{AgentMode, EventMsg, Op, Submission, TurnEndStatus, now_ms};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::GatewayState;
use crate::authz::signed;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowDefinitionRecord {
    pub definition_id: String,
    pub version: i64,
    pub department_id: String,
    pub name: String,
    pub script_body: String,
    pub script_digest: String,
    pub args_schema: Value,
    pub phases: Vec<String>,
    pub allowed_jobs: Vec<String>,
    pub allowed_tools: Vec<String>,
    pub budget: Value,
    pub approved_by: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutineBindingRecord {
    pub routine_id: String,
    pub definition_id: String,
    pub definition_version: i64,
    pub department_id: String,
    pub agent_id: String,
    pub authority_scope: String,
    #[serde(default)]
    pub rotation_agent_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowStepRecord {
    pub workflow_run_id: String,
    pub step_key: String,
    pub child_run_id: Option<String>,
    pub job_code: String,
    pub agent_id: String,
    pub input_digest: String,
    pub output: Option<Value>,
    pub status: String,
    pub tokens_used: u64,
    pub duration_ms: u64,
    pub recorded_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaintenanceItemRecord {
    pub item_key: String,
    pub department_id: String,
    pub project_id: String,
    pub advisory_id: String,
    pub package_name: String,
    pub status: String,
    pub owner_principal_id: Option<String>,
    pub pr_ref: Option<String>,
    pub deferred_until_ms: Option<i64>,
    pub updated_at_ms: i64,
}

pub struct WorkflowStore {
    pub(crate) conn: Mutex<Connection>,
    active_cancels: DashMap<String, CancellationToken>,
}

impl WorkflowStore {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let mut conn = xai_sqlite_journal::JournalMode::for_db_path(path).open(path)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(include_str!("workflow.sql"))?;
        tx.execute_batch(include_str!("rd_pipeline.sql"))?;
        for alter in [
            "ALTER TABLE rd_webhook_configs ADD COLUMN pregate_short_circuit INTEGER NOT NULL DEFAULT 1",
            "ALTER TABLE workflow_runs ADD COLUMN parent_workflow_run_id TEXT",
            "ALTER TABLE workflow_step_ledger ADD COLUMN model_turn_status TEXT",
            "ALTER TABLE workflow_step_ledger ADD COLUMN run_state TEXT",
            "ALTER TABLE workflow_step_ledger ADD COLUMN verified INTEGER",
            "ALTER TABLE workflow_step_ledger ADD COLUMN evidence_json TEXT",
            "ALTER TABLE workflow_step_ledger ADD COLUMN external_receipt TEXT",
        ] {
            if let Err(err) = tx.execute(alter, [])
                && !err.to_string().contains("duplicate column")
            {
                return Err(err.into());
            }
        }
        tx.commit()?;
        Ok(Self {
            conn: Mutex::new(conn),
            active_cancels: DashMap::new(),
        })
    }

    pub fn register_definition(&self, def: &WorkflowDefinitionRecord) -> anyhow::Result<()> {
        anyhow::ensure!(
            matches!(def.status.as_str(), "draft" | "published" | "revoked"),
            "invalid workflow definition status `{}`",
            def.status
        );
        if def.status != "revoked" {
            let script = def.script_body.clone();
            let handle = std::thread::Builder::new()
                .name("ea-wf-def-validate".to_string())
                .spawn(move || validate_script(&script, None))?;
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("workflow validator panicked"))?
                .map_err(|e| anyhow::anyhow!("invalid workflow script: {e}"))?;
        }
        let digest = blake3::hash(def.script_body.as_bytes()).to_hex().to_string();
        let now = now_ms();
        self.conn.lock().execute(
            "INSERT INTO workflow_definitions (
                definition_id, version, department_id, name, script_body, script_digest,
                args_schema_json, phases_json, allowed_jobs_json, allowed_tools_json,
                budget_json, approved_by, status, created_at_ms, updated_at_ms
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?14)
            ON CONFLICT(definition_id, version) DO UPDATE SET
                name=excluded.name,
                script_body=excluded.script_body,
                script_digest=excluded.script_digest,
                args_schema_json=excluded.args_schema_json,
                phases_json=excluded.phases_json,
                allowed_jobs_json=excluded.allowed_jobs_json,
                allowed_tools_json=excluded.allowed_tools_json,
                budget_json=excluded.budget_json,
                approved_by=excluded.approved_by,
                status=excluded.status,
                updated_at_ms=excluded.updated_at_ms",
            params![
                def.definition_id,
                def.version,
                def.department_id,
                def.name,
                def.script_body,
                digest,
                def.args_schema.to_string(),
                serde_json::to_string(&def.phases)?,
                serde_json::to_string(&def.allowed_jobs)?,
                serde_json::to_string(&def.allowed_tools)?,
                def.budget.to_string(),
                def.approved_by,
                def.status,
                now,
            ],
        )?;
        Ok(())
    }

    pub fn set_definition_status(
        &self,
        definition_id: &str,
        version: i64,
        status: &str,
    ) -> anyhow::Result<bool> {
        anyhow::ensure!(matches!(status, "draft" | "published" | "revoked"));
        let n = self.conn.lock().execute(
            "UPDATE workflow_definitions SET status=?1, updated_at_ms=?2
             WHERE definition_id=?3 AND version=?4",
            params![status, now_ms(), definition_id, version],
        )?;
        Ok(n == 1)
    }

    pub fn get_published_definition(
        &self,
        department_id: &str,
        definition_id: &str,
        version: Option<i64>,
    ) -> anyhow::Result<WorkflowDefinitionRecord> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT definition_id, version, department_id, name, script_body, script_digest,
                        args_schema_json, phases_json, allowed_jobs_json, allowed_tools_json,
                        budget_json, approved_by, status
                 FROM workflow_definitions
                 WHERE department_id=?1 AND definition_id=?2
                   AND (?3 IS NULL OR version=?3)
                   AND status='published'
                 ORDER BY version DESC LIMIT 1",
                params![department_id, definition_id, version],
                |r| {
                    let args_raw: String = r.get(6)?;
                    let phases_raw: String = r.get(7)?;
                    let jobs_raw: String = r.get(8)?;
                    let tools_raw: String = r.get(9)?;
                    let budget_raw: String = r.get(10)?;
                    Ok(WorkflowDefinitionRecord {
                        definition_id: r.get(0)?,
                        version: r.get(1)?,
                        department_id: r.get(2)?,
                        name: r.get(3)?,
                        script_body: r.get(4)?,
                        script_digest: r.get(5)?,
                        args_schema: serde_json::from_str(&args_raw).unwrap_or_else(|_| json!({})),
                        phases: serde_json::from_str(&phases_raw).unwrap_or_default(),
                        allowed_jobs: serde_json::from_str(&jobs_raw).unwrap_or_default(),
                        allowed_tools: serde_json::from_str(&tools_raw).unwrap_or_default(),
                        budget: serde_json::from_str(&budget_raw).unwrap_or_else(|_| json!({})),
                        approved_by: r.get(11)?,
                        status: r.get(12)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("published workflow `{definition_id}` not found"))?;
        Ok(row)
    }

    pub fn bind_routine(&self, binding: &RoutineBindingRecord) -> anyhow::Result<()> {
        let _ = self.get_published_definition(
            &binding.department_id,
            &binding.definition_id,
            Some(binding.definition_version),
        )?;
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        anyhow::ensure!(
            !tx.prepare("SELECT 1 FROM routine_bindings WHERE routine_id=? AND department_id<>?")?
                .exists(params![binding.routine_id, binding.department_id])?,
            "routine_department_mismatch"
        );
        tx.execute(
            "INSERT INTO routine_bindings(routine_id,definition_id,definition_version,department_id,agent_id,authority_scope,created_at_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7)
             ON CONFLICT(routine_id) DO UPDATE SET
               definition_id=excluded.definition_id,
               definition_version=excluded.definition_version,
               department_id=excluded.department_id,
               agent_id=excluded.agent_id,
               authority_scope=excluded.authority_scope",
            params![
                binding.routine_id,
                binding.definition_id,
                binding.definition_version,
                binding.department_id,
                binding.agent_id,
                binding.authority_scope,
                now_ms(),
            ],
        )?;
        crate::proactive::configure_duty(&tx, binding)?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_routine_binding(&self, routine_id: &str) -> anyhow::Result<Option<RoutineBindingRecord>> {
        Ok(self
            .conn
            .lock()
            .query_row(
                "SELECT routine_id, definition_id, definition_version, department_id, agent_id, authority_scope,COALESCE((SELECT rotation_agent_ids FROM department_routines d WHERE d.routine_id=routine_bindings.routine_id),'[]')
                 FROM routine_bindings WHERE routine_id=?1",
                [routine_id],
                |r| {
                    Ok(RoutineBindingRecord {
                        routine_id: r.get(0)?,
                        definition_id: r.get(1)?,
                        definition_version: r.get(2)?,
                        department_id: r.get(3)?,
                        agent_id: r.get(4)?,
                        authority_scope: r.get(5)?,
                        rotation_agent_ids:serde_json::from_str(&r.get::<_,String>(6)?).unwrap_or_default(),
                    })
                },
            )
            .optional()?)
    }

    pub fn claim_routine_trigger(&self, routine_id: &str, schedule_key: &str) -> anyhow::Result<bool> {
        let mut conn=self.conn.lock();
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO routine_trigger_dedup(routine_id, schedule_key, status, triggered_at_ms)
             VALUES(?1, ?2, 'claimed', ?3)",
            params![routine_id, schedule_key, now_ms()],
        )?;
        if inserted == 1 {
            crate::proactive::assign_duty(&tx, routine_id, schedule_key)?;
        }
        tx.commit()?;
        Ok(inserted == 1)
    }

    pub fn update_routine_trigger(
        &self,
        routine_id: &str,
        schedule_key: &str,
        workflow_run_id: Option<&str>,
        session_id: Option<&str>,
        status: &str,
    ) {
        let _ = self.conn.lock().execute(
            "UPDATE routine_trigger_dedup
             SET workflow_run_id=COALESCE(?1, workflow_run_id),
                 session_id=COALESCE(?2, session_id),
                 status=?3
             WHERE routine_id=?4 AND schedule_key=?5",
            params![workflow_run_id, session_id, status, routine_id, schedule_key],
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_noop_workflow_run(
        &self,
        workflow_run_id: &str,
        def: &WorkflowDefinitionRecord,
        requester_id: &str,
        args: &Value,
        state: &str,
        result: &Value,
        config: &ea_protocol::DaemonConfig,
    ) -> anyhow::Result<()> {
        let now = now_ms();
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO workflow_runs(
                workflow_run_id, root_run_id, definition_id, definition_version,
                department_id, requester_id, current_phase, journal_path,
                args_json, state, result_json, created_at_ms, updated_at_ms
            ) VALUES (?1,?2,?3,?4,?5,?6,'preflight','',?7,?8,?9,?10,?10)
            ON CONFLICT(workflow_run_id) DO UPDATE SET
                state=excluded.state, result_json=excluded.result_json, updated_at_ms=excluded.updated_at_ms",
            params![
                workflow_run_id,
                Uuid::new_v4().to_string(),
                def.definition_id,
                def.version,
                def.department_id,
                requester_id,
                args.to_string(),
                state,
                result.to_string(),
                now,
            ],
        )?;
        crate::collaboration::admit_workflow(
            &tx,
            crate::collaboration::Limits::deployment(config, &def.department_id),
            workflow_run_id,
            None,
        )?;
        tx.commit()?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn upsert_maintenance_item(
        &self,
        department_id: &str,
        project_id: &str,
        advisory_id: &str,
        package_name: &str,
        status: &str,
        owner_principal_id: Option<&str>,
        pr_ref: Option<&str>,
        deferred_until_ms: Option<i64>,
    ) -> anyhow::Result<MaintenanceItemRecord> {
        let key = format!("{department_id}:{project_id}:{advisory_id}");
        let now = now_ms();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO maintenance_items(
                item_key, department_id, project_id, advisory_id, package_name,
                status, owner_principal_id, pr_ref, deferred_until_ms, updated_at_ms
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
             ON CONFLICT(item_key) DO UPDATE SET
                package_name=excluded.package_name,
                status=excluded.status,
                owner_principal_id=COALESCE(excluded.owner_principal_id, maintenance_items.owner_principal_id),
                pr_ref=COALESCE(maintenance_items.pr_ref, excluded.pr_ref),
                deferred_until_ms=COALESCE(excluded.deferred_until_ms, maintenance_items.deferred_until_ms),
                updated_at_ms=excluded.updated_at_ms",
            params![
                key,
                department_id,
                project_id,
                advisory_id,
                package_name,
                status,
                owner_principal_id,
                pr_ref,
                deferred_until_ms,
                now,
            ],
        )?;
        Ok(conn.query_row(
            "SELECT item_key, department_id, project_id, advisory_id, package_name,
                    status, owner_principal_id, pr_ref, deferred_until_ms, updated_at_ms
             FROM maintenance_items WHERE item_key=?1",
            [&key],
            |r| {
                Ok(MaintenanceItemRecord {
                    item_key: r.get(0)?,
                    department_id: r.get(1)?,
                    project_id: r.get(2)?,
                    advisory_id: r.get(3)?,
                    package_name: r.get(4)?,
                    status: r.get(5)?,
                    owner_principal_id: r.get(6)?,
                    pr_ref: r.get(7)?,
                    deferred_until_ms: r.get(8)?,
                    updated_at_ms: r.get(9)?,
                })
            },
        )?)
    }

    pub fn list_maintenance_items(&self, department_id: &str) -> anyhow::Result<Vec<MaintenanceItemRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT item_key, department_id, project_id, advisory_id, package_name,
                    status, owner_principal_id, pr_ref, deferred_until_ms, updated_at_ms
             FROM maintenance_items WHERE department_id=?1 ORDER BY updated_at_ms DESC, item_key",
        )?;
        let rows = stmt
            .query_map([department_id], |r| {
                Ok(MaintenanceItemRecord {
                    item_key: r.get(0)?,
                    department_id: r.get(1)?,
                    project_id: r.get(2)?,
                    advisory_id: r.get(3)?,
                    package_name: r.get(4)?,
                    status: r.get(5)?,
                    owner_principal_id: r.get(6)?,
                    pr_ref: r.get(7)?,
                    deferred_until_ms: r.get(8)?,
                    updated_at_ms: r.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn cancel_workflow_run(&self, workflow_run_id: &str) -> bool {
        let signalled = if let Some(cancel) = self.active_cancels.get(workflow_run_id) {
            cancel.cancel();
            true
        } else {
            false
        };
        let _ = self.conn.lock().execute(
            "UPDATE workflow_runs SET state='cancelled', updated_at_ms=?2
             WHERE workflow_run_id=?1 AND state IN ('running','queued','waiting_approval')",
            params![workflow_run_id, now_ms()],
        );
        signalled
    }

    pub fn list_workflows(&self, department_id: &str) -> anyhow::Result<Vec<WorkflowDefinitionRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT definition_id, version, department_id, name, script_body, script_digest,
                    args_schema_json, phases_json, allowed_jobs_json, allowed_tools_json,
                    budget_json, approved_by, status
             FROM workflow_definitions
             WHERE department_id=?1
             ORDER BY definition_id ASC, version DESC",
        )?;
        let rows = stmt
            .query_map([department_id], |r| {
                let args_raw: String = r.get(6)?;
                let phases_raw: String = r.get(7)?;
                let jobs_raw: String = r.get(8)?;
                let tools_raw: String = r.get(9)?;
                let budget_raw: String = r.get(10)?;
                Ok(WorkflowDefinitionRecord {
                    definition_id: r.get(0)?,
                    version: r.get(1)?,
                    department_id: r.get(2)?,
                    name: r.get(3)?,
                    script_body: r.get(4)?,
                    script_digest: r.get(5)?,
                    args_schema: serde_json::from_str(&args_raw).unwrap_or_else(|_| json!({})),
                    phases: serde_json::from_str(&phases_raw).unwrap_or_default(),
                    allowed_jobs: serde_json::from_str(&jobs_raw).unwrap_or_default(),
                    allowed_tools: serde_json::from_str(&tools_raw).unwrap_or_default(),
                    budget: serde_json::from_str(&budget_raw).unwrap_or_else(|_| json!({})),
                    approved_by: r.get(11)?,
                    status: r.get(12)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn list_workflow_runs(
        &self,
        department_id: &str,
        requester_filter: Option<&str>,
    ) -> anyhow::Result<Vec<Value>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT workflow_run_id, root_run_id, definition_id, definition_version,
                    department_id, requester_id, current_phase, journal_path,
                    args_json, state, result_json, created_at_ms, updated_at_ms, parent_workflow_run_id,
                    (SELECT COALESCE(SUM(tokens_used),0) FROM workflow_step_ledger l
                     WHERE l.workflow_run_id=workflow_runs.workflow_run_id)
             FROM workflow_runs
             WHERE department_id=?1 AND (?2 IS NULL OR requester_id=?2)
             ORDER BY updated_at_ms DESC
             LIMIT 100",
        )?;
        let rows = stmt
            .query_map(params![department_id, requester_filter], |r| {
                let args_raw: String = r.get(8)?;
                let result_raw: Option<String> = r.get(10)?;
                Ok(json!({
                    "workflow_run_id": r.get::<_, String>(0)?,
                    "root_run_id": r.get::<_, String>(1)?,
                    "definition_id": r.get::<_, String>(2)?,
                    "definition_version": r.get::<_, i64>(3)?,
                    "department_id": r.get::<_, String>(4)?,
                    "requester_id": r.get::<_, String>(5)?,
                    "current_phase": r.get::<_, Option<String>>(6)?,
                    "journal_path": r.get::<_, String>(7)?,
                    "args": serde_json::from_str::<Value>(&args_raw).unwrap_or(Value::Null),
                    "state": r.get::<_, String>(9)?,
                    "result": result_raw.and_then(|s| serde_json::from_str::<Value>(&s).ok()),
                    "created_at_ms": r.get::<_, i64>(11)?,
                    "updated_at_ms": r.get::<_, i64>(12)?,
                    "parent_workflow_run_id": r.get::<_, Option<String>>(13)?,
                    "tokens_used": r.get::<_, i64>(14)?,
                    "elapsed_ms": r.get::<_, i64>(12)?.saturating_sub(r.get::<_, i64>(11)?),
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_workflow_run(&self, workflow_run_id: &str) -> anyhow::Result<Option<Value>> {
        let conn = self.conn.lock();
        let run = conn
            .query_row(
                "SELECT workflow_run_id, root_run_id, definition_id, definition_version,
                        department_id, requester_id, current_phase, journal_path,
                        args_json, state, result_json, created_at_ms, updated_at_ms, parent_workflow_run_id
                 FROM workflow_runs WHERE workflow_run_id=?1",
                [workflow_run_id],
                |r| {
                    let args_raw: String = r.get(8)?;
                    let result_raw: Option<String> = r.get(10)?;
                    Ok(json!({
                        "workflow_run_id": r.get::<_, String>(0)?,
                        "root_run_id": r.get::<_, String>(1)?,
                        "definition_id": r.get::<_, String>(2)?,
                        "definition_version": r.get::<_, i64>(3)?,
                        "department_id": r.get::<_, String>(4)?,
                        "requester_id": r.get::<_, String>(5)?,
                        "current_phase": r.get::<_, Option<String>>(6)?,
                        "journal_path": r.get::<_, String>(7)?,
                        "args": serde_json::from_str::<Value>(&args_raw).unwrap_or(Value::Null),
                        "state": r.get::<_, String>(9)?,
                        "result": result_raw.and_then(|s| serde_json::from_str::<Value>(&s).ok()),
                        "created_at_ms": r.get::<_, i64>(11)?,
                        "updated_at_ms": r.get::<_, i64>(12)?,
                        "parent_workflow_run_id": r.get::<_, Option<String>>(13)?,
                    }))
                },
            )
            .optional()?;
        let Some(mut obj) = run else {
            return Ok(None);
        };
        let mut stmt = conn.prepare(
            "SELECT workflow_run_id, step_key, child_run_id, job_code, agent_id,
                    input_digest, output_json, status, tokens_used, duration_ms, recorded_at_ms
             FROM workflow_step_ledger WHERE workflow_run_id=?1 ORDER BY recorded_at_ms, step_key",
        )?;
        let steps: Vec<WorkflowStepRecord> = stmt
            .query_map([workflow_run_id], |r| {
                let output_raw: Option<String> = r.get(6)?;
                Ok(WorkflowStepRecord {
                    workflow_run_id: r.get(0)?,
                    step_key: r.get(1)?,
                    child_run_id: r.get(2)?,
                    job_code: r.get(3)?,
                    agent_id: r.get(4)?,
                    input_digest: r.get(5)?,
                    output: output_raw.and_then(|s| serde_json::from_str(&s).ok()),
                    status: r.get(7)?,
                    tokens_used: r.get::<_, i64>(8)?.max(0) as u64,
                    duration_ms: r.get::<_, i64>(9)?.max(0) as u64,
                    recorded_at_ms: r.get(10)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        obj["steps"] = serde_json::to_value(&steps)?;
        Ok(Some(obj))
    }
}

fn validate_args_against_schema(args: &Value, schema: &Value) -> anyhow::Result<()> {
    let Some(required) = schema.get("required").and_then(|v| v.as_array()) else {
        return Ok(());
    };
    let obj = args
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("workflow args must be a JSON object"))?;
    for key in required.iter().filter_map(|v| v.as_str()) {
        anyhow::ensure!(obj.contains_key(key), "missing required workflow arg `{key}`");
    }
    Ok(())
}

fn extract_json_payload(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        return Some(val);
    }
    if let Some(start) = trimmed.find('{')
        && let Some(end) = trimmed.rfind('}')
        && end >= start
        && let Ok(val) = serde_json::from_str::<Value>(&trimmed[start..=end])
    {
        return Some(val);
    }
    None
}

fn validate_output_against_schema(output: &Value, schema: &Value) -> Result<(), String> {
    let Some(required) = schema.get("required").and_then(|v| v.as_array()) else {
        return Ok(());
    };
    let Some(obj) = output.as_object() else {
        return Err("workflow_output_schema_mismatch: expected JSON object".to_string());
    };
    for key in required.iter().filter_map(|v| v.as_str()) {
        if !obj.contains_key(key) {
            return Err(format!(
                "workflow_output_schema_mismatch: missing required field `{key}`"
            ));
        }
    }
    Ok(())
}

pub struct GatewayWorkflowHost {
    state: Weak<GatewayState>,
    workflow_run_id: String,
    root_run_id: uuid::Uuid,
    definition: WorkflowDefinitionRecord,
    requester_id: String,
    snapshot: Option<crate::rd_pipeline::snapshot::Snapshot>,
    last_dev_agent_id: parking_lot::Mutex<Option<String>>,
    worker_sessions: DashMap<String, String>,
    pin: Option<(String, i64)>,
    cancel: CancellationToken,
}

impl GatewayWorkflowHost {
    async fn resolve_job_session(
        &self,
        state: &Arc<GatewayState>,
        target_agent_id: &str,
        readonly: bool,
        job: &str,
        blind: bool,
    ) -> Result<ea_core::SessionHandle, HostError> {
        let gate = self.snapshot.as_ref().map(|s| (s, job));
        let key = format!("{target_agent_id}:{}", if readonly { "ro" } else { "rw" });
        if !blind
            && let Some(sid) = self.worker_sessions.get(&key).map(|s| s.clone())
            && let Some(handle) = state.ensure_session_loaded(&sid).await
        {
            return Ok(handle);
        }
        let meta = state
            .create_scoped_session(
                Some(format!("Workflow · {}", self.definition.name)),
                None,
                readonly.then_some(AgentMode::Plan),
                None,
                None,
                Some(target_agent_id.to_string()),
                Some(self.requester_id.clone()),
                None,
                Some(if gate.is_some(){"wfs_rd_"}else{"wfs_"}),
                if gate.is_some() || readonly || self.definition.approved_by.is_none() { None }
                else { crate::desktop_origin::project(&self.definition.budget,&self.definition.allowed_tools) },
                gate,
            )
            .await
            .map_err(|e| HostError::Failed(e.to_string()))?;
        let handle = state
            .ensure_session_loaded(&meta.session_id)
            .await
            .ok_or_else(|| HostError::Failed("workflow session failed to load".to_string()))?;
        if !blind {
            self.worker_sessions.insert(key, meta.session_id);
        }
        Ok(handle)
    }
}

#[async_trait]
impl WorkflowHost for GatewayWorkflowHost {
    async fn on_phase(&self, title: &str, _replayed: bool) {
        if let Some(state) = self.state.upgrade() {
            let _ = state.workflows.conn.lock().execute(
                "UPDATE workflow_runs SET current_phase=?1, updated_at_ms=?2 WHERE workflow_run_id=?3",
                params![title, now_ms(), self.workflow_run_id],
            );
        }
    }

    fn parallelism(&self) -> usize {
        let slots = self
            .state
            .upgrade()
            .map_or(1, |s| s.config.read().inference.max_in_flight.clamp(1, 4))
            as usize;
        if self.snapshot.is_some()
            && self.definition.version == 2
            && self.definition.script_body == crate::rd_pipeline::standard_rd_gate_script()
        {
            slots.max(2)
        } else {
            slots
        }
    }
    async fn spawn_agent(&self, seq: u64, mut opts: AgentOpts) -> Result<AgentResult, HostError> {
        if self.cancel.is_cancelled() {
            return Err(HostError::Cancelled);
        }
        if opts.model.is_some() {
            return Err(HostError::Failed(
                "workflow_script_cannot_override_model".to_string(),
            ));
        }
        if opts.fork_context {
            return Err(HostError::Failed(
                "workflow_script_cannot_fork_private_context".to_string(),
            ));
        }

        let state = self
            .state
            .upgrade()
            .ok_or_else(|| HostError::Failed("gateway shut down".to_string()))?;
        if state.is_draining() {
            return Err(HostError::Failed("daemon_draining".to_string()));
        }

        let job_code = opts
            .agent_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("dev")
            .to_string();

        if !self.definition.allowed_jobs.is_empty()
            && !self
                .definition
                .allowed_jobs
                .iter()
                .any(|j| j.eq_ignore_ascii_case(&job_code))
        {
            return Err(HostError::Failed(format!(
                "unauthorized_workflow_job: `{job_code}` is not permitted by definition `{}`",
                self.definition.definition_id
            )));
        }

        let phase_tag = opts.phase.as_deref().unwrap_or("step");
        let label_tag = opts.label.as_deref().unwrap_or("step");
        let step_key = format!("{phase_tag}:{job_code}:{label_tag}:{seq}");
        // A solo SecOps maintenance workflow executes the repair itself. Preserve its
        // assignment unless the workflow requests verification or a read-only review.
        let blind = job_code.eq_ignore_ascii_case("qa")
            || (job_code.eq_ignore_ascii_case("secops")
                && (self.snapshot.is_some()
                    || self.pin.is_some()
                    || self.definition.allowed_jobs.len() != 1
                    || opts.capability_mode.as_deref() == Some("readonly")))
            || [phase_tag, label_tag].iter().any(|s| {
                s.split(|c: char| !c.is_ascii_alphanumeric()).any(|tag| {
                    matches!(tag.to_ascii_lowercase().as_str(), "verification" | "verify" | "review" | "gate")
                })
            });
        let pre = self.snapshot.as_ref().map_or(&Value::Null, |s| &s.receipt);
        if blind {
            opts.prompt = crate::evidence::gate_prompt(
                &job_code,
                pre,
                self.pin.as_ref().map(|(p, v)| (p.as_str(), *v)),
            );
        }
        let input_digest = blake3::hash(opts.prompt.as_bytes()).to_hex().to_string();

        if let Some(cached) = state
            .workflows
            .conn
            .lock()
            .query_row(
                "SELECT agent_id, output_json, status, tokens_used, duration_ms
                 FROM workflow_step_ledger
                 WHERE workflow_run_id=?1 AND step_key=?2 AND input_digest=?3 AND status='completed'",
                params![self.workflow_run_id, step_key, input_digest],
                |r| {
                    let out_raw: Option<String> = r.get(1)?;
                    Ok(AgentResult {
                        agent_id: r.get(0)?,
                        success: true,
                        output: out_raw
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or(Value::Null),
                        cancelled: false,
                        tokens_used: r.get::<_, i64>(3)?.max(0) as u64,
                        duration_ms: r.get::<_, i64>(4)?.max(0) as u64,
                    })
                },
            )
            .optional()
            .map_err(|e| HostError::Failed(e.to_string()))?
        {
            if matches!(job_code.to_ascii_lowercase().as_str(), "dev" | "backend" | "eng") {
                *self.last_dev_agent_id.lock() = Some(cached.agent_id.clone());
            }
            return Ok(cached);
        }

        let is_qa = job_code.eq_ignore_ascii_case("qa")
            || phase_tag.to_ascii_lowercase().contains("qa");
        let last_dev = self.last_dev_agent_id.lock().clone();
        let duty=state.workflows.conn.lock().query_row(
            "SELECT d.agent_id FROM routine_duty d JOIN routine_trigger_dedup t USING(routine_id,schedule_key)
             WHERE t.workflow_run_id=? AND d.department_id=? AND lower(d.job_code)=lower(?)",
            params![self.workflow_run_id,self.definition.department_id,job_code],|r|r.get::<_,String>(0))
            .optional().map_err(|e|HostError::Failed(e.to_string()))?;
        let target_agent = if let Some(id) = duty {
            if is_qa && last_dev.as_ref() == Some(&id) {
                return Err(HostError::Failed("independent_qa_required".into()));
            }
            state
                .agent_store
                .get(&id)
                .map_err(|e| HostError::Failed(e.to_string()))?
                .ok_or_else(|| HostError::Failed("duty_agent_unavailable".into()))?
        } else if is_qa {
            let exclude = last_dev.as_deref().unwrap_or("");
            crate::dispatch::resolve_independent_qa_job(
                &state,
                &self.definition.department_id,
                exclude,
            )
            .map_err(|e| HostError::Failed(e.to_string()))?
            .ok_or_else(|| {
                HostError::Failed(
                    "independent_qa_required: no distinct active QA job exists for human/QA signoff"
                        .to_string(),
                )
            })?
        } else {
            let agent_id = state
                .departments
                .active_bot_by_job(&self.definition.department_id, &job_code, None)
                .map_err(|e| HostError::Failed(e.to_string()))?
                .ok_or_else(|| {
                    HostError::Failed(format!(
                        "missing_department_job: no active `{job_code}` bot in department `{}`",
                        self.definition.department_id
                    ))
                })?;
            state
                .agent_store
                .get(&agent_id)
                .map_err(|e| HostError::Failed(e.to_string()))?
                .ok_or_else(|| HostError::Failed(format!("missing agent `{agent_id}`")))?
        };

        if matches!(
            job_code.to_ascii_lowercase().as_str(),
            "dev" | "backend" | "eng"
        ) {
            *self.last_dev_agent_id.lock() = Some(target_agent.id.clone());
        }

        let readonly = opts.capability_mode.as_deref() == Some("readonly");
        let handle = self
            .resolve_job_session(&state, &target_agent.id, readonly, &job_code, blind)
            .await?;
        let target_sid = handle.meta.lock().session_id.clone();
        if blind {
            let cwd = handle.meta.lock().cwd.clone();
            opts.prompt
                .push_str(&format!("\nWorkspace: {}", json!(cwd)));
            if let Some((path, version)) = &self.pin {
                let spec = crate::bot_conversations::read_shared_artifact(
                    &state,
                    ea_core::bot_router::SharedReadRequest {
                        session_id: target_sid.clone(),
                        agent_id: Some(target_agent.id.clone()),
                        caller_principal_id: self.requester_id.clone(),
                        logical_path: path.clone(),
                        version: Some(*version),
                        conversation_id: None,
                        start_line: None,
                        end_line: None,
                    },
                )
                .await
                .map_err(|_| HostError::Failed("pinned_spec_unavailable".into()))?;
                if spec.version != *version || spec.logical_path != *path {
                    return Err(HostError::Failed("pinned_spec_changed".into()));
                }
                opts.prompt.push_str(&format!(
                    "\nQuoted requirements: {}",
                    crate::evidence::spec_excerpt(&spec.content)
                ));
            }
        }
        let caller = state.agent_store.resolve_principal(&self.requester_id);
        let client_turn_id = format!(
            "wf_{}_{}",
            self.workflow_run_id,
            Uuid::new_v4().simple()
        );

        let baseline_seq = handle.meta.lock().last_seq;
        let mut rx = handle.subscribe();
        let mut step_run = ea_llm::Run::new(ea_llm::Purpose::Delegation);
        step_run.context.root_run_id = self.root_run_id;
        step_run.workflow_step = Some((
            self.workflow_run_id.clone(),
            step_key.clone(),
            input_digest.clone(),
        ));
        if blind {
            step_run.heavy_test_runner_semaphore = Some(state.heavy_test_runner_semaphore.clone());
        }
        step_run.headless = self.snapshot.as_ref().is_some_and(|s| s.webhook);
        if self.cancel.is_cancelled() {
            return Err(HostError::Cancelled);
        }
        step_run.context.department_id = Some(self.definition.department_id.clone());
        step_run.context.principal_id = Some(caller.id.clone());
        step_run.context.agent_id = Some(target_agent.id.clone());
        step_run.context.session_id = Some(target_sid.clone());

        let started_at = std::time::Instant::now();
        step_run
            .enter(|| {
                state.team_bot_queues.submit_inner(
                    &state,
                    &target_agent,
                    &handle,
                    &caller,
                    Submission {
                        id: format!("wf_sub_{}", Uuid::new_v4().simple()),
                        session_id: target_sid.clone(),
                        op: Op::UserTurn {
                            prompt: opts.prompt.clone(),
                            author: None,
                            mentioned_agent_ids: Vec::new(),
                            reply_to_seq: None,
                            attachments: Vec::new(),
                            client_turn_id: Some(client_turn_id.clone()),
                            display_text: None,
                            initiator: Some("bot_delegation".into()),
                            delivery_mode: None,
                            in_reply_to_message_id: None,
                            client_stream_id: None,
                            client_seq: None,
                            pending_attachments: Vec::new(),
                        },
                    },
                    None,
                    None,
                    None,
                )
            })
            .map_err(|e| HostError::Failed(e.to_string()))?;

        let child_run_id = state
            .executions
            .lookup_by_source(&target_sid, &caller.id, "delegation", &client_turn_id);

        let mut reply_text = String::new();
        let mut active_turn_id: Option<String> = None;
        let mut tokens_used = 0u64;
        let end_status = loop {
            tokio::select! {
                _ = self.cancel.cancelled() => {
                    if let Some(ref rid) = child_run_id
                        && let Ok(queue_id) = state.executions.db.lock().query_row(
                            "SELECT queue_id FROM queue_entries WHERE run_id=?1",
                            [rid],
                            |r| r.get::<_, String>(0),
                        )
                    {
                        state.team_bot_queues.cancel_run(&target_agent.id, &queue_id);
                    }
                    break TurnEndStatus::Interrupted;
                }
                ev = rx.recv() => match ev {
                    Ok(event) => {
                        if event.seq <= baseline_seq {
                            continue;
                        }
                        match event.msg {
                            EventMsg::TurnStarted { turn_id, client_turn_id: Some(cid), .. } if cid == client_turn_id && event.turn_id.is_none() => {
                                active_turn_id = Some(turn_id);
                            }
                            EventMsg::TextDelta { delta, .. } if active_turn_id.is_some() && event.turn_id.is_none() => {
                                reply_text.push_str(&delta);
                            }
                            EventMsg::TurnCompleted { turn_id, usage, end, .. } if active_turn_id.as_ref() == Some(&turn_id) && event.turn_id.is_none() => {
                                tokens_used = usage.prompt_tokens + usage.completion_tokens;
                                break end;
                            }
                            EventMsg::TurnDequeued { client_turn_id: Some(cid), .. } if cid == client_turn_id => {
                                break TurnEndStatus::Interrupted;
                            }
                            _ => {}
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        break TurnEndStatus::Failed { error: "session channel closed".into() };
                    }
                }
            }
        };

        let duration_ms = started_at.elapsed().as_millis() as u64;
        if let Some(ref rid) = child_run_id {
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
            loop {
                let settled = state.executions.settled.notified();
                if let Some(st) = state.executions.run_state_by_id(rid)
                    && !matches!(st.as_str(), "accepted" | "queued" | "running" | "verifying")
                {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    break;
                }
                tokio::select! {
                    _ = settled => {}
                    _ = tokio::time::sleep_until(deadline) => break,
                }
            }
        }

        let cancelled = matches!(end_status, TurnEndStatus::Interrupted) || self.cancel.is_cancelled();
        let success = matches!(end_status, TurnEndStatus::Completed) && !cancelled;

        let mut parsed_output = if let Some(schema) = &opts.output_schema {
            if !success {
                json!({ "text": reply_text, "error": format!("{end_status:?}") })
            } else {
                let val = extract_json_payload(&reply_text).ok_or_else(|| {
                    HostError::Failed("workflow_output_schema_mismatch: invalid JSON reply".into())
                })?;
                validate_output_against_schema(&val, schema).map_err(HostError::Failed)?;
                val
            }
        } else {
            extract_json_payload(&reply_text).unwrap_or_else(|| json!({ "text": reply_text }))
        };

        for field in ["summary", "text", "commentary"] {
            if let Some(value) = parsed_output.get_mut(field)
                && let Some(text) = value.as_str()
            {
                *value = json!(crate::evidence::capped(text, 1024));
            }
        }
        let (run_state_opt, run_result_val): (Option<String>, Option<Value>) = if let Some(ref rid) = child_run_id {
            state
                .executions
                .db
                .lock()
                .query_row(
                    "SELECT state, result_json FROM task_runs WHERE run_id=?1",
                    [rid],
                    |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)),
                )
                .ok()
                .map(|(st, res)| {
                    (
                        st,
                        res.and_then(|raw| serde_json::from_str::<Value>(&raw).ok()),
                    )
                })
                .unwrap_or((None, None))
        } else {
            (None, None)
        };
        let verified_opt = run_result_val
            .as_ref()
            .and_then(|v| v.get("verified").and_then(|b| b.as_bool()));
        let failure_tag = run_result_val
            .as_ref()
            .and_then(|v| v.get("failure").and_then(|f| f.as_str()));
        let mut evidence = run_result_val
            .clone()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let commentary = parsed_output
            .get("summary")
            .or_else(|| parsed_output.get("text"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let envelope = json!(crate::evidence::envelope(&evidence, pre, commentary));
        evidence["raw_signals"] = envelope["raw_signals"].clone();
        evidence["commentary"] = envelope["commentary"].clone();
        let evidence_str = Some(evidence.to_string());
        // Only a server-side tool receipt can suppress a future external action.
        let external_receipt = run_result_val
            .as_ref()
            .and_then(|v| v.pointer("/verification/engineering/pr_ref"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty());
        let evidence_failure = failure_tag.is_some()
            || verified_opt == Some(false)
            || (requires_verification(&self.definition.budget, &job_code)
                && verified_opt != Some(true))
            || !claims_match(&parsed_output, run_result_val.as_slice());
        let model_turn_status = match &end_status {
            TurnEndStatus::Completed => "completed",
            TurnEndStatus::Interrupted => "cancelled",
            TurnEndStatus::Failed { .. } => "failed",
        };
        let step_needs_review = !cancelled && success && evidence_failure;
        let step_success = success && !step_needs_review;

        let status_label = if cancelled {
            "cancelled"
        } else if step_needs_review {
            "needs_review"
        } else if step_success {
            "completed"
        } else {
            "failed"
        };

        state
            .workflows
            .conn
            .lock()
            .execute(
                "INSERT INTO workflow_step_ledger(
                workflow_run_id, step_key, child_run_id, job_code, agent_id,
                input_digest, output_json, status, model_turn_status, run_state,
                verified, evidence_json, external_receipt, tokens_used, duration_ms, recorded_at_ms
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
             ON CONFLICT(workflow_run_id, step_key) DO UPDATE SET
                child_run_id=excluded.child_run_id,
                output_json=excluded.output_json,
                status=excluded.status,
                model_turn_status=excluded.model_turn_status,
                run_state=excluded.run_state,
                verified=excluded.verified,
                evidence_json=excluded.evidence_json,
                external_receipt=excluded.external_receipt,
                tokens_used=excluded.tokens_used,
                duration_ms=excluded.duration_ms,
                recorded_at_ms=excluded.recorded_at_ms",
                params![
                    self.workflow_run_id,
                    step_key,
                    child_run_id,
                    job_code,
                    target_agent.id,
                    input_digest,
                    parsed_output.to_string(),
                    status_label,
                    model_turn_status,
                    run_state_opt,
                    verified_opt.map(|b| if b { 1i64 } else { 0i64 }),
                    evidence_str,
                    external_receipt,
                    tokens_used as i64,
                    duration_ms as i64,
                    now_ms(),
                ],
            )
            .map_err(|e| HostError::Failed(e.to_string()))?;

        if cancelled {
            return Err(HostError::Cancelled);
        }
        Ok(AgentResult {
            agent_id: target_agent.id,
            success: step_success,
            output: parsed_output,
            cancelled: false,
            tokens_used,
            duration_ms,
        })
    }
}

fn requires_verification(budget: &Value, job: &str) -> bool {
    budget["require_verified_evidence"].as_bool() == Some(true)
        || budget["require_verified_jobs"]
            .as_array()
            .is_some_and(|jobs| {
                jobs.iter().any(|j| {
                    j.as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case(job))
                })
            })
}

// Check both step output and the script's final projection, including nested maintenance items.
fn claims_match(output: &Value, evidence: &[Value]) -> bool {
    match output {
        Value::Object(fields) => fields.iter().all(|(name, value)| {
            let key = match name.as_str() {
                "pr_url" | "pr_ref" => "pr_ref",
                "commit_sha" => "head_commit",
                _ => return claims_match(value, evidence),
            };
            value.is_null()
                || value.as_str().is_some_and(|claim| {
                    !claim.trim().is_empty()
                        && evidence.iter().any(|ev| {
                            ev["verified"] == true
                                && ev["verification"]["engineering"][key] == claim
                        })
                })
        }),
        Value::Array(items) => items.iter().all(|item| claims_match(item, evidence)),
        _ => true,
    }
}

/// Runs (or resumes from persisted journal + ledger) a published Rhai workflow definition.
pub async fn execute_published_workflow(
    state: &Arc<GatewayState>,
    department_id: &str,
    definition_id: &str,
    version: Option<i64>,
    requester_id: &str,
    args: Value,
    workflow_run_id_opt: Option<String>,
) -> anyhow::Result<Value> {
    execute_published_workflow_with_parent(
        state,
        department_id,
        definition_id,
        version,
        requester_id,
        args,
        workflow_run_id_opt,
        None,
    )
    .await
}

pub async fn execute_published_workflow_with_parent(
    state: &Arc<GatewayState>,
    department_id: &str,
    definition_id: &str,
    version: Option<i64>,
    requester_id: &str,
    args: Value,
    workflow_run_id_opt: Option<String>,
    parent_workflow_run_id: Option<&str>,
) -> anyhow::Result<Value> {
    anyhow::ensure!(!state.is_draining(), "daemon_draining");
    let def = state
        .workflows
        .get_published_definition(department_id, definition_id, version)?;
    validate_args_against_schema(&args, &def.args_schema)?;

    let workflow_run_id = workflow_run_id_opt
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("wfr_{}", Uuid::new_v4().simple()));
    anyhow::ensure!(
        workflow_run_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
        "invalid workflow run id"
    );
    let existing = state.workflows.get_workflow_run(&workflow_run_id)?;
    if let Some(run) = &existing {
        anyhow::ensure!(
            parent_workflow_run_id.is_none()
                && run["requester_id"] == requester_id
                && run["department_id"] == department_id
                && run["definition_id"] == definition_id
                && run["definition_version"] == def.version
                && run["args"] == args
                && run["state"] != "running",
            "workflow run conflict"
        );
        if run["state"] == "completed" {
            return Ok(run.clone());
        }
    }
    let root_run_id = existing
        .as_ref()
        .and_then(|run| run["root_run_id"].as_str())
        .and_then(|s| s.parse::<Uuid>().ok())
        .unwrap_or_else(Uuid::new_v4);

    let wf_dir = state.data_dir.join("workflows").join(&workflow_run_id);
    let scratch_dir = wf_dir.join("scratch");
    let journal_path = wf_dir.join("journal.jsonl");
    std::fs::create_dir_all(&scratch_dir)?;

    let limits = crate::collaboration::Limits::deployment(&state.config.read(), department_id);
    let now = now_ms();
    {
        let mut conn = state.workflows.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if definition_id == crate::rd_pipeline::standard_rd_gate_definition_id(department_id) {
            let allowed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM rd_pipeline_runs WHERE workflow_run_id=? AND verdict='running' AND department_id=? AND requester_id=?)",
                params![workflow_run_id,department_id,requester_id], |r|r.get(0))?;
            anyhow::ensure!(allowed, "R&D runs require server-side pipeline admission");
        }
        if let Some(parent) = parent_workflow_run_id {
            let valid: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workflow_runs WHERE workflow_run_id=? AND department_id=?
                 AND definition_id=? AND definition_version=? AND args_json=? AND state IN ('cancelled','failed','needs_review'))",
                params![parent, department_id, definition_id, def.version, args.to_string()], |r| r.get(0))?;
            anyhow::ensure!(valid, "incompatible workflow parent");
        }
        let changed = tx.execute(
        "INSERT INTO workflow_runs(
            workflow_run_id, root_run_id, definition_id, definition_version,
            department_id, requester_id, current_phase, journal_path,
            args_json, state, result_json, created_at_ms, updated_at_ms, parent_workflow_run_id
         ) VALUES(?1,?2,?3,?4,?5,?6,NULL,?7,?8,'running',NULL,?9,?9,?10)
         ON CONFLICT(workflow_run_id) DO UPDATE SET
            state='running', updated_at_ms=excluded.updated_at_ms
            WHERE ?11 AND workflow_runs.state NOT IN ('running','completed')",
            params![
                workflow_run_id,
                root_run_id.to_string(),
                def.definition_id,
                def.version,
                def.department_id,
                requester_id,
                journal_path.to_string_lossy().to_string(),
                args.to_string(),
                now,
                parent_workflow_run_id,
                existing.is_some(),
            ],
        )?;

        anyhow::ensure!(changed == 1, "workflow run conflict");
        crate::collaboration::admit_workflow(
            &tx,
            limits,
            &workflow_run_id,
            parent_workflow_run_id,
        )?;
        if let Some(parent) = parent_workflow_run_id {
            tx.execute(
                "INSERT INTO workflow_step_ledger(
                    workflow_run_id, step_key, child_run_id, job_code, agent_id, input_digest, output_json,
                    status, model_turn_status, run_state, verified, evidence_json, external_receipt,
                    tokens_used, duration_ms, recorded_at_ms)
                 SELECT ?1, step_key, child_run_id, job_code, agent_id, input_digest, output_json,
                    'completed', model_turn_status, run_state, verified, evidence_json, external_receipt,
                    tokens_used, duration_ms, recorded_at_ms
                 FROM workflow_step_ledger WHERE workflow_run_id=?2
                    AND (status='completed' OR length(trim(external_receipt))>0)",
                params![workflow_run_id, parent])?;
        }
        tx.commit()?;
    }

    let max_agent_calls = def
        .budget
        .get("max_agent_calls")
        .and_then(|v| v.as_u64())
        .unwrap_or(16)
        .max(1);
    let cancel = CancellationToken::new();
    state
        .workflows
        .active_cancels
        .insert(workflow_run_id.clone(), cancel.clone());

    let snapshot = if definition_id
        == crate::rd_pipeline::standard_rd_gate_definition_id(department_id)
    {
        let prepared = crate::rd_pipeline::snapshot::preflight(
            state,
            &workflow_run_id,
            department_id,
            requester_id,
            &args,
            &cancel,
        )
        .await;
        match prepared {
            Ok(Some(snapshot)) => Some(snapshot),
            other => {
                state.workflows.active_cancels.remove(&workflow_run_id);
                if other.is_err() {
                    state.workflows.conn.lock().execute("UPDATE workflow_runs SET state='needs_review',updated_at_ms=? WHERE workflow_run_id=? AND state='running'",params![now_ms(),workflow_run_id])?;
                }
                return state
                    .workflows
                    .get_workflow_run(&workflow_run_id)?
                    .ok_or_else(|| anyhow::anyhow!("missing workflow"));
            }
        }
    } else {
        None
    };
    let initial_dev_agent = args
        .get("dev_agent_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            if args.get("skip_dev").and_then(|v| v.as_bool()) == Some(true) {
                state
                    .departments
                    .active_bot_by_job(department_id, "dev", None)
                    .ok()
                    .flatten()
            } else {
                None
            }
        });

    let host = Arc::new(GatewayWorkflowHost {
        state: Arc::downgrade(state),
        workflow_run_id: workflow_run_id.clone(),
        root_run_id,
        definition: def.clone(),
        requester_id: requester_id.to_string(),
        snapshot,
        last_dev_agent_id: parking_lot::Mutex::new(initial_dev_agent),
        worker_sessions: DashMap::new(),
        pin: args["spec_path"]
            .as_str()
            .filter(|s| {
                s.starts_with("shared/specs/")
                    && s.ends_with(".md")
                    && !s.contains("..")
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-/".contains(&c))
            })
            .zip(args["spec_version"].as_i64().filter(|n| *n > 0))
            .map(|(p, v)| (p.to_owned(), v)),
        cancel: cancel.clone(),
    });

    let exec = run_enterprise_workflow_with_host(
        &def.script_body,
        args,
        scratch_dir,
        Some(journal_path),
        max_agent_calls,
        cancel,
        Some(host),
    )
    .await;
    state.workflows.active_cancels.remove(&workflow_run_id);

    let (final_state, result_json) = match exec {
        Ok(res) => match res.outcome {
            WorkflowOutcome::Completed { result } => ("completed", Some(result)),
            WorkflowOutcome::Paused { kind, message } => (
                "needs_review",
                Some(json!({ "pause_kind": format!("{kind:?}"), "message": message })),
            ),
            WorkflowOutcome::BudgetExceeded { message } => (
                "budget_exceeded",
                Some(json!({ "message": message })),
            ),
            WorkflowOutcome::Cancelled => ("cancelled", Some(json!({ "cancelled": true }))),
            WorkflowOutcome::Failed { error } => {
                let st = if error.contains("quota exceeded") || error.contains("budget exceeded") {
                    "budget_exceeded"
                } else if error.contains("independent_qa_required") {
                    "needs_review"
                } else {
                    "failed"
                };
                (st, Some(json!({ "error": error })))
            }
        },
        Err(err) => ("failed", Some(json!({ "error": err.to_string() }))),
    };

    // A script calling complete() cannot override a failed evidence check.
    let rejected = {
        let conn = state.workflows.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT job_code, status, evidence_json, output_json FROM workflow_step_ledger
             WHERE workflow_run_id=?",
        )?;
        let mut rows = stmt.query([&workflow_run_id])?;
        let mut evidence = Vec::new();
        let mut rejected = false;
        while let Some(row) = rows.next()? {
            let job: String = row.get(0)?;
            let status: String = row.get(1)?;
            let ev: Value = serde_json::from_str(
                row.get::<_, Option<String>>(2)?
                    .as_deref()
                    .unwrap_or("null"),
            )?;
            let output: Value = serde_json::from_str(
                row.get::<_, Option<String>>(3)?
                    .as_deref()
                    .unwrap_or("null"),
            )?;
            rejected |= status != "completed"
                || ev["verified"] == false
                || !ev["failure"].is_null()
                || (requires_verification(&def.budget, &job) && ev["verified"] != true)
                || !claims_match(&output, std::slice::from_ref(&ev));
            evidence.push(ev);
        }
        rejected
            || (def.budget["require_verified_evidence"] == true && evidence.is_empty())
            || result_json
                .as_ref()
                .is_some_and(|result| !claims_match(result, &evidence))
    };
    let final_state = if rejected && final_state == "completed" {
        "needs_review"
    } else {
        final_state
    };
    if final_state == "completed"
        && let Some(items) = result_json
            .as_ref()
            .and_then(|v| v.get("maintenance_items"))
            .and_then(|v| v.as_array())
    {
        for item in items {
            let Some(project_id) = item.get("project_id").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(advisory_id) = item.get("advisory_id").and_then(|v| v.as_str()) else {
                continue;
            };
            let package_name = item
                .get("package_name")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            let status = item
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("open");
            let owner_principal_id = item.get("owner_principal_id").and_then(|v| v.as_str());
            let pr_ref = item.get("pr_ref").and_then(|v| v.as_str());
            let deferred_until_ms = item.get("deferred_until_ms").and_then(|v| v.as_i64());
            state.workflows.upsert_maintenance_item(
                department_id,
                project_id,
                advisory_id,
                package_name,
                status,
                owner_principal_id,
                pr_ref,
                deferred_until_ms,
            )?;
        }
    }

    state.workflows.conn.lock().execute(
        "UPDATE workflow_runs SET state=?1, result_json=?2, updated_at_ms=?3 WHERE workflow_run_id=?4 AND state='running'",
        params![
            final_state,
            result_json.as_ref().map(|v| v.to_string()),
            now_ms(),
            workflow_run_id
        ],
    )?;

    state
        .workflows
        .get_workflow_run(&workflow_run_id)?
        .ok_or_else(|| anyhow::anyhow!("workflow run disappeared"))
}

#[derive(Deserialize)]
struct RegisterWorkflowRequest {
    definition_id: String,
    #[serde(default = "default_version")]
    version: i64,
    name: String,
    script_body: String,
    #[serde(default)]
    args_schema: Value,
    #[serde(default)]
    phases: Vec<String>,
    #[serde(default)]
    allowed_jobs: Vec<String>,
    #[serde(default)]
    allowed_tools: Vec<String>,
    #[serde(default)]
    budget: Value,
    #[serde(default = "default_published")]
    status: String,
}

fn default_version() -> i64 {
    1
}

fn default_published() -> String {
    "published".to_string()
}

async fn register_workflow_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(department_id): AxumPath<String>,
    Json(req): Json<RegisterWorkflowRequest>,
) -> Result<Json<WorkflowDefinitionRecord>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    if !state.departments.is_department_admin(&department_id, &caller) {
        return Err((StatusCode::FORBIDDEN, "department admin privileges required".into()));
    }
    let rec = WorkflowDefinitionRecord {
        definition_id: req.definition_id,
        version: req.version,
        department_id,
        name: req.name,
        script_body: req.script_body,
        script_digest: String::new(),
        args_schema: if req.args_schema.is_null() {
            json!({})
        } else {
            req.args_schema
        },
        phases: req.phases,
        allowed_jobs: req.allowed_jobs,
        allowed_tools: req.allowed_tools,
        budget: if req.budget.is_null() {
            json!({})
        } else {
            req.budget
        },
        approved_by: Some(caller.id),
        status: req.status,
    };
    state
        .workflows
        .register_definition(&rec)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let mut stored = rec;
    stored.script_digest = blake3::hash(stored.script_body.as_bytes()).to_hex().to_string();
    Ok(Json(stored))
}

#[derive(Deserialize)]
struct RunWorkflowRequest {
    #[serde(default)]
    args: Value,
    version: Option<i64>,
    workflow_run_id: Option<String>,
}

async fn start_workflow_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((department_id, definition_id)): AxumPath<(String, String)>,
    Json(req): Json<RunWorkflowRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    if state.is_draining() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "Daemon is draining for maintenance".into(),
        ));
    }
    let is_member: bool = state
        .departments
        .database()
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM departments d
                JOIN department_members m ON m.department_id=d.id
                WHERE d.id=?1 AND d.status='active' AND m.principal_id=?2 AND m.status='active')",
            params![&department_id, &caller.id],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if !is_member {
        return Err((StatusCode::FORBIDDEN, "department membership required".into()));
    }
    let args = if req.args.is_null() { json!({}) } else { req.args };
    let out = execute_published_workflow(
        &state,
        &department_id,
        &definition_id,
        req.version,
        &caller.id,
        args,
        req.workflow_run_id,
    )
    .await
    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(out))
}

async fn get_workflow_run_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    let Some(run) = state
        .workflows
        .get_workflow_run(&run_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    else {
        return Err((StatusCode::NOT_FOUND, "workflow run not found".into()));
    };
    let owner = run["requester_id"].as_str().unwrap_or_default();
    let dept = run["department_id"].as_str().unwrap_or_default();
    if owner != caller.id && !state.departments.is_department_admin(dept, &caller) {
        return Err((StatusCode::NOT_FOUND, "workflow run not found".into()));
    }
    Ok(Json(run))
}

async fn cancel_workflow_run_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Result<StatusCode, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    let Some(run) = state
        .workflows
        .get_workflow_run(&run_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    else {
        return Err((StatusCode::NOT_FOUND, "workflow run not found".into()));
    };
    let owner = run["requester_id"].as_str().unwrap_or_default();
    let dept = run["department_id"].as_str().unwrap_or_default();
    if owner != caller.id && !state.departments.is_department_admin(dept, &caller) {
        return Err((StatusCode::NOT_FOUND, "workflow run not found".into()));
    }
    state.workflows.cancel_workflow_run(&run_id);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct BindRoutineRequest {
    department_id: String,
    definition_id: String,
    definition_version: i64,
    agent_id: String,
    #[serde(default)]
    rotation_agent_ids: Vec<String>,
    #[serde(default = "default_scope")]
    authority_scope: String,
}

fn default_scope() -> String {
    "department_routine".to_string()
}

async fn bind_routine_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(routine_id): AxumPath<String>,
    Json(req): Json<BindRoutineRequest>,
) -> Result<Json<RoutineBindingRecord>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    if !state.departments.is_department_admin(&req.department_id, &caller) {
        return Err((StatusCode::FORBIDDEN, "department admin privileges required".into()));
    }
    let binding = RoutineBindingRecord {
        routine_id,
        definition_id: req.definition_id,
        definition_version: req.definition_version,
        department_id: req.department_id,
        agent_id: req.agent_id,
        authority_scope: req.authority_scope,
        rotation_agent_ids: req.rotation_agent_ids,
    };
    state
        .workflows
        .bind_routine(&binding)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(binding))
}

async fn list_maintenance_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(department_id): AxumPath<String>,
) -> Result<Json<Vec<MaintenanceItemRecord>>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    if !state.departments.is_department_admin(&department_id, &caller) {
        return Err((StatusCode::FORBIDDEN, "department admin privileges required".into()));
    }
    state
        .workflows
        .list_maintenance_items(&department_id)
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn list_workflows_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(department_id): AxumPath<String>,
) -> Result<Json<Vec<WorkflowDefinitionRecord>>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    let allowed = state.departments.is_department_admin(&department_id, &caller)
        || state
            .departments
            .database()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM departments d
                 JOIN department_members m ON m.department_id=d.id
                 WHERE d.id=?1 AND d.status='active' AND m.principal_id=?2 AND m.status='active')",
                params![&department_id, &caller.id],
                |r| r.get(0),
            )
            .unwrap_or(false);
    if !allowed {
        return Err((StatusCode::FORBIDDEN, "department membership required".into()));
    }
    state
        .workflows
        .list_workflows(&department_id)
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn list_workflow_runs_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(department_id): AxumPath<String>,
) -> Result<Json<Vec<Value>>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    let is_admin = state.departments.is_department_admin(&department_id, &caller);
    let is_member: bool = is_admin
        || state
            .departments
            .database()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM departments d
                 JOIN department_members m ON m.department_id=d.id
                 WHERE d.id=?1 AND d.status='active' AND m.principal_id=?2 AND m.status='active')",
                params![&department_id, &caller.id],
                |r| r.get(0),
            )
            .unwrap_or(false);
    if !is_member {
        return Err((StatusCode::FORBIDDEN, "department membership required".into()));
    }
    state
        .workflows
        .list_workflow_runs(&department_id, (!is_admin).then_some(caller.id.as_str()))
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn resume_workflow_run_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(run_id): AxumPath<String>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    if state.is_draining() {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "Daemon is draining for maintenance".into(),
        ));
    }
    let Some(run) = state
        .workflows
        .get_workflow_run(&run_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    else {
        return Err((StatusCode::NOT_FOUND, "workflow run not found".into()));
    };
    let owner = run["requester_id"].as_str().unwrap_or_default();
    let dept = run["department_id"].as_str().unwrap_or_default().to_string();
    if owner != caller.id && !state.departments.is_department_admin(&dept, &caller) {
        return Err((StatusCode::NOT_FOUND, "workflow run not found".into()));
    }
    let st = run["state"].as_str().unwrap_or_default();
    if !matches!(st, "cancelled" | "failed" | "needs_review") {
        return Err((
            StatusCode::CONFLICT,
            format!("workflow run `{run_id}` in state `{st}` cannot be resumed"),
        ));
    }
    let def_id = run["definition_id"].as_str().unwrap_or_default().to_string();
    let version = run["definition_version"].as_i64();
    let args = run["args"].clone();
    let out = execute_published_workflow_with_parent(
        &state,
        &dept,
        &def_id,
        version,
        &caller.id,
        if args.is_null() { json!({}) } else { args },
        None,
        Some(&run_id),
    )
    .await
    .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(out))
}

pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route(
            "/api/departments/{id}/workflows",
            axum::routing::get(list_workflows_handler).post(register_workflow_handler),
        )
        .route(
            "/api/departments/{id}/workflow-runs",
            axum::routing::get(list_workflow_runs_handler),
        )
        .route(
            "/api/departments/{id}/workflows/{def_id}/runs",
            post(start_workflow_handler),
        )
        .route(
            "/api/departments/{id}/maintenance-items",
            axum::routing::get(list_maintenance_handler),
        )
        .route(
            "/api/workflow-runs/{id}",
            axum::routing::get(get_workflow_run_handler),
        )
        .route(
            "/api/workflow-runs/{id}/cancel",
            post(cancel_workflow_run_handler),
        )
        .route(
            "/api/workflow-runs/{id}/resume",
            post(resume_workflow_run_handler),
        )
        .route(
            "/api/routines/{id}/bind-workflow",
            post(bind_routine_handler),
        )
}
