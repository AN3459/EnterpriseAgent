//! Persist before publishing the prompt. The channel is valid only for the
//! original lease. Restart never reconstructs an approval from rollout text.
use crate::execution_store::ExecutionStore;
use ea_core::tools::ApprovalNotice;
use ea_protocol::{AgentProfile, ApprovalCategory, DecisionKind, SessionMeta, now_ms};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::json;
use std::path::Path;

fn scope(agent: &AgentProfile, meta: &SessionMeta) -> anyhow::Result<String> {
    Ok(blake3::hash(&serde_json::to_vec(&(
        agent,
        &meta.department_id,
        &meta.project_id,
        &meta.cwd,
        &meta.caller_id,
    ))?)
    .to_hex()
    .to_string())
}

/// Computes a lightweight, deterministic digest over `.git/HEAD` (if present) and workspace files
/// (excluding `.git`, `target`, and `node_modules`) to detect baseline drift before approving.
pub(crate) fn workspace_baseline_digest(cwd: &Path) -> Option<String> {
    if !cwd.exists() {
        return None;
    }
    let mut hasher = blake3::Hasher::new();
    let head = cwd.join(".git/HEAD");
    if let Ok(bytes) = std::fs::read(&head) {
        hasher.update(b"HEAD:");
        hasher.update(&bytes);
        if let Some(rel) = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|s| s.trim().strip_prefix("ref:"))
            .map(str::trim)
            && let Ok(ref_bytes) = std::fs::read(cwd.join(".git").join(rel))
        {
            hasher.update(b"REF:");
            hasher.update(&ref_bytes);
        }
    }

    let mut entries: Vec<(String, u64, i128)> = Vec::new();
    let mut stack = vec![cwd.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if entries.len() >= 256 {
            break;
        }
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read_dir.flatten() {
            if entries.len() >= 256 {
                break;
            }
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if matches!(name_str.as_ref(), ".git" | "target" | "node_modules") {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                let rel = path
                    .strip_prefix(cwd)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();
                let mtime_ns = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos() as i128)
                    .unwrap_or(0);
                entries.push((rel, meta.len(), mtime_ns));
            }
        }
    }
    entries.sort();
    for (rel, len, mtime_ns) in entries {
        hasher.update(rel.as_bytes());
        hasher.update(&len.to_le_bytes());
        hasher.update(&mtime_ns.to_le_bytes());
    }
    Some(hasher.finalize().to_hex().to_string())
}

fn is_reconstructible_category(category: &ApprovalCategory) -> bool {
    matches!(
        category,
        ApprovalCategory::FileWrite
            | ApprovalCategory::ShellCommand
            | ApprovalCategory::ConnectorWrite
            | ApprovalCategory::NetworkEgress
    )
}

impl ExecutionStore {
    pub fn register_approval(
        &self,
        notice: &ApprovalNotice,
        agent: &AgentProfile,
        meta: &SessionMeta,
    ) -> anyhow::Result<()> {
        let digest = blake3::hash(&serde_json::to_vec(&(
            &notice.category,
            &notice.title,
            &notice.detail,
            &notice.target,
        ))?)
        .to_hex()
        .to_string();
        let scope_digest = scope(agent, meta)?;
        let baseline = workspace_baseline_digest(&meta.cwd);
        let category_str = serde_json::to_value(&notice.category)?
            .as_str()
            .unwrap_or("unknown")
            .to_string();
        let redacted_summary: String = xai_grok_secrets::redact_secrets(&notice.title)
            .chars()
            .take(160)
            .collect();
        let reconstructible_json = serde_json::to_string(&json!({
            "category": notice.category,
            "action_digest": digest,
            "scope_digest": scope_digest,
            "baseline_digest": baseline,
            "reconstructible": is_reconstructible_category(&notice.category),
        }))?;
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();
        let count=tx.execute("INSERT INTO approval_requests(approval_id,run_id,lease_epoch,action_digest,scope_digest,deadline,category,action_summary,baseline_digest,reconstructible_json)
        SELECT ?1,r.run_id,q.lease_epoch,?2,?3,min(r.deadline,q.lease_until,?4+300000),?9,?10,?11,?12
        FROM task_runs r JOIN queue_entries q USING(run_id)
        WHERE r.session_id=?5 AND r.agent_id=?6 AND r.requester_id=?7 AND r.state IN ('running','waiting_approval')
        AND q.lease_owner=?8 AND q.lease_until>?4 AND r.deadline>?4",
        params![notice.approval_id,digest,scope_digest,now,notice.session_id,agent.id,meta.caller_id,self.owner,category_str,redacted_summary,baseline,reconstructible_json])?;
        anyhow::ensure!(count == 1, "No live execution for approval");
        if crate::collaboration::progress::approval(&tx, &notice.approval_id, now)? {
            tx.commit()?;
            anyhow::bail!("approval_storm_throttled")
        }
        tx.execute("UPDATE task_runs SET state='waiting_approval',revision=revision+1,updated_at_ms=?
        WHERE state='running' AND run_id=(SELECT run_id FROM approval_requests WHERE approval_id=?)",params![now,notice.approval_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn consume_approval(
        &self,
        id: &str,
        actor: &str,
        decision: &DecisionKind,
        agent: &AgentProfile,
        meta: &SessionMeta,
    ) -> anyhow::Result<()> {
        let status = match decision {
            DecisionKind::ApproveOnce => "approved",
            DecisionKind::Deny { .. } => "denied",
            _ => anyhow::bail!("Only single-use decisions are supported"),
        };
        let scope_digest = scope(agent, meta)?;
        let current_baseline = workspace_baseline_digest(&meta.cwd);
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = now_ms();

        if matches!(decision, DecisionKind::ApproveOnce) {
            let pending_baseline: Option<Option<String>> = tx
                .query_row(
                    "SELECT baseline_digest FROM approval_requests
                     WHERE approval_id=?1 AND status='pending' AND deadline>?2 AND scope_digest=?3",
                    params![id, now, scope_digest],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(Some(saved_baseline)) = pending_baseline
                && current_baseline.as_deref() != Some(saved_baseline.as_str())
            {
                let fenced = tx.execute(
                    "UPDATE approval_requests SET status='invalidated',approver_id=?1,consumed_at_ms=?2
                     WHERE approval_id=?3 AND status='pending'",
                    params![actor, now, id],
                )?;
                if fenced == 1 {
                    tx.commit()?;
                }
                anyhow::bail!("Approval baseline changed; re-approval required");
            }
        }

        let changed=tx.execute("UPDATE approval_requests SET status=?1,approver_id=?2,consumed_at_ms=?3
        WHERE approval_id=?4 AND status='pending' AND deadline>?3 AND scope_digest=?5
        AND EXISTS(SELECT 1 FROM task_runs r JOIN queue_entries q USING(run_id)
          WHERE r.run_id=approval_requests.run_id AND r.session_id=?6 AND r.state='waiting_approval'
          AND q.lease_epoch=approval_requests.lease_epoch AND q.lease_owner=?7 AND q.lease_until>?3)",
        params![status,actor,now,id,scope_digest,meta.session_id,self.owner])?;
        anyhow::ensure!(changed == 1, "Stale approval");
        tx.execute("UPDATE task_runs SET state='running',revision=revision+1,updated_at_ms=?
        WHERE run_id=(SELECT run_id FROM approval_requests WHERE approval_id=?)
        AND NOT EXISTS(SELECT 1 FROM approval_requests a WHERE a.run_id=task_runs.run_id AND a.status='pending')",params![now,id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_approvals(
        &self,
        run_id: &str,
        agent: &AgentProfile,
        meta: &SessionMeta,
    ) -> rusqlite::Result<Vec<serde_json::Value>> {
        let current_scope = scope(agent, meta).ok();
        let current_baseline = workspace_baseline_digest(&meta.cwd);
        let db = self.db.lock();
        let mut stmt = db.prepare(
            "SELECT approval_id,category,status,action_digest,scope_digest,baseline_digest,
                    reconstructible_json,deadline,approver_id,consumed_at_ms
             FROM approval_requests WHERE run_id=? ORDER BY rowid",
        )?;
        let rows = stmt.query_map([run_id], |r| {
            let saved_scope: String = r.get(4)?;
            let saved_baseline: Option<String> = r.get(5)?;
            let reconstructible_json: Option<String> = r.get(6)?;
            let reconstructible = reconstructible_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                .and_then(|v| v.get("reconstructible").and_then(|b| b.as_bool()))
                .unwrap_or(false);
            let scope_changed = current_scope
                .as_deref()
                .is_some_and(|cur| cur != saved_scope.as_str());
            let baseline_changed = saved_baseline
                .as_deref()
                .is_some_and(|saved| current_baseline.as_deref() != Some(saved));
            Ok(json!({
                "approval_id": r.get::<_, String>(0)?,
                "category": r.get::<_, String>(1)?,
                "status": r.get::<_, String>(2)?,
                "action_digest": r.get::<_, String>(3)?,
                "scope_digest": saved_scope,
                "baseline_digest": saved_baseline,
                "baseline_changed": baseline_changed,
                "scope_changed": scope_changed,
                "reconstructible": reconstructible,
                "deadline": r.get::<_, i64>(7)?,
                "approver_id": r.get::<_, Option<String>>(8)?,
                "consumed_at_ms": r.get::<_, Option<i64>>(9)?,
            }))
        })?;
        rows.collect()
    }
}
