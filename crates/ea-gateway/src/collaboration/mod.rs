//! Business ownership is orthogonal to task execution lineage and desktop authority.
use anyhow::{Result, ensure};
use ea_protocol::{BudgetMode, DaemonConfig, now_ms};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

pub(crate) mod budget;
pub(crate) mod effects;
mod origin;
pub(crate) mod projection;
mod work;
pub(crate) mod progress;
pub(crate) use origin::{admit_message, admit_run, admit_workflow};
pub(crate) use work::{check_claim, hold_input};
#[cfg(test)]
mod tests;

/// Fence stale runs before inbox scheduling. A queued, unclaimed entry has no lease yet.
pub(crate) fn reconcile(state: &GatewayState) -> Result<()> {
    let mut conn = state.executions.db.lock();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute("UPDATE task_runs SET state='needs_review',revision=revision+1,updated_at_ms=?1
        WHERE state IN ('running','waiting_approval','waiting_child','queued','verifying') AND run_id IN (
          SELECT t.run_id FROM collab_work_runs c JOIN task_runs t USING(run_id)
          JOIN queue_entries q USING(run_id) JOIN collab_work_items w USING(work_id) JOIN collab_roots r USING(root_id)
          WHERE json_extract(r.policy_json,'$.enabled') AND (r.state<>'active' OR r.deadline_ms<=?1 OR t.deadline<=?1
            OR q.lease_until<=?1 OR NOT EXISTS(SELECT 1 FROM department_bots b WHERE b.department_id=t.department_id
            AND b.agent_id=t.agent_id AND b.status='active')))",[now_ms()])?;
    tx.execute("UPDATE collab_work_items SET state='review',version=version+1 WHERE state='ready' AND parent_id IS NOT NULL
        AND EXISTS(SELECT 1 FROM bot_deliveries d JOIN bot_messages m USING(message_id) WHERE m.work_id=collab_work_items.work_id
          AND d.status IN ('needs_human_review','cancelled','dead_letter'))",[])?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn migrate(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(include_str!("schema.sql"))?;
    for (table,field) in [("bot_messages","dispute_kind TEXT"),("collab_roots","reason_code TEXT"),
        ("collab_roots","handoff_hops_since_progress INTEGER NOT NULL DEFAULT 0"),("collab_roots","last_progress_fingerprint TEXT")]{
        if !tx.prepare("SELECT 1 FROM pragma_table_info(?) WHERE name=?")?.exists(params![table,field.split_whitespace().next()])?{
            tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {field}"))?;
        }
    }
    for table in ["bot_messages", "workflow_runs"] {
        for field in [
            "collab_root_id TEXT REFERENCES collab_roots(root_id)",
            "work_id TEXT REFERENCES collab_work_items(work_id)",
            "root_revision INTEGER",
        ] {
            let name = field.split_whitespace().next().unwrap();
            if !tx
                .prepare("SELECT 1 FROM pragma_table_info(?) WHERE name=?")?
                .exists(params![table, name])?
            {
                tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {field}"))?;
            }
        }
    }
    ensure!(!tx.prepare("SELECT 1 FROM bot_collab_policies GROUP BY department_id,lower(trim(source_job_code)),lower(trim(target_job_code)) HAVING count(*)>1")?.exists([])?,"collab_policy_case_collision");
    tx.execute("UPDATE bot_collab_policies SET source_job_code=lower(trim(source_job_code)),target_job_code=lower(trim(target_job_code))
         WHERE source_job_code<>lower(trim(source_job_code)) OR target_job_code<>lower(trim(target_job_code))",[])?;
    tx.execute(
        "INSERT OR IGNORE INTO collab_schema VALUES(1,?)",
        [now_ms()],
    )?;
    ensure!(
        !tx.prepare("PRAGMA foreign_key_check")?.exists([])?,
        "collaboration foreign key check failed"
    );
    tx.commit()?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Limits {
    enabled: bool,
    pub(crate) mode: BudgetMode,
    active: u32,
    fanout: i64,
    depth: i64,
    turns: i64,
    tokens: i64,
    revision: i64,
}

impl Limits {
    pub(crate) fn deployment(config: &DaemonConfig, dept: &str) -> Self {
        let c = &config.collaboration;
        let selected = c.department_ids.is_empty() || c.department_ids.iter().any(|s| s == dept);
        let slots = config.inference.max_in_flight.clamp(1, 4);
        Self {
            enabled: selected && c.work_enabled,
            mode: if selected {
                c.budget_mode
            } else {
                BudgetMode::Off
            },
            active: if c.max_active_work_items_per_root == 0 {
                slots
            } else {
                slots.min(c.max_active_work_items_per_root)
            },
            fanout: i64::MAX,
            depth: i64::MAX,
            turns: i64::MAX,
            tokens: i64::MAX,
            revision: 0,
        }
    }
    fn tighten(
        &mut self,
        tx: &Connection,
        dept: &str,
        src: &str,
        dst: &str,
        service: bool,
    ) -> Result<()> {
        let policy = crate::bot_conversations::resolve_collab_policy(tx, dept, src, dst)?;
        if self.enabled && dst != "human" && dst != "*" {
            ensure!(
                policy.allowed && (!service || policy.allow_service_trigger),
                "collaboration_policy_denied"
            );
        }
        self.fanout = self.fanout.min(policy.max_fanout);
        self.depth = self.depth.min(policy.max_depth);
        self.turns = self.turns.min(policy.max_turns_per_task);
        self.tokens = self.tokens.min(policy.max_tokens_per_task);
        self.revision = tx
            .query_row(
                "SELECT revision FROM collab_policy_revisions WHERE department_id=?",
                [dept],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok(())
    }
}

pub(crate) fn refresh(tx: &Connection, id: &str) -> Result<Limits> {
    let (dept, policy, actor): (String, String, String) = tx.query_row(
        "SELECT department_id,policy_json,requester_id FROM collab_roots WHERE root_id=?",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let mut limits: Limits = serde_json::from_str(&policy)?;
    let revision = tx
        .query_row(
            "SELECT revision FROM collab_policy_revisions WHERE department_id=?",
            [&dept],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    if limits.revision != revision {
        limits.tighten(tx, &dept, "*", "*", false)?;
        let mut stmt=tx.prepare("SELECT DISTINCT source_job,target_job FROM collab_work_sources JOIN collab_work_items USING(work_id) WHERE root_id=? AND source_job IS NOT NULL")?;
        let mut rows = stmt.query([id])?;
        while let Some(row) = rows.next()? {
            limits.tighten(
                tx,
                &dept,
                &row.get::<_, String>(0)?,
                &row.get::<_, String>(1)?,
                actor.starts_with("service:"),
            )?;
        }
        tx.execute(
            "UPDATE collab_roots SET policy_json=? WHERE root_id=?",
            params![serde_json::to_string(&limits)?, id],
        )?;
    }
    Ok(limits)
}

#[derive(Debug, Clone)]
struct CollabBinding {
    root: String,
    work: String,
    revision: i64,
}

enum TrustedOrigin<'a> {
    LiveRun(&'a str),
    Employee(&'a str),
    Message(&'a str),
    Workflow(&'a str),
    Routine(&'a str),
}

struct Admission<'a> {
    actor: &'a str,
    dept: &'a str,
    project: Option<&'a str>,
    limits: Limits,
}

fn digest(v: &Value) -> String {
    blake3::hash(v.to_string().as_bytes()).to_hex().to_string()
}

fn source(
    tx: &Connection,
    kind: &str,
    key: &str,
    b: &CollabBinding,
    input: &str,
    authority: Option<&str>,
    jobs: Option<(&str, &str)>,
) -> Result<()> {
    let changed=tx.execute("INSERT INTO collab_work_sources(source_kind,source_key,work_id,root_revision,input_digest,authority_ref,source_job,target_job)
        VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(source_kind,source_key) DO NOTHING",
        params![kind,key,b.work,b.revision,input,authority,jobs.map(|j|j.0),jobs.map(|j|j.1)])?;
    ensure!(changed==1 || tx.prepare("SELECT 1 FROM collab_work_sources WHERE source_kind=? AND source_key=? AND work_id=? AND root_revision=? AND input_digest=?")?
        .exists(params![kind,key,b.work,b.revision,input])?,"collab_source_conflict");
    Ok(())
}

use crate::GatewayState;
use std::sync::{Arc, Weak};

#[derive(Clone)]
struct HostGuard {
    state: Weak<GatewayState>,
    run: String,
    mode: BudgetMode,
}

impl HostGuard {
    fn write<T>(&self, f: impl FnOnce(&Transaction<'_>, &str) -> Result<T>) -> Result<T> {
        let state = self
            .state
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("gateway_stopped"))?;
        let mut db = state.executions.db.lock();
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let result = f(&tx, &state.executions.owner)?;
        tx.commit()?;
        Ok(result)
    }
}

pub(crate) fn attach(state: &Arc<GatewayState>, dept: &str, run: &mut ea_llm::Run) -> Result<()> {
    // Rebuild the authority at claim time, including replay and promoted steer inputs.
    let mut policy = Limits::deployment(&state.config.read(), dept);
    let raw = state
        .executions
        .db
        .lock()
        .query_row(
            "SELECT policy_json FROM collab_work_runs JOIN collab_work_items USING(work_id)
        JOIN collab_roots USING(root_id) WHERE run_id=? AND department_id=?",
            params![run.context.run_id.to_string(), dept],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    if let Some(raw) = raw {
        let stored: Limits = serde_json::from_str(&raw)?;
        policy.enabled |= stored.enabled;
        if stored.mode == BudgetMode::Enforce || policy.mode == BudgetMode::Off {
            policy.mode = stored.mode;
        }
    } else {
        ensure!(
            !policy.enabled && policy.mode != BudgetMode::Enforce,
            "missing_collaboration"
        );
    }
    let guard = Arc::new(HostGuard {
        state: Arc::downgrade(state),
        run: run.context.run_id.to_string(),
        mode: policy.mode,
    });
    run.meter = None;
    run.effects = None;
    if policy.mode != BudgetMode::Off {
        run.meter = Some(guard.clone());
    }
    if policy.enabled {
        run.effects = Some(guard);
    }
    Ok(())
}

fn current(
    tx: &Connection,
    run: &str,
    owner: &str,
    write: bool,
) -> Result<(CollabBinding, i64, Limits)> {
    let (binding,epoch,agent,dept,project,actor,role)=tx.query_row(
        "SELECT w.root_id,w.work_id,c.root_revision,c.owner_epoch,t.agent_id,r.department_id,r.project_id,r.requester_id,c.role
        FROM task_runs t JOIN queue_entries q USING(run_id) JOIN collab_work_runs c USING(run_id)
        JOIN collab_work_items w USING(work_id) JOIN collab_roots r USING(root_id)
        WHERE t.run_id=?1 AND q.lease_owner=?2 AND q.lease_until>?3 AND t.deadline>?3
        AND t.state='running' AND t.requester_id=r.requester_id AND t.department_id=r.department_id AND t.project_id IS r.project_id
        AND r.state='active' AND r.deadline_ms>?3 AND r.revision=c.root_revision AND w.root_revision=c.root_revision
        AND (c.role<>'executor' OR (w.active_run_id=t.run_id AND w.owner_epoch=c.owner_epoch AND w.owner_agent_id=t.agent_id AND w.state='assigned'))",
        params![run,owner,now_ms()],|r|Ok((CollabBinding{root:r.get(0)?,work:r.get(1)?,revision:r.get(2)?},
            r.get::<_,i64>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?,r.get::<_,Option<String>>(6)?,r.get::<_,String>(7)?,r.get::<_,String>(8)?)))?;
    if write {
        ensure!(
            matches!(role.as_str(), "executor" | "origin"),
            "read_only_discussion"
        );
        ensure!(
            crate::bot_conversations::authorize_bot_tx(
                tx,
                &dept,
                project.as_deref(),
                &agent,
                &actor,
                false
            )?,
            "unauthorized_executor"
        );
    }
    let limits = refresh(tx, &binding.root)?;
    Ok((binding, epoch, limits))
}
