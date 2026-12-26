//! Organization relationships live in the same database as agents. Directory labels
//! are migration hints only. All authority changes serialize on an IMMEDIATE transaction.
use ea_protocol::{
    DepartmentBotView, DepartmentMembership, DepartmentView, PrincipalRecord, SystemRole, now_ms,
};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::Path;

pub struct Departments(Mutex<Connection>);
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("department not found")]
    Missing,
    #[error("department access denied")]
    Denied,
    #[error("revision or relationship conflict")]
    Conflict,
    #[error("invalid organization change")]
    Invalid,
    #[error("organization storage failure")]
    Storage(#[from] rusqlite::Error),
}
type Result<T> = std::result::Result<T, Error>;

impl Departments {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let mut conn = xai_sqlite_journal::JournalMode::for_db_path(path).open(path)?;
        // Rebuild only the old parent table. Keep the original child references
        // intact and check all foreign keys before committing the migration.
        let legacy: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_index_list('shared_entries') WHERE origin='u')",
            [],
            |r| r.get(0),
        )?;
        if legacy {
            conn.pragma_update(None, "foreign_keys", false)?;
            let migration = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let schema = include_str!("bot_conversations.sql");
            let definition = schema
                .split_once("CREATE TABLE IF NOT EXISTS shared_entries")
                .unwrap()
                .1
                .split_once(';')
                .unwrap()
                .0;
            migration.execute_batch(&format!(
                "CREATE TABLE shared_entries_next{definition};
                INSERT INTO shared_entries_next SELECT * FROM shared_entries;
                DROP TABLE shared_entries;
                ALTER TABLE shared_entries_next RENAME TO shared_entries;"
            ))?;
            migration.execute_batch(schema)?;
            anyhow::ensure!(
                !migration.prepare("PRAGMA foreign_key_check")?.exists([])?,
                "Shared artifact migration failed foreign key check"
            );
            migration.commit()?;
        }
        conn.pragma_update(None, "foreign_keys", true)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS org_schema(version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);")?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM org_schema WHERE version=1)",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch(include_str!("organization_v1.sql"))?;
            tx.execute("INSERT INTO org_schema VALUES(1,?)", [now_ms()])?;
        }
        tx.execute_batch(include_str!("department_artifacts.sql"))?;
        tx.execute_batch(include_str!("project_workspace.sql"))?;
        tx.execute_batch(include_str!("knowledge.sql"))?;
        tx.execute_batch(include_str!("workspace_provisioner.sql"))?;
        tx.execute_batch(include_str!("bot_conversations.sql"))?;
        if !tx
            .prepare(
                "SELECT 1 FROM pragma_table_info('bot_messages') WHERE name='action_required'",
            )?
            .exists([])?
        {
            tx.execute_batch("ALTER TABLE bot_messages ADD COLUMN action_required INTEGER NOT NULL DEFAULT 0 CHECK(action_required IN (0,1));")?;
        }
        tx.commit()?;
        Ok(Self(Mutex::new(conn)))
    }
    pub(super) fn database(&self) -> parking_lot::MutexGuard<'_, Connection> {
        self.0.lock()
    }
    pub fn workspace_policy(&self, department: &str, agent: &str) -> Result<String> {
        Ok(self.0.lock().query_row(
            "SELECT workspace_policy FROM department_bots WHERE department_id=? AND agent_id=? AND status='active'",
            params![department,agent],|r|r.get(0))?)
    }

    pub fn bot_department_info(&self, agent: &str) -> Result<Option<(String, String, String)>> {
        Ok(self
            .0
            .lock()
            .query_row(
                "SELECT department_id, job_code, workspace_policy FROM department_bots WHERE agent_id=? AND status='active'",
                [agent],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }

    pub fn has_jobs(&self) -> bool {
        self.0
            .lock()
            .query_row("SELECT EXISTS(SELECT 1 FROM department_bots)", [], |r| {
                r.get(0)
            })
            .unwrap_or(true)
    }

    pub fn active_member(&self, department: &str, agent: &str, principal: &str) -> bool {
        self.0
            .lock()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM departments d
             JOIN department_members m ON m.department_id=d.id AND m.status='active'
             JOIN department_bots b ON b.department_id=d.id AND b.status='active'
             WHERE d.status='active' AND d.id=? AND b.agent_id=? AND m.principal_id=?)",
                params![department, agent, principal],
                |r| r.get(0),
            )
            .unwrap_or(false)
    }

    /// Validates an internal headless department service actor `service:<dept>:<source_agent>`.
    pub fn active_service_actor(&self, department: &str, target_agent: &str, principal: &str) -> bool {
        let Some(rest) = principal.strip_prefix("service:") else {
            return false;
        };
        let Some((dept_part, source_agent)) = rest.split_once(':') else {
            return false;
        };
        if dept_part != department || source_agent.trim().is_empty() {
            return false;
        }
        self.0
            .lock()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM departments d
                 JOIN department_bots t ON t.department_id=d.id AND t.agent_id=?2 AND t.status='active'
                 JOIN department_bots s ON s.department_id=d.id AND s.agent_id=?3 AND s.status='active'
                 WHERE d.status='active' AND d.id=?1)",
                params![department, target_agent, source_agent],
                |r| r.get(0),
            )
            .unwrap_or(false)
    }

    pub fn department_of(&self, agent: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .lock()
            .query_row(
                "SELECT department_id FROM department_bots WHERE agent_id=?",
                [agent],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn job_code_of(&self, agent: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .lock()
            .query_row(
                "SELECT job_code FROM department_bots WHERE agent_id=? AND status='active'",
                [agent],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn leader_of(&self, department: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .lock()
            .query_row(
                "SELECT leader_agent_id FROM departments WHERE id=? AND status='active'",
                [department],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
    }

    pub fn active_bot_by_job(
        &self,
        department: &str,
        job_code: &str,
        exclude_agent_id: Option<&str>,
    ) -> Result<Option<String>> {
        let needle = job_code.trim().to_ascii_lowercase();
        let conn = self.0.lock();
        let mut stmt = conn.prepare(
            "SELECT b.agent_id, lower(b.job_code)
             FROM department_bots b
             JOIN departments d ON d.id=b.department_id
             WHERE d.id=?1 AND d.status='active' AND b.status='active'
               AND (?2 IS NULL OR b.agent_id != ?2)
             ORDER BY b.agent_id",
        )?;
        let rows = stmt
            .query_map(params![department, exclude_agent_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if let Some((exact, _)) = rows.iter().find(|(_, code)| code == &needle) {
            return Ok(Some(exact.clone()));
        }
        if needle == "qa" {
            return Ok(rows
                .into_iter()
                .find(|(_, code)| code.starts_with("qa"))
                .map(|(id, _)| id));
        }
        Ok(None)
    }

    pub fn is_department_admin(&self, department: &str, actor: &PrincipalRecord) -> bool {
        if actor.system_role == SystemRole::SystemAdmin {
            return true;
        }
        self.0
            .lock()
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM departments d
                    LEFT JOIN department_members m
                      ON m.department_id=d.id AND m.principal_id=?2 AND m.status='active'
                    WHERE d.id=?1 AND d.status!='disabled'
                      AND (d.owner_principal_id=?2 OR m.role='admin')
                )",
                params![department, actor.id],
                |r| r.get(0),
            )
            .unwrap_or(false)
    }
    pub fn create(&self, actor: &PrincipalRecord, name: &str, owner: &str) -> Result<String> {
        if actor.system_role != SystemRole::SystemAdmin {
            return Err(Error::Denied);
        }
        if name.trim().is_empty() || name.len() > 256 {
            return Err(Error::Invalid);
        }
        let id = format!("dept_{}", uuid::Uuid::new_v4().simple());
        let mut conn = self.0.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM principals WHERE id=?)",
            [owner],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(Error::Invalid);
        }
        tx.execute("INSERT INTO departments(id,name,owner_principal_id,created_at_ms,updated_at_ms) VALUES(?1,?2,?3,?4,?4)",params![id,name.trim(),owner,now_ms()])?;
        tx.execute(
            "INSERT INTO department_members(department_id,principal_id,role) VALUES(?,?,'admin')",
            params![id, owner],
        )?;
        tx.commit()?;
        Ok(id)
    }
    pub fn list(&self, actor: &PrincipalRecord, id: Option<&str>) -> Result<Vec<DepartmentView>> {
        let c = self.0.lock();
        let mut q=c.prepare("SELECT d.id,d.name,d.owner_principal_id,d.leader_agent_id,d.status,d.revision,
            (?1 OR m.role='admin' OR d.owner_principal_id=?2) FROM departments d LEFT JOIN department_members m
            ON d.id=m.department_id AND m.principal_id=?2 AND m.status='active'
            WHERE (?1 OR (m.principal_id IS NOT NULL AND d.status!='disabled')) AND (?3 IS NULL OR d.id=?3) ORDER BY d.name,d.id")?;
        let mut views = q
            .query_map(
                params![actor.system_role == SystemRole::SystemAdmin, actor.id, id],
                |r| {
                    Ok(DepartmentView {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        owner_principal_id: r.get(2)?,
                        leader_agent_id: r.get(3)?,
                        status: r.get(4)?,
                        revision: r.get(5)?,
                        can_manage: r.get(6)?,
                        members: vec![],
                        bots: vec![],
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for view in &mut views {
            view.members=c.prepare("SELECT principal_id,role,status,is_primary FROM department_members WHERE department_id=?1 AND (?2 OR principal_id=?3) ORDER BY principal_id")?
            .query_map(params![view.id,view.can_manage,actor.id],|r|Ok(DepartmentMembership{principal_id:r.get(0)?,role:r.get(1)?,status:r.get(2)?,is_primary:r.get(3)?}))?.collect::<rusqlite::Result<_>>()?;
            view.bots=c.prepare("SELECT agent_id,job_code,status FROM department_bots WHERE department_id=? AND (? OR status='active') ORDER BY agent_id")?
            .query_map(params![view.id,view.can_manage],|r|{let agent_id:String=r.get(0)?; Ok(DepartmentBotView{is_leader:view.leader_agent_id.as_ref()==Some(&agent_id),agent_id,job_code:r.get(1)?,status:r.get(2)?})})?.collect::<rusqlite::Result<_>>()?;
        }
        Ok(views)
    }
    pub fn change(
        &self,
        actor: &PrincipalRecord,
        id: &str,
        revision: i64,
        change: Change<'_>,
    ) -> Result<()> {
        let mut conn = self.0.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (owner,leader,status,rev)=tx.query_row("SELECT owner_principal_id,leader_agent_id,status,revision FROM departments WHERE id=?",[id],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,String>(2)?,r.get::<_,i64>(3)?))).optional()?.ok_or(Error::Missing)?;
        let sys = actor.system_role == SystemRole::SystemAdmin;
        if !sys && (status=="disabled" || !tx.query_row("SELECT EXISTS(SELECT 1 FROM department_members WHERE department_id=? AND principal_id=? AND status='active' AND role='admin')",params![id,actor.id],|r|r.get::<_,bool>(0))?){return Err(Error::Denied)}
        if revision != rev {
            return Err(Error::Conflict);
        }
        let (action, before, after, reason) = match change {
            Change::Leader(agent, why) => {
                if why.trim().is_empty() || why.len() > 1000 {
                    return Err(Error::Invalid);
                }
                if !tx.query_row("SELECT EXISTS(SELECT 1 FROM department_bots b JOIN agents a ON a.id=b.agent_id WHERE b.department_id=? AND b.agent_id=? AND b.status='active' AND a.kind='team_bot')",params![id,agent],|r|r.get::<_,bool>(0))?{return Err(Error::Conflict)}
                tx.execute(
                    "UPDATE departments SET leader_agent_id=? WHERE id=?",
                    params![agent, id],
                )?;
                ("leader", leader.as_deref(), Some(agent), why)
            }
            Change::Member(pid, role, active, primary) => {
                if pid == actor.id || pid == owner {
                    return Err(Error::Denied);
                }
                if !matches!(role, "admin" | "member") {
                    return Err(Error::Invalid);
                }
                if !sys && actor.id!=owner && (role=="admin" || tx.query_row("SELECT EXISTS(SELECT 1 FROM department_members WHERE department_id=? AND principal_id=? AND role='admin')",params![id,pid],|r|r.get::<_,bool>(0))?){return Err(Error::Denied)}
                tx.execute("INSERT INTO department_members(department_id,principal_id,role,status,is_primary)
                    VALUES(?,?,?,?,?) ON CONFLICT(department_id,principal_id) DO UPDATE SET role=excluded.role,status=excluded.status,is_primary=excluded.is_primary,source='manual'",
                    params![id,pid,role,if active{"active"}else{"inactive"},primary&&active]).map_err(conflict)?;
                if active && primary {
                    tx.execute("INSERT INTO org_migration_map(source_key,legacy_value,candidate_id,decision,decided_by,decided_at_ms)
                        SELECT 'employee:'||id,department,?1,'confirmed',?2,?3 FROM principals WHERE id=?4
                        ON CONFLICT(source_key) DO UPDATE SET legacy_value=excluded.legacy_value,candidate_id=excluded.candidate_id,
                        decision='confirmed',decided_by=excluded.decided_by,decided_at_ms=excluded.decided_at_ms",
                        params![id,actor.id,now_ms(),pid])?;
                } else {
                    tx.execute("UPDATE org_migration_map SET decision='revoked', decided_by=?,decided_at_ms=? WHERE source_key='employee:'||? AND candidate_id=?",params![actor.id,now_ms(),pid,id])?;
                }
                (
                    "member",
                    None,
                    Some(pid),
                    if active { role } else { "inactive" },
                )
            }
            Change::Patch(name, state) => {
                if !sys {
                    return Err(Error::Denied);
                }
                if name.is_some_and(|n| n.trim().is_empty() || n.len() > 256)
                    || state.is_some_and(|s| !matches!(s, "draft" | "active" | "disabled"))
                {
                    return Err(Error::Invalid);
                }
                tx.execute("UPDATE departments SET name=coalesce(?,name),status=coalesce(?,status) WHERE id=?",params![name,state,id]).map_err(conflict)?;
                ("department", Some(status.as_str()), state, "")
            }
            Change::Provision(profile, job, policy) => {
                if status == "disabled"
                    || profile.kind != ea_protocol::AgentKind::TeamBot
                    || profile.owner_id != actor.id
                {
                    return Err(Error::Denied);
                }
                let json = serde_json::to_string(profile).map_err(|_| Error::Invalid)?;
                tx.execute("INSERT INTO agents(id,kind,owner_id,published,profile_json,updated_at_ms) VALUES(?,'team_bot',?,0,?,?)",
                    params![profile.id,actor.id,json,profile.updated_at_ms]).map_err(conflict)?;
                tx.execute("INSERT INTO department_bots(agent_id,department_id,job_code,workspace_policy) VALUES(?,?,?,?)",
                    params![profile.id,id,job,policy]).map_err(conflict)?;
                ("provision", None, Some(profile.id.as_str()), job)
            }
            Change::Retire(agent, reason) => {
                if reason.trim().is_empty() || reason.len() > 1000 {
                    return Err(Error::Invalid);
                }
                if leader.as_deref()==Some(agent)||tx.query_row("SELECT EXISTS(SELECT 1 FROM agent_tasks WHERE agent_id=? AND status='open')",[agent],|r|r.get::<_,bool>(0))?{return Err(Error::Conflict)}
                if tx.execute("UPDATE department_bots SET status='retiring',revision=revision+1 WHERE department_id=? AND agent_id=? AND status='active'",params![id,agent])?!=1{return Err(Error::Conflict)}
                tx.execute(
                    "INSERT INTO org_retirements VALUES(?,'pending',?,?)",
                    params![agent, actor.id, now_ms()],
                )?;
                ("retire", Some(agent), None, reason)
            }
            Change::Bind(agent, job) => {
                if !sys {
                    return Err(Error::Denied);
                }
                if job.trim().is_empty() || job.len() > 128 {
                    return Err(Error::Invalid);
                }
                tx.execute(
                    "INSERT INTO department_bots(agent_id,department_id,job_code) VALUES(?,?,?)",
                    params![agent, id, job],
                )
                .map_err(conflict)?;
                ("bind", None, Some(agent), job)
            }
        };
        let now = now_ms();
        tx.execute(
            "UPDATE departments SET revision=revision+1,updated_at_ms=? WHERE id=?",
            params![now, id],
        )?;
        tx.execute(
            "INSERT INTO org_audit VALUES(?,?,?,?,?,?,?,?)",
            params![id, rev + 1, actor.id, action, before, after, reason, now],
        )?;
        tx.commit()?;
        Ok(())
    }
}
fn conflict(e: rusqlite::Error) -> Error {
    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
        Error::Conflict
    } else {
        Error::Storage(e)
    }
}
pub enum Change<'a> {
    Leader(&'a str, &'a str),
    Member(&'a str, &'a str, bool, bool),
    Patch(Option<&'a str>, Option<&'a str>),
    Bind(&'a str, &'a str),
    Retire(&'a str, &'a str),
    Provision(&'a ea_protocol::AgentProfile, &'a str, &'a str),
}

impl Departments {
    pub fn preview(&self, actor: &PrincipalRecord) -> Result<serde_json::Value> {
        use serde_json::json;
        if actor.system_role != SystemRole::SystemAdmin {
            return Err(Error::Denied);
        }
        let c = self.0.lock();
        let mut labels=c.prepare("SELECT p.id,p.department,m.candidate_id,m.decision FROM principals p LEFT JOIN org_migration_map m
            ON m.source_key='employee:'||p.id AND m.legacy_value=p.department ORDER BY p.id")?;
        let members = labels
            .query_map([], |r| {
                let label: String = r.get(1)?;
                let candidates = c
                    .prepare("SELECT id FROM departments WHERE name=? ORDER BY id")?
                    .query_map([label.trim()], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(
                    json!({"principal_id":r.get::<_,String>(0)?,"legacy_label":label,
                "candidates":candidates,"selected":r.get::<_,Option<String>>(2)?,
                "decision":r.get::<_,Option<String>>(3)?.unwrap_or_else(||"pending".into())}),
                )
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let orphan_bots=c.prepare("SELECT id FROM agents a WHERE kind='team_bot' AND NOT EXISTS(SELECT 1 FROM department_bots WHERE agent_id=a.id) ORDER BY id")?
            .query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let ambiguous_grants=c.prepare("SELECT DISTINCT a.id FROM agents a,json_each(a.profile_json,'$.access_grants') g
            WHERE json_extract(g.value,'$.subject_kind')='department' AND (SELECT count(*) FROM departments WHERE name=json_extract(g.value,'$.subject_id'))!=1 ORDER BY a.id")?
            .query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let groups = c
            .prepare(
                "SELECT a.id FROM agents a,json_each(a.profile_json,'$.member_agent_ids') m
            LEFT JOIN department_bots b ON b.agent_id=m.value WHERE a.kind='group' GROUP BY a.id
            HAVING count(DISTINCT b.department_id)>1 OR count(b.agent_id)<count(*) ORDER BY a.id",
            )?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(
            json!({"employees":members,"unassigned_bots":orphan_bots,"ambiguous_grants":ambiguous_grants,"groups_to_review":groups}),
        )
    }
}

impl Departments {
    pub fn pending(&self) -> Result<Vec<String>> {
        let c = self.0.lock();
        Ok(
            c.prepare("SELECT agent_id FROM org_retirements WHERE stage='pending'")?
                .query_map([], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?,
        )
    }
    pub fn archive(&self, agent: &str) -> Result<()> {
        let mut c = self.0.lock();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE mcp_servers SET enabled=0 WHERE owner_kind='agent' AND owner_id=?",
            [agent],
        )?;
        tx.execute(
            "UPDATE department_bots SET status='archived' WHERE agent_id=? AND status='retiring'",
            [agent],
        )?;
        tx.execute(
            "UPDATE org_retirements SET stage='archived',updated_at_ms=? WHERE agent_id=?",
            params![now_ms(), agent],
        )?;
        tx.commit()?;
        Ok(())
    }
}

impl Departments {
    pub fn apply_personal_policy(&self, policy: &ea_protocol::EnterpriseConfig) -> Result<()> {
        let mut c = self.0.lock();
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS org_paused_resources(
            kind TEXT NOT NULL,resource_id TEXT NOT NULL,was_enabled INTEGER NOT NULL,
            reason TEXT NOT NULL,paused_at_ms INTEGER NOT NULL,PRIMARY KEY(kind,resource_id));",
        )?;
        if !policy.personal_routines_enabled {
            tx.execute("INSERT OR IGNORE INTO org_paused_resources SELECT 'routine',id,enabled,'personal_routines_disabled',?
                FROM routines WHERE agent_id IN (SELECT id FROM agents WHERE kind='personal')",[now_ms()])?;
            tx.execute("UPDATE routines SET enabled=0,next_run_ms=NULL WHERE agent_id IN (SELECT id FROM agents WHERE kind='personal')",[])?;
        }
        if !policy.personal_connectors_enabled {
            tx.execute("INSERT OR IGNORE INTO org_paused_resources SELECT 'connector',id,enabled,'personal_connectors_disabled',?
                FROM mcp_servers WHERE owner_kind='agent' AND owner_id IN (SELECT id FROM agents WHERE kind='personal')",[now_ms()])?;
            tx.execute("UPDATE mcp_servers SET enabled=0 WHERE owner_kind='agent' AND owner_id IN (SELECT id FROM agents WHERE kind='personal')",[])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn boro_seat(&self, group: &str, member: &str) -> Result<bool> {
        Ok(self.0.lock().query_row("SELECT EXISTS(SELECT 1 FROM group_seats WHERE group_id=? AND legacy_member_id=? AND seat_kind='group_boro')",params![group,member],|r|r.get(0))?)
    }
}
