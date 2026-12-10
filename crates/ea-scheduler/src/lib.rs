pub mod cron_expr;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use ea_protocol::{AgentMode, RoutineRecord, RoutineTrigger, now_ms};
use parking_lot::Mutex;
use rand::Rng;
use rusqlite::{Connection, params};
use tokio::sync::Notify;
use uuid::Uuid;

use crate::cron_expr::CronExpr;

/// Prefix marking a routine prompt as a Rhai workflow script backed by `xai-workflow`.
pub const RHAI_WORKFLOW_PREFIX: &str = "rhai:";

/// Returns `true` when a routine prompt is a Rhai workflow script.
pub fn is_rhai_workflow_prompt(prompt: &str) -> bool {
    prompt.trim_start().starts_with(RHAI_WORKFLOW_PREFIX)
}

/// Validates a Rhai routine script using `xai-workflow::validate_script` before persistence or execution.
/// Runs on a dedicated OS thread when called inside a Tokio runtime so `xai-workflow`'s
/// internal `blocking_recv()` never panics.
pub fn validate_rhai_routine_script(
    prompt_or_script: &str,
) -> anyhow::Result<xai_workflow::ValidationReport> {
    let script = prompt_or_script
        .trim_start()
        .strip_prefix(RHAI_WORKFLOW_PREFIX)
        .unwrap_or(prompt_or_script)
        .to_string();
    let handle = std::thread::Builder::new()
        .name("ea-rhai-validate".to_string())
        .spawn(move || xai_workflow::validate_script(&script, None))?;
    handle
        .join()
        .map_err(|_| anyhow::anyhow!("Rhai workflow validator thread panicked"))?
        .map_err(|e| anyhow::anyhow!("invalid Rhai workflow routine script: {e}"))
}

#[async_trait]
pub trait RoutineExecutor: Send + Sync {
    async fn execute_routine(
        &self,
        routine: RoutineRecord,
        prompt_override: Option<String>,
        trigger_source: &str,
    ) -> anyhow::Result<String>;
}

pub struct RoutineScheduler {
    conn: Mutex<Connection>,
    wake: Notify,
}

impl RoutineScheduler {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS routines (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 cwd TEXT NOT NULL,
                 prompt TEXT NOT NULL,
                 mode TEXT NOT NULL,
                 trigger_json TEXT NOT NULL,
                 webhook_secret TEXT NOT NULL,
                 enabled INTEGER NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 last_run_ms INTEGER,
                 next_run_ms INTEGER,
                 last_session_id TEXT,
                 last_status TEXT,
                 agent_id TEXT,
                 created_by TEXT
             );",
        )?;
        let _ = conn.execute("ALTER TABLE routines ADD COLUMN agent_id TEXT", []);
        let _ = conn.execute("ALTER TABLE routines ADD COLUMN created_by TEXT", []);
        let _ = conn.execute("ALTER TABLE routines ADD COLUMN origin_session_id TEXT", []);
        let _ = conn.execute(
            "ALTER TABLE routines ADD COLUMN notify_on_complete INTEGER NOT NULL DEFAULT 1",
            [],
        );
        Ok(Self {
            conn: Mutex::new(conn),
            wake: Notify::new(),
        })
    }

    pub fn create(
        &self,
        name: String,
        cwd: PathBuf,
        prompt: String,
        mode: AgentMode,
        trigger: RoutineTrigger,
        enabled: bool,
    ) -> anyhow::Result<RoutineRecord> {
        self.create_with_agent(name, cwd, prompt, mode, trigger, enabled, None, None)
    }

    /// Creates a routine optionally bound to a Personal or Team Bot agent profile and creator principal.
    #[allow(clippy::too_many_arguments)]
    pub fn create_with_agent(
        &self,
        name: String,
        cwd: PathBuf,
        prompt: String,
        mode: AgentMode,
        trigger: RoutineTrigger,
        enabled: bool,
        agent_id: Option<String>,
        created_by: Option<String>,
    ) -> anyhow::Result<RoutineRecord> {
        self.create_full(
            name,
            cwd,
            prompt,
            mode,
            trigger,
            enabled,
            agent_id,
            created_by,
            None,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_full(
        &self,
        name: String,
        cwd: PathBuf,
        prompt: String,
        mode: AgentMode,
        trigger: RoutineTrigger,
        enabled: bool,
        agent_id: Option<String>,
        created_by: Option<String>,
        origin_session_id: Option<String>,
        notify_on_complete: bool,
    ) -> anyhow::Result<RoutineRecord> {
        let now = now_ms();
        let next_run_ms = if enabled {
            compute_initial_next_run(&trigger, now)?
        } else {
            None
        };
        let rec = RoutineRecord {
            id: format!("rtn_{}", &Uuid::new_v4().to_string()[..10]),
            name,
            cwd,
            prompt,
            mode,
            trigger,
            webhook_secret: generate_secret(),
            enabled,
            created_at_ms: now,
            last_run_ms: None,
            next_run_ms,
            last_session_id: None,
            last_status: None,
            agent_id,
            created_by,
            run_as_display_name: None,
            run_as_is_viewer: None,
            viewer_can_trigger: None,
            viewer_can_toggle: None,
            viewer_can_delete: None,
            origin_session_id,
            notify_on_complete,
        };

        let mode_json = serde_json::to_string(&rec.mode)?;
        let trig_json = serde_json::to_string(&rec.trigger)?;
        {
            let conn = self.conn.lock();
            conn.execute(
                "INSERT INTO routines (id, name, cwd, prompt, mode, trigger_json, webhook_secret, enabled, created_at_ms, last_run_ms, next_run_ms, last_session_id, last_status, agent_id, created_by, origin_session_id, notify_on_complete)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10, NULL, NULL, ?11, ?12, ?13, ?14)",
                params![
                    rec.id,
                    rec.name,
                    rec.cwd.to_string_lossy().to_string(),
                    rec.prompt,
                    mode_json,
                    trig_json,
                    rec.webhook_secret,
                    if rec.enabled { 1 } else { 0 },
                    rec.created_at_ms,
                    rec.next_run_ms,
                    rec.agent_id,
                    rec.created_by,
                    rec.origin_session_id,
                    if rec.notify_on_complete { 1 } else { 0 }
                ],
            )?;
        }
        self.wake.notify_one();
        Ok(rec)
    }

    pub fn list(&self) -> anyhow::Result<Vec<RoutineRecord>> {
        self.list_for_agent(None)
    }

    /// Lists routines, optionally filtered to a specific `agent_id`.
    pub fn list_for_agent(&self, agent_id: Option<&str>) -> anyhow::Result<Vec<RoutineRecord>> {
        let conn = self.conn.lock();
        let mut out = Vec::new();
        if let Some(aid) = agent_id.filter(|s| !s.is_empty()) {
            let mut stmt = conn.prepare(
                "SELECT id, name, cwd, prompt, mode, trigger_json, webhook_secret, enabled, created_at_ms, last_run_ms, next_run_ms, last_session_id, last_status, agent_id, created_by, origin_session_id, notify_on_complete
                 FROM routines WHERE agent_id = ?1 ORDER BY created_at_ms DESC",
            )?;
            let rows = stmt.query_map(params![aid], map_routine_row)?;
            for r in rows {
                out.push(r?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, name, cwd, prompt, mode, trigger_json, webhook_secret, enabled, created_at_ms, last_run_ms, next_run_ms, last_session_id, last_status, agent_id, created_by, origin_session_id, notify_on_complete
                 FROM routines ORDER BY created_at_ms DESC",
            )?;
            let rows = stmt.query_map([], map_routine_row)?;
            for r in rows {
                out.push(r?);
            }
        }
        Ok(out)
    }

    pub fn get(&self, id: &str) -> anyhow::Result<Option<RoutineRecord>> {
        Ok(self.list()?.into_iter().find(|r| r.id == id))
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> anyhow::Result<Option<RoutineRecord>> {
        let Some(existing) = self.get(id)? else {
            return Ok(None);
        };
        let next_run = if enabled {
            compute_initial_next_run(&existing.trigger, now_ms())?
        } else {
            None
        };
        {
            let conn = self.conn.lock();
            conn.execute(
                "UPDATE routines SET enabled = ?1, next_run_ms = ?2 WHERE id = ?3",
                params![if enabled { 1 } else { 0 }, next_run, id],
            )?;
        }
        self.wake.notify_one();
        self.get(id)
    }

    pub fn delete(&self, id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let n = conn.execute("DELETE FROM routines WHERE id = ?1", params![id])?;
        drop(conn);
        self.wake.notify_one();
        Ok(n > 0)
    }

    pub fn disable_for_agent(&self, agent_id: &str) -> anyhow::Result<()> {
        self.conn.lock().execute(
            "UPDATE routines SET enabled = 0, next_run_ms = NULL WHERE agent_id = ?1",
            params![agent_id],
        )?;
        self.wake.notify_one();
        Ok(())
    }

    pub fn update_run_result(&self, id: &str, session_id: Option<&str>, status: &str) {
        let conn = self.conn.lock();
        let _ = conn.execute(
            "UPDATE routines SET last_run_ms = ?1, last_session_id = ?2, last_status = ?3 WHERE id = ?4",
            params![now_ms(), session_id, status, id],
        );
    }

    pub async fn trigger_now(
        &self,
        id: &str,
        executor: &Arc<dyn RoutineExecutor>,
        trigger_source: &str,
        prompt_override: Option<String>,
    ) -> anyhow::Result<String> {
        let routine = self
            .get(id)?
            .ok_or_else(|| anyhow::anyhow!("routine not found: {id}"))?;
        // Mark running before dispatching so the completion watcher can never be overwritten by
        // a late post-dispatch `running` update.
        self.update_run_result(&routine.id, routine.last_session_id.as_deref(), "running");
        match executor
            .execute_routine(routine.clone(), prompt_override, trigger_source)
            .await
        {
            Ok(session_id) => {
                // Preserve a completion/failure that raced ahead of the dispatch return.
                {
                    let conn = self.conn.lock();
                    let _ = conn.execute(
                        "UPDATE routines SET last_run_ms = ?1, last_session_id = ?2,
                         last_status = CASE
                           WHEN last_status = 'completed'
                             OR last_status = 'interrupted'
                             OR last_status LIKE 'failed%' THEN last_status
                           ELSE 'running' END
                         WHERE id = ?3",
                        params![now_ms(), session_id, routine.id],
                    );
                }
                Ok(session_id)
            }
            Err(e) => {
                self.update_run_result(&routine.id, None, &format!("failed: {e}"));
                Err(e)
            }
        }
    }

    /// Wakes the background polling loop immediately (e.g., after system sleep/wake recovery).
    pub fn notify_wake(&self) {
        self.wake.notify_one();
    }

    /// Starts the background polling loop (ticks every 2 seconds + wakes on routine creation).
    pub fn start_loop(self: Arc<Self>, executor: Arc<dyn RoutineExecutor>) {
        tokio::spawn(async move {
            loop {
                self.tick_due(&executor).await;
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                    _ = self.wake.notified() => {}
                }
            }
        });
    }

    pub async fn tick_due(&self, executor: &Arc<dyn RoutineExecutor>) {
        let now = now_ms();
        let due_list = {
            let Ok(all) = self.list() else {
                return;
            };
            all.into_iter()
                .filter(|r| r.enabled && r.next_run_ms.is_some_and(|n| n <= now))
                .collect::<Vec<_>>()
        };

        for routine in due_list {
            // Advance next_run_ms atomically BEFORE spawning execution so slow turns never double-fire.
            let (next_enabled, next_run_ms) = match &routine.trigger {
                RoutineTrigger::Cron { expr } => {
                    let next = CronExpr::parse(expr)
                        .ok()
                        .and_then(|c| c.next_after(now).ok());
                    (true, next)
                }
                RoutineTrigger::Interval { seconds } => {
                    let step = i64::try_from(seconds.saturating_mul(1000)).unwrap_or(60_000).max(1_000);
                    (true, Some(now + step))
                }
                RoutineTrigger::Once { .. } => (false, None),
                RoutineTrigger::Webhook => (routine.enabled, None),
            };

            {
                let conn = self.conn.lock();
                let _ = conn.execute(
                    "UPDATE routines SET enabled = ?1, next_run_ms = ?2, last_run_ms = ?3 WHERE id = ?4",
                    params![
                        if next_enabled { 1 } else { 0 },
                        next_run_ms,
                        now,
                        routine.id
                    ],
                );
            }

            let exec = executor.clone();
            let rid = routine.id.clone();
            match exec.execute_routine(routine.clone(), None, "scheduler").await {
                Ok(sid) => {
                    let conn = self.conn.lock();
                    let _ = conn.execute(
                        "UPDATE routines SET last_run_ms = ?1, last_session_id = ?2,
                         last_status = CASE
                           WHEN last_status = 'completed'
                             OR last_status = 'interrupted'
                             OR last_status LIKE 'failed%' THEN last_status
                           ELSE 'dispatched' END
                         WHERE id = ?3",
                        params![now_ms(), sid, rid],
                    );
                }
                Err(e) => {
                    self.update_run_result(&rid, None, &format!("error: {e}"));
                }
            }
        }
    }
}

fn compute_initial_next_run(trigger: &RoutineTrigger, now: i64) -> anyhow::Result<Option<i64>> {
    match trigger {
        RoutineTrigger::Cron { expr } => {
            let parsed = CronExpr::parse(expr).map_err(|e| anyhow::anyhow!(e))?;
            let next = parsed.next_after(now).map_err(|e| anyhow::anyhow!(e))?;
            Ok(Some(next))
        }
        RoutineTrigger::Interval { seconds } => {
            let step = i64::try_from(seconds.saturating_mul(1000)).unwrap_or(60_000).max(1_000);
            Ok(Some(now + step))
        }
        RoutineTrigger::Once { run_at_ms } => Ok(Some(*run_at_ms)),
        RoutineTrigger::Webhook => Ok(None),
    }
}

fn generate_secret() -> String {
    const CHARSET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut rng = rand::rng();
    (0..24)
        .map(|_| {
            let idx = rng.random_range(0..CHARSET.len());
            CHARSET[idx] as char
        })
        .collect()
}

fn map_routine_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RoutineRecord> {
    let mode_str: String = row.get(4)?;
    let trig_str: String = row.get(5)?;
    Ok(RoutineRecord {
        id: row.get(0)?,
        name: row.get(1)?,
        cwd: PathBuf::from(row.get::<_, String>(2)?),
        prompt: row.get(3)?,
        mode: serde_json::from_str(&mode_str).unwrap_or_default(),
        trigger: serde_json::from_str(&trig_str).unwrap_or(RoutineTrigger::Webhook),
        webhook_secret: row.get(6)?,
        enabled: row.get::<_, i64>(7)? != 0,
        created_at_ms: row.get(8)?,
        last_run_ms: row.get(9)?,
        next_run_ms: row.get(10)?,
        last_session_id: row.get(11)?,
        last_status: row.get(12)?,
        agent_id: row.get(13).ok().flatten(),
        created_by: row.get(14).ok().flatten(),
        run_as_display_name: None,
        run_as_is_viewer: None,
        viewer_can_trigger: None,
        viewer_can_toggle: None,
        viewer_can_delete: None,
        origin_session_id: row.get(15).ok().flatten(),
        notify_on_complete: row.get::<_, i64>(16).map(|v| v != 0).unwrap_or(true),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MockExec {
        count: AtomicUsize,
    }

    #[async_trait]
    impl RoutineExecutor for MockExec {
        async fn execute_routine(
            &self,
            _routine: RoutineRecord,
            _prompt_override: Option<String>,
            _trigger_source: &str,
        ) -> anyhow::Result<String> {
            let n = self.count.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(format!("sess_mock_{n}"))
        }
    }

    #[tokio::test]
    async fn interval_and_once_routines_dispatch_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let sched = Arc::new(RoutineScheduler::open(&dir.path().join("sched.db")).unwrap());
        let exec: Arc<dyn RoutineExecutor> = Arc::new(MockExec {
            count: AtomicUsize::new(0),
        });

        let r1 = sched
            .create(
                "One-shot audit".into(),
                dir.path().to_path_buf(),
                "Check repo".into(),
                AgentMode::Plan,
                RoutineTrigger::Once {
                    run_at_ms: now_ms() - 10,
                },
                true,
            )
            .unwrap();
        let r2 = sched
            .create(
                "Webhook routine".into(),
                dir.path().to_path_buf(),
                "Handle event".into(),
                AgentMode::Execute,
                RoutineTrigger::Webhook,
                true,
            )
            .unwrap();

        sched.tick_due(&exec).await;
        let after_once = sched.get(&r1.id).unwrap().unwrap();
        assert!(!after_once.enabled);
        assert_eq!(after_once.last_session_id.as_deref(), Some("sess_mock_1"));

        let sid2 = sched
            .trigger_now(&r2.id, &exec, "webhook", Some("payload".into()))
            .await
            .unwrap();
        assert_eq!(sid2, "sess_mock_2");
    }

    #[test]
    fn validates_rhai_workflow_routine_scripts() {
        let valid = "rhai:\nlet meta = #{ name: \"nightly-audit\", description: \"Nightly audit\" };\ncomplete(#{ ok: true });";
        assert!(is_rhai_workflow_prompt(valid));
        assert!(validate_rhai_routine_script(valid).is_ok());
        assert!(validate_rhai_routine_script("rhai:\nlet = ;;;").is_err());
    }
}
