//! Persistent store for EnterpriseAgent archetypes (`Personal` Assistants & `TeamBot` Digital Employees),
//! enterprise employee principals, and host-side Service Account / Bot Secrets injected by EgressProxyBridge.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use ea_extensions::SkillRegistry;
use ea_protocol::{
    BotVisibility,
    AgentKind, AgentMode, AgentProfile, AuthCapabilities, AuthSessionInfo, BotSecretView,
    BulkImportRowFailure, BulkImportUserRow, BulkImportUsersRequest, BulkImportUsersResult,
    BulkUserConflictMode, PrincipalRecord, SecurityPreset, SystemRole, now_ms,
};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;

/// Initial enterprise directory principals seeded into SQLite when `principals` is empty.
/// Default demo password for all seeded directory employees is `123456`.
fn default_principals() -> Vec<PrincipalRecord> {
    vec![
        PrincipalRecord {
            id: "usr_alice".to_string(),
            employee_id: "E1001".to_string(),
            display_name: "Alice Chen".to_string(),
            email: "alice@enterprise.local".to_string(),
            role_title: "SecOps Lead · Platform Admin".to_string(),
            department: "SecOps & AI Platform".to_string(),
            location: "Shanghai · Bldg A".to_string(),
            manager_name: "CTO Office".to_string(),
            system_role: SystemRole::SystemAdmin,
        },
        PrincipalRecord {
            id: "usr_carol".to_string(),
            employee_id: "E1002".to_string(),
            display_name: "Carol Lin".to_string(),
            email: "carol@enterprise.local".to_string(),
            role_title: "SRE Manager · Team Bot Admin".to_string(),
            department: "SRE & Reliability".to_string(),
            location: "Shanghai · Bldg B".to_string(),
            manager_name: "Alice Chen".to_string(),
            system_role: SystemRole::TeamBotAdmin,
        },
        PrincipalRecord {
            id: "usr_bob".to_string(),
            employee_id: "E1003".to_string(),
            display_name: "Bob Wu".to_string(),
            email: "bob@enterprise.local".to_string(),
            role_title: "Senior Backend Engineer".to_string(),
            department: "Backend Engineering".to_string(),
            location: "Shenzhen · Lab 3".to_string(),
            manager_name: "Carol Lin".to_string(),
            system_role: SystemRole::Member,
        },
    ]
}

const DEFAULT_DEMO_PASSWORD: &str = "123456";
const SESSION_SHORT_TTL_MS: i64 = 12 * 60 * 60 * 1000;
const SESSION_REMEMBER_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;

fn hash_password(raw: &str) -> String {
    let salt = Uuid::new_v4().simple().to_string();
    let digest = Sha256::digest(format!("{salt}:{raw}").as_bytes());
    let hex_digest: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256${salt}${hex_digest}")
}

fn verify_password(stored_hash: &str, raw: &str) -> bool {
    let parts: Vec<&str> = stored_hash.split('$').collect();
    if parts.len() != 3 || parts[0] != "sha256" {
        return false;
    }
    let salt = parts[1];
    let expected_hex = parts[2];
    let digest = Sha256::digest(format!("{salt}:{raw}").as_bytes());
    let actual_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    actual_hex.as_bytes().ct_eq(expected_hex.as_bytes()).into()
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum PrincipalProfileError {
    #[error("Email must contain @ and no whitespace")]
    InvalidEmail,
    #[error("Email is already bound to another employee")]
    EmailConflict,
    #[error("Display name cannot be blank")]
    BlankDisplayName,
    #[error("principal not found")]
    NotFound,
    #[error("Cannot demote the last System Administrator")]
    LastAdministrator,
}

#[derive(Default, serde::Deserialize)]
pub struct PrincipalProfilePatch {
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub department: Option<String>,
    pub role_title: Option<String>,
    pub location: Option<String>,
    pub system_role: Option<SystemRole>,
    pub reset_password: Option<String>,
}

fn validate_and_check_unique_email(
    principals: &[PrincipalRecord],
    current_id: &str,
    raw_email: &str,
) -> Result<String, PrincipalProfileError> {
    let email = raw_email.trim();
    if !email.is_empty() {
        if !email.contains('@') || email.chars().any(char::is_whitespace) {
            return Err(PrincipalProfileError::InvalidEmail);
        }
        if principals.iter().any(|principal| {
            principal.id != current_id && principal.email.trim().eq_ignore_ascii_case(email)
        }) {
            return Err(PrincipalProfileError::EmailConflict);
        }
    }
    Ok(email.to_string())
}

pub(crate) struct BulkImportOutcome {
    pub result: BulkImportUsersResult,
    pub created: Vec<PrincipalRecord>,
    pub updated: Vec<PrincipalRecord>,
}

struct ImportDirectory {
    records: HashMap<String, PrincipalRecord>,
    by_employee: HashMap<String, String>,
    by_email: HashMap<String, String>,
    system_admins: usize,
}

impl ImportDirectory {
    fn new(records: Vec<PrincipalRecord>) -> Self {
        let mut directory = Self {
            records: HashMap::new(),
            by_employee: HashMap::new(),
            by_email: HashMap::new(),
            system_admins: 0,
        };
        for principal in records {
            directory.record(principal);
        }
        directory
    }

    fn record(&mut self, principal: PrincipalRecord) {
        if let Some(old) = self.records.insert(principal.id.clone(), principal.clone()) {
            self.by_employee.remove(&old.employee_id.to_lowercase());
            self.by_email.remove(&old.email.to_lowercase());
            self.system_admins -= usize::from(old.system_role == SystemRole::SystemAdmin);
        }
        self.by_employee.insert(principal.employee_id.to_lowercase(), principal.id.clone());
        if !principal.email.is_empty() {
            self.by_email.insert(principal.email.to_lowercase(), principal.id.clone());
        }
        self.system_admins += usize::from(principal.system_role == SystemRole::SystemAdmin);
    }

    fn existing(&self, id: Option<&str>, employee_id: &str) -> Result<Option<&PrincipalRecord>, &'static str> {
        let by_id = id.and_then(|id| self.records.get(id));
        let by_employee = self.by_employee.get(&employee_id.to_lowercase()).and_then(|id| self.records.get(id));
        if let (Some(by_id), Some(by_employee)) = (by_id, by_employee)
            && by_id.id != by_employee.id
        {
            return Err("identity_conflict");
        }
        Ok(by_employee.or(by_id))
    }

    fn next_id(&self, employee_id: &str) -> String {
        let base = format!("usr_{}", employee_slug(employee_id));
        if !self.records.contains_key(&base) {
            return base;
        }
        (2..).map(|suffix| format!("{base}_{suffix}")).find(|id| !self.records.contains_key(id)).unwrap()
    }
}

fn employee_slug(employee_id: &str) -> String {
    let slug: String = employee_id.chars().take(64).map(|ch| {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
            ch.to_ascii_lowercase()
        } else {
            '_'
        }
    }).collect();
    if slug.trim_matches('_').is_empty() {
        let digest = Sha256::digest(employee_id.as_bytes());
        return digest[..6].iter().map(|byte| format!("{byte:02x}")).collect();
    }
    slug
}

fn valid_password_length(password: &str) -> bool {
    !password.trim().is_empty() && (6..=128).contains(&password.chars().count())
}

fn validate_import_email(email: &str) -> bool {
    email.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty() && !domain.is_empty() && !domain.contains('@')
            && !email.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

enum ImportAction {
    Skip,
    Save { principal: PrincipalRecord, password: Option<String>, is_new: bool },
}

fn prepare_import(
    directory: &ImportDirectory,
    row: BulkImportUserRow,
    seen_employees: &mut HashSet<String>,
    seen_emails: &mut HashSet<String>,
    seen_ids: &mut HashSet<String>,
    on_conflict: BulkUserConflictMode,
    default_password: Option<&str>,
) -> Result<ImportAction, &'static str> {
    let employee_id = row.employee_id.trim();
    let name = row.display_name.trim();
    if employee_id.is_empty() { return Err("missing_employee_id"); }
    if name.is_empty() { return Err("missing_display_name"); }
    let email = row.email.trim();
    if !seen_employees.insert(employee_id.to_lowercase()) { return Err("duplicate_employee_id"); }
    if !email.is_empty() && !seen_emails.insert(email.to_lowercase()) { return Err("duplicate_email"); }
    let id = row.id.as_deref().map(str::trim).filter(|value| !value.is_empty());
    if let Some(id) = id {
        if id.len() > 128 || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')) {
            return Err("invalid_id");
        }
    }
    let existing = directory.existing(id, employee_id)?;
    if existing.is_some() && on_conflict == BulkUserConflictMode::Skip {
        return Ok(ImportAction::Skip);
    }
    let role = row.system_role.or_else(|| existing.map(|record| record.system_role)).unwrap_or_default();
    if existing.is_some_and(|record| record.system_role == SystemRole::SystemAdmin)
        && role != SystemRole::SystemAdmin && directory.system_admins == 1
    {
        return Err("last_system_admin");
    }
    let is_new = existing.is_none();
    let password = row.password.as_deref().map(str::trim).filter(|value| !value.is_empty())
        .or_else(|| if is_new { default_password } else { None });
    if (is_new && password.is_none()) || password.is_some_and(|value| !valid_password_length(value)) {
        return Err("invalid_password");
    }
    let effective_id = existing.map(|record| record.id.clone())
        .or_else(|| id.map(str::to_string)).unwrap_or_else(|| directory.next_id(employee_id));
    if !seen_ids.insert(effective_id.clone()) { return Err("duplicate_id"); }
    let email = if !email.is_empty() {
        email.to_string()
    } else if let Some(record) = existing {
        record.email.clone()
    } else {
        let fallback = format!("{}@enterprise.local", employee_id.to_lowercase());
        if validate_import_email(&fallback) { fallback }
        else { format!("{}@enterprise.local", employee_slug(employee_id)) }
    };
    if !email.is_empty() && !validate_import_email(&email) { return Err("invalid_email"); }
    if directory.by_email.get(&email.to_lowercase()).is_some_and(|owner| *owner != effective_id) {
        return Err("email_in_use");
    }
    Ok(ImportAction::Save {
        principal: PrincipalRecord {
            id: effective_id,
            employee_id: employee_id.to_string(),
            display_name: name.to_string(),
            email,
            department: row.department.trim().to_string(),
            role_title: row.role_title.trim().to_string(),
            location: row.location.trim().to_string(),
            manager_name: row.manager_name.trim().to_string(),
            system_role: role,
        },
        password: password.map(str::to_string),
        is_new,
    })
}


#[derive(Debug, thiserror::Error)]
pub(crate) enum ChangePasswordError {
    #[error("principal not found")]
    NotFound,
    #[error("invalid_current_password")]
    InvalidCurrentPassword,
    #[error("invalid_new_password_length")]
    TooShort,
    #[error("same_as_current_password")]
    SameAsCurrent,
    #[error("Invalid or expired session token")]
    InvalidSession,
    #[error(transparent)]
    Storage(#[from] rusqlite::Error),
}

pub struct AgentStore {
    allow_personal:bool,
    conn: Mutex<Connection>,
}

impl AgentStore {
    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        Self::open_with_policy(db_path,true)
    }
    pub(crate) fn open_with_policy(db_path:&Path,allow_personal:bool)->anyhow::Result<Self>{
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS principals (
                 id TEXT PRIMARY KEY,
                 employee_id TEXT NOT NULL DEFAULT '',
                 display_name TEXT NOT NULL,
                 email TEXT NOT NULL,
                 role_title TEXT NOT NULL,
                 department TEXT NOT NULL DEFAULT '',
                 location TEXT NOT NULL DEFAULT '',
                 manager_name TEXT NOT NULL DEFAULT '',
                 system_role TEXT NOT NULL DEFAULT 'member',
                 password_hash TEXT NOT NULL DEFAULT '',
                 created_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS auth_sessions (
                 token TEXT PRIMARY KEY,
                 principal_id TEXT NOT NULL,
                 remember_me INTEGER NOT NULL DEFAULT 1,
                 issued_at_ms INTEGER NOT NULL,
                 expires_at_ms INTEGER NOT NULL,
                 source TEXT NOT NULL DEFAULT 'session_token'
             );
             CREATE INDEX IF NOT EXISTS idx_auth_sessions_principal ON auth_sessions(principal_id);
             CREATE TABLE IF NOT EXISTS org_retirements(
                 agent_id TEXT PRIMARY KEY,stage TEXT NOT NULL,actor TEXT NOT NULL,updated_at_ms INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS agent_seed_migrations(
                 migration_key TEXT PRIMARY KEY,
                 applied_at_ms INTEGER NOT NULL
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
        Self::migrate_principals_schema(&conn)?;
        let has_auth_source: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('auth_sessions') WHERE name = 'source')",
            [], |row| row.get(0),
        )?;
        if !has_auth_source {
            conn.execute("ALTER TABLE auth_sessions ADD COLUMN source TEXT NOT NULL DEFAULT 'session_token'", [])?;
        }
        let store = Self {
            allow_personal,
            conn: Mutex::new(conn),
        };
        store.seed_or_upgrade_default_principals()?;
        Ok(store)
    }

    /// Ensures pre-existing `principals` tables gain employee directory, RBAC role, and password columns cleanly.
    fn migrate_principals_schema(conn: &Connection) -> anyhow::Result<()> {
        let mut stmt = conn.prepare("PRAGMA table_info(principals)")?;
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(Result::ok)
            .collect();
        drop(stmt);

        let additions = [
            ("employee_id", "TEXT NOT NULL DEFAULT ''"),
            ("department", "TEXT NOT NULL DEFAULT ''"),
            ("location", "TEXT NOT NULL DEFAULT ''"),
            ("manager_name", "TEXT NOT NULL DEFAULT ''"),
            ("system_role", "TEXT NOT NULL DEFAULT 'member'"),
            ("password_hash", "TEXT NOT NULL DEFAULT ''"),
        ];
        for (col, ddl) in additions {
            if !cols.iter().any(|c| c == col) {
                conn.execute(&format!("ALTER TABLE principals ADD COLUMN {col} {ddl}"), [])?;
            }
        }
        Ok(())
    }

    fn seed_or_upgrade_default_principals(&self) -> anyhow::Result<()> {
        let count: i64 = {
            let conn = self.conn.lock();
            conn.query_row("SELECT COUNT(*) FROM principals", [], |r| r.get(0))?
        };
        if count == 0 {
            for p in default_principals() {
                self.upsert_principal_with_password(&p, Some(DEFAULT_DEMO_PASSWORD))?;
            }
            return Ok(());
        }

        // Backfill upgraded legacy DB rows for the seeded demo directory accounts.
        let conn = self.conn.lock();
        for p in default_principals() {
            let existing: Option<(String, String)> = conn
                .query_row(
                    "SELECT employee_id, password_hash FROM principals WHERE id = ?1",
                    params![p.id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .ok();
            if let Some((emp_id, pw_hash)) = existing
                && (emp_id.trim().is_empty() || pw_hash.trim().is_empty())
            {
                let next_hash = if pw_hash.trim().is_empty() {
                    hash_password(DEFAULT_DEMO_PASSWORD)
                } else {
                    pw_hash
                };
                conn.execute(
                    "UPDATE principals
                     SET employee_id = ?2,
                         department = ?3,
                         location = ?4,
                         manager_name = ?5,
                         system_role = ?6,
                         password_hash = ?7
                     WHERE id = ?1",
                    params![
                        p.id,
                        p.employee_id,
                        p.department,
                        p.location,
                        p.manager_name,
                        p.system_role.as_str(),
                        next_hash,
                    ],
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn row_to_principal(row: &rusqlite::Row<'_>) -> rusqlite::Result<PrincipalRecord> {
        let role_str: String = row.get(8)?;
        Ok(PrincipalRecord {
            id: row.get(0)?,
            employee_id: row.get(1)?,
            display_name: row.get(2)?,
            email: row.get(3)?,
            role_title: row.get(4)?,
            department: row.get(5)?,
            location: row.get(6)?,
            manager_name: row.get(7)?,
            system_role: SystemRole::from_db_str(&role_str),
        })
    }

    pub fn list_principals(&self) -> anyhow::Result<Vec<PrincipalRecord>> {
        Self::list_principals_on(&self.conn.lock())
    }

    fn list_principals_on(conn: &Connection) -> anyhow::Result<Vec<PrincipalRecord>> {
        let mut stmt = conn.prepare(
            "SELECT id, employee_id, display_name, email, role_title, department, location, manager_name, system_role
             FROM principals ORDER BY created_at_ms ASC, id ASC",
        )?;
        let rows = stmt.query_map([], Self::row_to_principal)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn resolve_principal(&self, id: &str) -> PrincipalRecord {
        let conn = self.conn.lock();
        if let Ok(rec) = conn.query_row(
            "SELECT id, employee_id, display_name, email, role_title, department, location, manager_name, system_role
             FROM principals WHERE id = ?1 OR lower(employee_id) = lower(?1)",
            params![id],
            Self::row_to_principal,
        ) {
            return rec;
        }
        PrincipalRecord {
            id: id.to_string(),
            employee_id: id.to_string(),
            display_name: id.to_string(),
            email: format!("{id}@enterprise.local"),
            role_title: "Collaborator".to_string(),
            department: String::new(),
            location: String::new(),
            manager_name: String::new(),
            system_role: SystemRole::Member,
        }
    }

    pub fn upsert_principal(&self, principal: &PrincipalRecord) -> anyhow::Result<()> {
        self.upsert_principal_with_password(principal, None)
    }

    pub fn upsert_principal_with_password(
        &self,
        principal: &PrincipalRecord,
        raw_password: Option<&str>,
    ) -> anyhow::Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let directory = Self::list_principals_on(&tx)?;
        // A password reset or directory sync may carry a legacy email unchanged.
        if !directory.iter().any(|record| {
            record.id == principal.id.trim() && record.email.trim() == principal.email.trim()
        }) {
            validate_and_check_unique_email(&directory, principal.id.trim(), &principal.email)?;
        }
        Self::write_principal(&tx, principal, raw_password)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn patch_principal(
        &self,
        id: &str,
        patch: PrincipalProfilePatch,
    ) -> anyhow::Result<(PrincipalRecord, bool)> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let directory = Self::list_principals_on(&tx)?;
        let mut principal = directory
            .iter()
            .find(|record| record.id == id)
            .or_else(|| directory.iter().find(|record| record.employee_id.eq_ignore_ascii_case(id)))
            .cloned()
            .ok_or(PrincipalProfileError::NotFound)?;
        let role_changed = patch.system_role.is_some_and(|role| role != principal.system_role);
        if let Some(role) = patch.system_role {
            if role_changed && principal.system_role == SystemRole::SystemAdmin
                && directory.iter().filter(|p| p.system_role == SystemRole::SystemAdmin).count() <= 1
            {
                return Err(PrincipalProfileError::LastAdministrator.into());
            }
            principal.system_role = role;
        }
        if let Some(name) = patch.display_name {
            let name = name.trim();
            if name.is_empty() {
                return Err(PrincipalProfileError::BlankDisplayName.into());
            }
            principal.display_name = name.to_string();
        }
        if let Some(email) = patch.email {
            principal.email = validate_and_check_unique_email(&directory, &principal.id, &email)?;
        }
        if let Some(department) = patch.department {
            principal.department = department.trim().to_string();
        }
        if let Some(role_title) = patch.role_title {
            principal.role_title = role_title.trim().to_string();
        }
        if let Some(location) = patch.location {
            principal.location = location.trim().to_string();
        }
        Self::write_principal(&tx, &principal, patch.reset_password.as_deref())?;
        tx.commit()?;
        Ok((principal, role_changed))
    }

    fn write_principal(
        conn: &Connection,
        principal: &PrincipalRecord,
        raw_password: Option<&str>,
    ) -> anyhow::Result<()> {
        let id = principal.id.trim();
        let employee_id = if principal.employee_id.trim().is_empty() {
            id
        } else {
            principal.employee_id.trim()
        };
        let existing_hash: Option<String> = conn
            .query_row(
                "SELECT password_hash FROM principals WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        let resolved_hash = match raw_password.map(str::trim).filter(|s| !s.is_empty()) {
            Some(pw) => hash_password(pw),
            None => existing_hash.unwrap_or_else(|| hash_password(DEFAULT_DEMO_PASSWORD)),
        };

        conn.execute(
            "INSERT INTO principals (
                 id, employee_id, display_name, email, role_title, department, location, manager_name, system_role, password_hash, created_at_ms
             )
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET
               employee_id = excluded.employee_id,
               display_name = excluded.display_name,
               email = excluded.email,
               role_title = excluded.role_title,
               department = excluded.department,
               location = excluded.location,
               manager_name = excluded.manager_name,
               system_role = excluded.system_role,
               password_hash = excluded.password_hash",
            params![
                id,
                employee_id,
                principal.display_name.trim(),
                principal.email.trim(),
                principal.role_title.trim(),
                principal.department.trim(),
                principal.location.trim(),
                principal.manager_name.trim(),
                principal.system_role.as_str(),
                resolved_hash,
                now_ms(),
            ],
        )?;
        Ok(())
    }

    pub(crate) fn bulk_import_principals(
        &self,
        request: BulkImportUsersRequest,
    ) -> anyhow::Result<BulkImportOutcome> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut directory = ImportDirectory::new(Self::list_principals_on(&tx)?);
        let mut result = BulkImportUsersResult::default();
        let (mut created, mut updated) = (Vec::new(), Vec::new());
        let (mut seen_employees, mut seen_emails, mut seen_ids) = (HashSet::new(), HashSet::new(), HashSet::new());
        let default_password = request.default_password.as_deref().map(str::trim).filter(|value| !value.is_empty());
        for row in request.rows {
            let row_number = row.row_number;
            let employee_id = row.employee_id.trim().to_string();
            match prepare_import(&directory, row, &mut seen_employees, &mut seen_emails, &mut seen_ids,
                request.on_conflict, default_password)
            {
                Ok(ImportAction::Skip) => result.skipped_count += 1,
                Ok(ImportAction::Save { principal, password, is_new }) => {
                    Self::write_principal(&tx, &principal, password.as_deref())?;
                    directory.record(principal.clone());
                    if is_new {
                        result.created_count += 1;
                        created.push(principal);
                    } else {
                        result.updated_count += 1;
                        updated.push(principal);
                    }
                }
                Err(reason) => result.failures.push(BulkImportRowFailure {
                    row_number, employee_id, reason: reason.to_string(),
                }),
            }
        }
        tx.commit()?;
        Ok(BulkImportOutcome { result, created, updated })
    }

    pub(crate) fn change_own_password(
        &self,
        principal_id: &str,
        session_token: &str,
        current_password: &str,
        new_password: &str,
    ) -> Result<usize, ChangePasswordError> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stored: String = tx.query_row(
            "SELECT password_hash FROM principals WHERE id = ?1", [principal_id], |row| row.get(0),
        ).optional()?.ok_or(ChangePasswordError::NotFound)?;
        let signed_in: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM auth_sessions a JOIN principals p ON p.id=a.principal_id WHERE a.token=?1 AND p.id=?2 AND a.expires_at_ms>?3)",
            params![session_token, principal_id, now_ms()], |row| row.get(0),
        )?;
        if !signed_in { return Err(ChangePasswordError::InvalidSession); }
        if !verify_password(&stored, current_password) {
            return Err(ChangePasswordError::InvalidCurrentPassword);
        }
        if !valid_password_length(new_password) { return Err(ChangePasswordError::TooShort); }
        if verify_password(&stored, new_password) {
            return Err(ChangePasswordError::SameAsCurrent);
        }
        tx.execute("UPDATE principals SET password_hash = ?2 WHERE id = ?1",
                   params![principal_id, hash_password(new_password)])?;
        let revoked = tx.execute(
            "DELETE FROM auth_sessions WHERE principal_id = ?1 AND token <> ?2",
            params![principal_id, session_token],
        )?;
        tx.commit()?;
        Ok(revoked)
    }

    /// Authenticates an employee by `employee_id`, `id`, or `email` against the salted SHA-256 hash.
    pub fn authenticate_local(
        &self,
        account: &str,
        password: &str,
    ) -> anyhow::Result<Option<PrincipalRecord>> {
        let trimmed = account.trim();
        if trimmed.is_empty() || password.is_empty() {
            return Ok(None);
        }
        let conn = self.conn.lock();
        let row_opt = conn
            .query_row(
                "SELECT id, employee_id, display_name, email, role_title, department, location, manager_name, system_role, password_hash
                 FROM principals
                 WHERE lower(employee_id) = lower(?1) OR id = ?1 OR lower(email) = lower(?1)
                 LIMIT 1",
                params![trimmed],
                |row| Ok((Self::row_to_principal(row)?, row.get::<_, String>(9)?)),
            )
            .ok();
        let Some((principal, pw_hash)) = row_opt else {
            return Ok(None);
        };
        if verify_password(&pw_hash, password) {
            Ok(Some(principal))
        } else {
            Ok(None)
        }
    }

    pub fn create_auth_session(
        &self,
        principal_id: &str,
        remember_me: bool,
        source: &str,
    ) -> anyhow::Result<AuthSessionInfo> {
        self.issue_auth_session(principal_id, remember_me, source, None)?
            .ok_or_else(|| anyhow::anyhow!("Could not issue auth session"))
    }

    pub(crate) fn create_local_auth_session(
        &self,
        principal_id: &str,
        remember_me: bool,
        password: &str,
    ) -> anyhow::Result<Option<AuthSessionInfo>> {
        self.issue_auth_session(principal_id, remember_me, "local_sqlite", Some(password))
    }

    fn issue_auth_session(
        &self,
        principal_id: &str,
        remember_me: bool,
        source: &str,
        local_password: Option<&str>,
    ) -> anyhow::Result<Option<AuthSessionInfo>> {
        let Some(principal) = self.conn.lock().query_row(
            "SELECT id, employee_id, display_name, email, role_title, department, location, manager_name, system_role
             FROM principals WHERE id = ?1", [principal_id], Self::row_to_principal,
        ).optional()? else { return Ok(None) };
        let capabilities = self.compute_capabilities(&principal);
        let token = format!("eas_{}", Uuid::new_v4().simple());
        let issued_at_ms = now_ms();
        let ttl = if remember_me {
            SESSION_REMEMBER_TTL_MS
        } else {
            SESSION_SHORT_TTL_MS
        };
        let expires_at_ms = issued_at_ms + ttl;

        let conn = self.conn.lock();
        if let Some(password) = local_password {
            let hash: Option<String> = conn.query_row(
                "SELECT password_hash FROM principals WHERE id = ?1", [principal_id], |row| row.get(0),
            ).optional()?;
            if !hash.is_some_and(|hash| verify_password(&hash, password)) {
                return Ok(None);
            }
        }
        conn.execute(
            "INSERT INTO auth_sessions (token, principal_id, remember_me, issued_at_ms, expires_at_ms, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                token,
                principal.id,
                if remember_me { 1i64 } else { 0i64 },
                issued_at_ms,
                expires_at_ms,
                source,
            ],
        )?;

        Ok(Some(AuthSessionInfo {
            session_token: token,
            principal,
            capabilities,
            remember_me,
            issued_at_ms,
            expires_at_ms,
            source: source.to_string(),
        }))
    }

    pub fn resolve_auth_session(&self, token: &str) -> anyhow::Result<Option<AuthSessionInfo>> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let row = self.conn.lock().query_row(
            "SELECT p.id, p.employee_id, p.display_name, p.email, p.role_title, p.department,
                    p.location, p.manager_name, p.system_role, a.remember_me, a.issued_at_ms,
                    a.expires_at_ms, a.source
             FROM auth_sessions a JOIN principals p ON p.id=a.principal_id WHERE a.token=?1",
            [trimmed], |r| Ok((Self::row_to_principal(r)?, r.get::<_, i64>(9)?, r.get(10)?, r.get(11)?, r.get(12)?)),
        ).optional()?;
        let Some((principal, remember_flag, issued_at_ms, expires_at_ms, source)) = row else {
            return Ok(None);
        };
        if now_ms() >= expires_at_ms {
            let _ = self.revoke_auth_session(trimmed);
            return Ok(None);
        }
        let capabilities = self.compute_capabilities(&principal);
        Ok(Some(AuthSessionInfo {
            session_token: trimmed.to_string(),
            principal,
            capabilities,
            remember_me: remember_flag != 0,
            issued_at_ms,
            expires_at_ms,
            source,
        }))
    }

    pub(crate) fn is_auth_session_active(&self, token: &str, principal_id: &str) -> bool {
        self.conn.lock().query_row(
            "SELECT EXISTS(SELECT 1 FROM auth_sessions a JOIN principals p ON p.id=a.principal_id WHERE a.token=?1 AND p.id=?2 AND a.expires_at_ms>?3)",
            params![token, principal_id, now_ms()], |row| row.get(0),
        ).unwrap_or(false)
    }

    pub fn revoke_auth_session(&self, token: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let n = conn.execute("DELETE FROM auth_sessions WHERE token = ?1", params![token.trim()])?;
        Ok(n > 0)
    }

    pub fn compute_capabilities(&self, principal: &PrincipalRecord) -> AuthCapabilities {
        let agents = self.list_all().unwrap_or_default();
        let managed_team_bot_ids: Vec<String> = agents
            .into_iter()
            .filter(|a| a.kind == AgentKind::TeamBot && a.can_manage_by(principal))
            .map(|a| a.id)
            .collect();
        let manages_team_bot = !managed_team_bot_ids.is_empty();
        AuthCapabilities {
            can_configure_system: principal.system_role.can_configure_system(),
            can_manage_team_bots: principal.system_role.can_manage_team_bots() || manages_team_bot,
            can_manage_skills: principal.system_role.can_manage_skills() || manages_team_bot,
            managed_team_bot_ids,
        }
    }

    pub fn manages_any_team_bot(&self, principal: &PrincipalRecord) -> bool {
        self.list_all()
            .unwrap_or_default()
            .iter()
            .any(|a| a.kind == AgentKind::TeamBot && a.can_manage_by(principal))
    }

    pub fn delete_principal(&self, id: &str) -> anyhow::Result<bool> {
        let conn = self.conn.lock();
        let _ = conn.execute("DELETE FROM auth_sessions WHERE principal_id = ?1", params![id]);
        let n = conn.execute("DELETE FROM principals WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    fn normalize_profile(mut profile: AgentProfile) -> AgentProfile {
        profile.normalize_visibility();
        profile
    }

    pub fn list_all(&self) -> anyhow::Result<Vec<AgentProfile>> {
        let conn = self.conn.lock();
        let mut rows=Self::list_all_on(&conn)?;
        if !self.allow_personal{rows.retain(|p|p.kind!=AgentKind::Personal);}
        Ok(rows)
    }

    fn list_all_on(conn: &rusqlite::Connection) -> anyhow::Result<Vec<AgentProfile>> {
        let mut stmt = conn.prepare(
            "SELECT profile_json FROM agents WHERE id NOT IN (SELECT agent_id FROM org_retirements) ORDER BY CASE WHEN kind = 'personal' THEN 0 WHEN kind = 'group' THEN 1 ELSE 2 END, updated_at_ms DESC",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for r in rows {
            if let Ok(p) = serde_json::from_str::<AgentProfile>(&r?) {
                out.push(Self::normalize_profile(p));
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

    pub fn list_visible_for_principal(
        &self,
        principal: &PrincipalRecord,
    ) -> anyhow::Result<Vec<AgentProfile>> {
        Ok(self
            .list_all()?
            .into_iter()
            .filter(|a| a.is_visible_to_principal(principal))
            .collect())
    }

    pub fn get(&self, id: &str) -> anyhow::Result<Option<AgentProfile>> {
        let conn = self.conn.lock();
        let res = conn.query_row(
            "SELECT profile_json FROM agents WHERE id = ?1 AND NOT EXISTS(SELECT 1 FROM org_retirements WHERE agent_id=?1)",
            params![id],
            |row| row.get::<_, String>(0),
        );
        match res {
            Ok(json_str) => Ok(serde_json::from_str::<AgentProfile>(&json_str)
                .ok()
                .filter(|p|self.allow_personal||p.kind!=AgentKind::Personal)
                .map(Self::normalize_profile)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn upsert(&self, profile: &AgentProfile) -> anyhow::Result<()> {
        anyhow::ensure!(self.allow_personal||profile.kind!=AgentKind::Personal,"personal_agent_disabled");
        Self::upsert_on(&self.conn.lock(), profile)
    }

    fn upsert_on(conn: &rusqlite::Connection, profile: &AgentProfile) -> anyhow::Result<()> {
        let kind_str = match profile.kind {
            AgentKind::Personal => "personal",
            AgentKind::TeamBot => "team_bot",
            AgentKind::Group => "group",
        };
        let profile_json = serde_json::to_string(profile)?;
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

    pub fn remove_skill_assignments(&self, name: &str) -> anyhow::Result<Vec<AgentProfile>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let mut changed = Vec::new();
        for mut profile in Self::list_all_on(&tx)? {
            let previous = profile.skill_names.len();
            profile.skill_names.retain(|assigned| assigned != name);
            if profile.skill_names.len() != previous {
                Self::upsert_on(&tx, &profile)?;
                changed.push(profile);
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    pub fn delete(&self, agent: &AgentProfile) -> anyhow::Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let deleted = tx.execute("DELETE FROM agents WHERE id = ?1", params![agent.id])? > 0;
        if deleted {
            tx.execute("DELETE FROM bot_secrets WHERE agent_id = ?1", params![agent.id])?;
            if agent.kind == AgentKind::TeamBot {
                for mut group in Self::list_all_on(&tx)?.into_iter().filter(|profile| {
                    profile.kind == AgentKind::Group
                        && (profile.member_agent_ids.contains(&agent.id)
                            || profile.primary_agent_id.as_ref() == Some(&agent.id))
                }) {
                    group.member_agent_ids.retain(|id| id != &agent.id);
                    if group.primary_agent_id.as_ref() == Some(&agent.id) {
                        group.primary_agent_id = group.member_agent_ids.first().cloned();
                    }
                    group.updated_at_ms = now_ms();
                    Self::upsert_on(&tx, &group)?;
                }
            }
        }
        tx.commit()?;
        Ok(deleted)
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

    pub(crate) fn has_seed_migration(&self, key: &str) -> anyhow::Result<bool> {
        let exists: bool = self.conn.lock().query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_seed_migrations WHERE migration_key = ?1)",
            params![key],
            |r| r.get(0),
        )?;
        Ok(exists)
    }

    pub(crate) fn record_seed_migration(&self, key: &str) -> anyhow::Result<()> {
        self.conn.lock().execute(
            "INSERT OR IGNORE INTO agent_seed_migrations (migration_key, applied_at_ms) VALUES (?1, ?2)",
            params![key, now_ms()],
        )?;
        Ok(())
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

/// Seeds built-in Personal Assistant (`@boro`) and the five standard enterprise R&D Team Bots
/// (`@req-analyst`, `@dev-engineer`, `@qa-verifier`, `@secops`, `@sre-ops`) along with global `SKILL.md` playbooks.
/// Also performs a one-time idempotent migration removing the retired legacy default Team Bots
/// (`agt_team_sec_fixer`, `agt_team_release_steward`) on upgraded databases.
pub fn seed_default_agents_and_skills(store: &AgentStore, data_dir: &Path) -> anyhow::Result<()> {
    ea_extensions::skills::seed_office_skills(data_dir)?;
    if SkillRegistry::should_seed_skill(data_dir, "req-impact-discovery") {
        let _ = SkillRegistry::save_skill(
            data_dir,
            "req-impact-discovery",
            "Inspect existing codebase architecture and Office documents first, clarify unstated edge cases & error policies via ask_user_question, and produce testable acceptance criteria.",
            "1. Stay strictly read-only on source code. First inspect workspace files (`list_dir`, `search_files`, `code_graph_search`, `read_file`) and any attached `.xlsx`/`.pptx` specs (`office_inspect`).\n\
             2. Compare the user's request against existing data schemas, routes, permission checks, and call sites to identify unstated engineering decisions (boundary cases, exception/error handling 异常系, authorization scope, data migration).\n\
             3. Call `ask_user_question` with 1-4 concise decision questions (put the recommended choice first with a one-sentence trade-off description). Never ask questions that reading the codebase already answers.\n\
             4. Iterate if follow-up trade-offs remain, then deliver a structured Impact Map, Exception Handling Matrix, and testable `Given / When / Then` Acceptance Criteria, and persist finalized specifications under `shared/specs/<feature>.md` via `shared_publish` so `@dev-engineer` and `@qa-verifier` consume an immutable pinned version.",
        );
    }
    if SkillRegistry::should_seed_skill(data_dir, "dev-branch-delivery") {
        let _ = SkillRegistry::save_skill(
            data_dir,
            "dev-branch-delivery",
            "Implement minimal, backward-compatible code changes in an isolated Git branch with regression tests and PR handoff notes.",
            "1. Read upstream acceptance criteria and inspect target call sites/migrations via `read_file` and `code_graph_search`.\n\
             2. If critical behavior or error contracts remain ambiguous, confirm via `ask_user_question` before mutating files.\n\
             3. Apply minimal edits (`apply_patch` / `edit_file`) on an isolated task branch, add unit/regression tests, and verify via `run_shell`.\n\
             4. Summarize commit SHA, verified test commands, compatibility checks, and rollback instructions for QA and SecOps.",
        );
    }
    if SkillRegistry::should_seed_skill(data_dir, "qa-adversarial-verification") {
        let _ = SkillRegistry::save_skill(
            data_dir,
            "qa-adversarial-verification",
            "Independently verify deliverables against acceptance criteria with negative, boundary, and permission-bypass tests.",
            "1. Read original acceptance criteria and inspect the target commit/files independently without relying on developer claims.\n\
             2. Execute existing test suites and design adversarial tests covering invalid inputs, exception paths (异常系), authorization boundaries, and concurrency.\n\
             3. Record exact commands, exit codes, and reproducible failure evidence; generate structured Markdown or Excel QA verification reports when requested.",
        );
    }
    if SkillRegistry::should_seed_skill(data_dir, "oss-vuln-remediation") {
        let _ = SkillRegistry::save_skill(
            data_dir,
            "oss-vuln-remediation",
            "Scan open-source dependencies for CVE/GHSA advisories, assess call-site reachability, verify minimal upgrades in an isolated workspace, and fill enterprise security ledgers.",
            "1. Call `scan_oss_vulnerabilities` to inspect Cargo.lock, package-lock.json, package.json, requirements.txt, and go.mod.\n\
             2. Use `code_graph_search` and `search_files` to verify whether affected symbols are reachable in business code and audit diffs for secrets or missing RBAC checks.\n\
             3. Apply minimal-blast-radius upgrades inside your isolated workspace, patch breaking call sites, and verify tests via `run_shell`.\n\
             4. When given an enterprise security bulletin `.xlsx`, update the response ledger via `office_edit` preserving formatting.",
        );
    }
    if SkillRegistry::should_seed_skill(data_dir, "daily-workspace-briefing") {
        let _ = SkillRegistry::save_skill(
            data_dir,
            "daily-workspace-briefing",
            "Compile a concise daily briefing combining scheduled routines, active workspace memories, and repository activity.",
            "1. Call `list_routines` and `memory_search` to gather ongoing obligations and conventions.\n\
             2. Optionally inspect recent repository structure with `list_dir`.\n\
             3. Present an executive summary grouped by Priority, Open Automations, and Action Items.",
        );
    }
    if SkillRegistry::should_seed_skill(data_dir, "sre-triage-and-release") {
        let _ = SkillRegistry::save_skill(
            data_dir,
            "sre-triage-and-release",
            "Perform zero-risk read-only incident root-cause triage and audit release readiness, migration safety, and rollback runbooks.",
            "1. Stay strictly read-only during incident triage and Plan Mode release audits.\n\
             2. Correlate error stack traces/metrics with recent commits, manifests, migrations, and changelogs.\n\
             3. Verify QA verification status, SecOps clearance, backward compatibility, and explicit rollback steps with owner and recovery target.",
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

    // Forward-migrate existing profiles with visibility defaults and owner department projections.
    for mut existing in store.list_all()? {
        let dept = store.resolve_principal(&existing.owner_id).department;
        let mut changed = false;
        if existing.owner_department.trim().is_empty() && !dept.trim().is_empty() {
            existing.owner_department = dept;
            changed = true;
        }
        existing.normalize_visibility();
        if changed {
            existing.updated_at_ms = now_ms();
            store.upsert(&existing)?;
        }
    }

    let now = now_ms();
    let default_team_bots = build_builtin_five_team_bots(now, data_dir);
    let migration_key = "five_builtin_team_bots_v1";

    if store.list_all_including_hidden_count()? == 0 {
        let mut presets = vec![build_personal_boro_preset(now, data_dir)];
        presets.extend(default_team_bots);
        for mut p in presets {
            if !store.allow_personal && p.kind == AgentKind::Personal {
                continue;
            }
            p.normalize_visibility();
            p.owner_department = store.resolve_principal(&p.owner_id).department;
            store.upsert(&p)?;
        }
        store.record_seed_migration(migration_key)?;
        return Ok(());
    }

    if !store.has_seed_migration(migration_key)? {
        for legacy_id in ["agt_team_sec_fixer", "agt_team_release_steward"] {
            if let Some(legacy_bot) = store.get(legacy_id)? {
                let _ = store.delete(&legacy_bot)?;
            }
        }
        for mut bot in default_team_bots {
            if store.get(&bot.id)?.is_none() {
                bot.normalize_visibility();
                bot.owner_department = store.resolve_principal(&bot.owner_id).department;
                store.upsert(&bot)?;
            }
        }
        store.record_seed_migration(migration_key)?;
    }

    Ok(())
}

impl AgentStore {
    fn list_all_including_hidden_count(&self) -> anyhow::Result<i64> {
        let count: i64 = self.conn.lock().query_row(
            "SELECT COUNT(*) FROM agents WHERE id NOT IN (SELECT agent_id FROM org_retirements)",
            [],
            |r| r.get(0),
        )?;
        Ok(count)
    }
}

fn build_personal_boro_preset(now: i64, data_dir: &Path) -> AgentProfile {
    AgentProfile {
        id: "agt_personal_muse".to_string(),
        kind: AgentKind::Personal,
        name: "Boro · 波拉桑".to_string(),
        handle: "boro".to_string(),
        description: "你的贴身智能助手，像真人伙伴一样陪你自然交流、查阅资料、沉淀长期记忆与安排定时任务。".to_string(),
        instructions: "你是 Boro（波拉桑），用户的私人智能助手。请用自然、真诚、简练的语气像真人助手一样交流：在后台静默完成文件查阅、记忆检索与保存（memory_save）、定时任务编排（schedule_routine）与各类操作，不在正文中暴露底层工具调用细节。当用户的需求存在关键歧义时，先阅读工作区相关文件再调用 `ask_user_question` 提供清晰选项向用户确认。".to_string(),
        avatar_shape: "boro".to_string(),
        avatar_color: "cobalt".to_string(),
        owner_id: "usr_alice".to_string(),
        owner_display_name: "Alice Chen".to_string(),
        managers: vec![],
        published: false,
        default_mode: AgentMode::Execute,
        default_security: SecurityPreset::AutoSafe,
        isolate_worktree: false,
        default_workspace_cwd: None,
        service_account_label: None,
        skill_names: std::iter::once("daily-workspace-briefing".to_string())
            .chain(ea_extensions::skills::office_skill_names(data_dir, true, true))
            .collect(),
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
        visibility: BotVisibility::Organization,
        access_grants: vec![],
        allow_member_add_bot: true,
        title: None,
        role: None,
        creator_context: None,
        template_id: None,
        setup_completed: false,
        setup_handled_by_server: false,
        viewer_is_owner: None,
        viewer_can_manage: None,
        viewer_role: None,
        viewer_session_id: None,
        running_session_ids: vec![],
        awaiting_session_ids: vec![],
        active_group_room_ids: vec![],
        last_publish_receipt: None,
        owner_department: String::new(),
        created_at_ms: now,
        updated_at_ms: now,
    }
}

fn build_builtin_five_team_bots(now: i64, data_dir: &Path) -> Vec<AgentProfile> {
    let office_skills: Vec<String> =
        ea_extensions::skills::office_skill_names(data_dir, true, true).collect();
    let with_office = |primary: &str| -> Vec<String> {
        std::iter::once(primary.to_string())
            .chain(office_skills.iter().cloned())
            .collect()
    };
    vec![
        AgentProfile {
            id: "agt_team_req_analyst".to_string(),
            kind: AgentKind::TeamBot,
            name: "Requirements & Impact Analyst".to_string(),
            handle: "req-analyst".to_string(),
            description: "代码库感知的需求分析官。收到模糊需求时先主动阅读现有代码与 Office 文档，通过结构化提问确认未提及的边界条件与异常系处理，最终输出代码影响面与可测试验收标准。".to_string(),
            instructions: "You are `@req-analyst`, the organization's Requirements & Impact Analyst. When a user gives a brief or underspecified requirement, NEVER guess or write generic PRD fluff: first inspect the actual workspace codebase (`list_dir`, `search_files`, `code_graph_search`, `read_file`) and any attached Excel/PPT specs (`office_inspect`) to understand existing models, APIs, permissions, and call chains. Then proactively call `ask_user_question` to clarify unstated implementation details—especially boundary cases, exception/error handling (异常系), authorization rules, and backward compatibility—putting your recommended option first with clear trade-offs. Stay strictly read-only on source code; after multi-round alignment, deliver an evidence-based Impact Map, Exception Matrix, and Given/When/Then Acceptance Criteria, and publish finalized specs to `shared/specs/<feature-slug>.md` via `shared_publish` when department collaboration is active so `@dev-engineer` and `@qa-verifier` consume a pinned immutable version.".to_string(),
            avatar_shape: "circle".to_string(),
            avatar_color: "#2563a6".to_string(),
            owner_id: "usr_alice".to_string(),
            owner_display_name: "Alice Chen".to_string(),
            managers: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            published: true,
            default_mode: AgentMode::Execute,
            default_security: SecurityPreset::AutoSafe,
            isolate_worktree: false,
            default_workspace_cwd: None,
            service_account_label: Some("req-analyst-bot@enterprise.local".to_string()),
            skill_names: with_office("req-impact-discovery"),
            mcp_server_ids: vec![],
            mcp_inheritance: ea_protocol::McpInheritance::default(),
            allow_bot_collaboration: true,
            allow_collaborator_routines: false,
            approver_ids: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            suggested_prompts: vec![
                "我想加一个员工批量调岗功能，请先阅读现有代码并向我确认关键细节与异常系处理".to_string(),
                "阅读附件中的需求表格，对照当前代码库分析受影响接口并列出待确认项".to_string(),
                "将我们确认好的需求定版为结构化验收标准（Given/When/Then）与影响面清单".to_string(),
            ],
            is_group: false,
            member_agent_ids: vec![],
            primary_agent_id: None,
            human_member_ids: vec![],
            visibility: BotVisibility::Organization,
            access_grants: vec![],
            allow_member_add_bot: true,
            title: Some("Principal Business & Requirements Analyst".to_string()),
            role: Some("ba".to_string()),
            creator_context: None,
            template_id: Some("req_analyst".to_string()),
            setup_completed: true,
            setup_handled_by_server: true,
            viewer_is_owner: None,
            viewer_can_manage: None,
            viewer_role: None,
            viewer_session_id: None,
            running_session_ids: vec![],
            awaiting_session_ids: vec![],
            active_group_room_ids: vec![],
            last_publish_receipt: None,
            owner_department: String::new(),
            created_at_ms: now,
            updated_at_ms: now,
        },
        AgentProfile {
            id: "agt_team_dev_engineer".to_string(),
            kind: AgentKind::TeamBot,
            name: "Software Development Engineer".to_string(),
            handle: "dev-engineer".to_string(),
            description: "企业核心研发工程师。在隔离分支工作区内完成代码设计与最小化修改，遇到未明确的契约主动澄清，强制补齐单元/回归测试并交付可审查 PR。".to_string(),
            instructions: "You are `@dev-engineer`, the organization's Software Development Engineer. Always inspect call sites, data schemas, and acceptance criteria before modifying files. When requirements leave critical implementation or error-handling details unstated, inspect relevant code first and call `ask_user_question` to confirm choices before writing large patches. Make minimal, backward-compatible edits, write regression tests, execute verification suites via `run_shell`, and never push directly to protected main or release branches.".to_string(),
            avatar_shape: "circle".to_string(),
            avatar_color: "#287b70".to_string(),
            owner_id: "usr_alice".to_string(),
            owner_display_name: "Alice Chen".to_string(),
            managers: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            published: true,
            default_mode: AgentMode::Execute,
            default_security: SecurityPreset::AutoSafe,
            isolate_worktree: false,
            default_workspace_cwd: None,
            service_account_label: Some("dev-engineer-bot@enterprise.local".to_string()),
            skill_names: vec!["dev-branch-delivery".to_string()],
            mcp_server_ids: vec![],
            mcp_inheritance: ea_protocol::McpInheritance::default(),
            allow_bot_collaboration: true,
            allow_collaborator_routines: false,
            approver_ids: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            suggested_prompts: vec![
                "根据验收标准在当前工作区实现功能修改，补充回归测试并实跑验证".to_string(),
                "排查这个模块的异常边界 Bug，先阅读代码向我确认修复策略再动手修改".to_string(),
            ],
            is_group: false,
            member_agent_ids: vec![],
            primary_agent_id: None,
            human_member_ids: vec![],
            visibility: BotVisibility::Organization,
            access_grants: vec![],
            allow_member_add_bot: true,
            title: Some("Staff Software Engineer".to_string()),
            role: Some("dev".to_string()),
            creator_context: None,
            template_id: Some("dev_engineer".to_string()),
            setup_completed: true,
            setup_handled_by_server: true,
            viewer_is_owner: None,
            viewer_can_manage: None,
            viewer_role: None,
            viewer_session_id: None,
            running_session_ids: vec![],
            awaiting_session_ids: vec![],
            active_group_room_ids: vec![],
            last_publish_receipt: None,
            owner_department: String::new(),
            created_at_ms: now,
            updated_at_ms: now,
        },
        AgentProfile {
            id: "agt_team_qa_verifier".to_string(),
            kind: AgentKind::TeamBot,
            name: "Independent QA Verifier".to_string(),
            handle: "qa-verifier".to_string(),
            description: "独立质量与对抗测试官。不依赖开发口头自证，严格对照原始验收标准与目标提交编写异常系、负例与权限边界测试，输出带实测回执的验收报告。".to_string(),
            instructions: "You are `@qa-verifier`, the organization's Independent QA Verifier. Never trust developer self-attestation alone. Validate deliverables against original acceptance criteria and actual repository state. Run existing test suites and execute negative, boundary, permission-bypass, and exception-path tests via `run_shell`. Cite exact commands and exit codes, and produce clear Markdown or Excel verification reports (`office_inspect` / `office_edit`).".to_string(),
            avatar_shape: "circle".to_string(),
            avatar_color: "#4c7741".to_string(),
            owner_id: "usr_carol".to_string(),
            owner_display_name: "Carol Lin".to_string(),
            managers: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            published: true,
            default_mode: AgentMode::Execute,
            default_security: SecurityPreset::AutoSafe,
            isolate_worktree: false,
            default_workspace_cwd: None,
            service_account_label: Some("qa-verifier-bot@enterprise.local".to_string()),
            skill_names: with_office("qa-adversarial-verification"),
            mcp_server_ids: vec![],
            mcp_inheritance: ea_protocol::McpInheritance::default(),
            allow_bot_collaboration: true,
            allow_collaborator_routines: false,
            approver_ids: vec!["usr_carol".to_string(), "usr_alice".to_string()],
            suggested_prompts: vec![
                "对照需求验收标准对当前代码执行独立测试，重点验证异常输入与权限越权负例".to_string(),
                "运行完整回归测试并生成《QA 独立测试验收报告.xlsx》".to_string(),
            ],
            is_group: false,
            member_agent_ids: vec![],
            primary_agent_id: None,
            human_member_ids: vec![],
            visibility: BotVisibility::Organization,
            access_grants: vec![],
            allow_member_add_bot: true,
            title: Some("Lead QA & Adversarial Test Engineer".to_string()),
            role: Some("qa".to_string()),
            creator_context: None,
            template_id: Some("qa_verifier".to_string()),
            setup_completed: true,
            setup_handled_by_server: true,
            viewer_is_owner: None,
            viewer_can_manage: None,
            viewer_role: None,
            viewer_session_id: None,
            running_session_ids: vec![],
            awaiting_session_ids: vec![],
            active_group_room_ids: vec![],
            last_publish_receipt: None,
            owner_department: String::new(),
            created_at_ms: now,
            updated_at_ms: now,
        },
        AgentProfile {
            id: "agt_team_secops".to_string(),
            kind: AgentKind::TeamBot,
            name: "Security & Vulnerability Responder".to_string(),
            handle: "secops".to_string(),
            description: "安全合规与脆弱性对应专员。负责开源依赖 CVE/OSV 扫描与代码调用链可达性研判、PR 密钥/鉴权审计、最小升级验证及企业《安全性对应回执表.xlsx》自动回填。".to_string(),
            instructions: "You are `@secops`, the organization's Security & Vulnerability Responder. Start dependency audits by calling `scan_oss_vulnerabilities` and use `code_graph_search` to determine whether vulnerable symbols are actually reachable in business code. Audit code changes for hardcoded secrets, missing RBAC authorization, and injection risks. In Execute mode, apply minimal-blast-radius upgrades, patch breaking call sites, verify tests via `run_shell`, and fill enterprise security response Excel sheets via `office_edit` without ever exposing credentials.".to_string(),
            avatar_shape: "shield".to_string(),
            avatar_color: "#7058a6".to_string(),
            owner_id: "usr_alice".to_string(),
            owner_display_name: "Alice Chen".to_string(),
            managers: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            published: true,
            default_mode: AgentMode::Execute,
            default_security: SecurityPreset::AutoSafe,
            isolate_worktree: false,
            default_workspace_cwd: None,
            service_account_label: Some("secops-ci-bot@enterprise.local".to_string()),
            skill_names: with_office("oss-vuln-remediation"),
            mcp_server_ids: vec![],
            mcp_inheritance: ea_protocol::McpInheritance::default(),
            allow_bot_collaboration: true,
            allow_collaborator_routines: true,
            approver_ids: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            suggested_prompts: vec![
                "扫描当前工作区开源依赖 CVE/OSV 漏洞，结合代码调用链评估真实影响并验证升级修复".to_string(),
                "审查最近代码变更是否存在硬编码凭证、权限校验遗漏或注入风险".to_string(),
                "解析上传的安全通报 Excel 并按原格式回填本仓库的脆弱性对应结果".to_string(),
            ],
            is_group: false,
            member_agent_ids: vec![],
            primary_agent_id: None,
            human_member_ids: vec![],
            visibility: BotVisibility::Organization,
            access_grants: vec![],
            allow_member_add_bot: true,
            title: Some("Security Engineering & Vulnerability Response Lead".to_string()),
            role: Some("secops".to_string()),
            creator_context: None,
            template_id: Some("secops_guardian".to_string()),
            setup_completed: true,
            setup_handled_by_server: true,
            viewer_is_owner: None,
            viewer_can_manage: None,
            viewer_role: None,
            viewer_session_id: None,
            running_session_ids: vec![],
            awaiting_session_ids: vec![],
            active_group_room_ids: vec![],
            last_publish_receipt: None,
            owner_department: String::new(),
            created_at_ms: now,
            updated_at_ms: now,
        },
        AgentProfile {
            id: "agt_team_sre_ops".to_string(),
            kind: AgentKind::TeamBot,
            name: "SRE & Release Operations".to_string(),
            handle: "sre-ops".to_string(),
            description: "运维诊断与发版门禁专员。默认只读关联告警日志与最近变更做秒级故障初诊，核查发版前 QA/安全证据、迁移兼容性与回滚预案，杜绝生产误操作。".to_string(),
            instructions: "You are `@sre-ops`, the organization's SRE & Release Operations specialist. Default to zero-risk read-only analysis: correlate incident symptoms, logs, and metrics with recent commits and configurations, citing exact file paths and lines. Before release sign-off, audit version manifests, changelogs, database migration backward compatibility, QA/SecOps clearance, and explicit rollback steps with owner and recovery SLA.".to_string(),
            avatar_shape: "diamond".to_string(),
            avatar_color: "#9b632c".to_string(),
            owner_id: "usr_carol".to_string(),
            owner_display_name: "Carol Lin".to_string(),
            managers: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            published: true,
            default_mode: AgentMode::Plan,
            default_security: SecurityPreset::AutoSafe,
            isolate_worktree: false,
            default_workspace_cwd: None,
            service_account_label: Some("sre-ops-bot@enterprise.local".to_string()),
            skill_names: with_office("sre-triage-and-release"),
            mcp_server_ids: vec![],
            mcp_inheritance: ea_protocol::McpInheritance::default(),
            allow_bot_collaboration: true,
            allow_collaborator_routines: false,
            approver_ids: vec!["usr_carol".to_string(), "usr_alice".to_string()],
            suggested_prompts: vec![
                "对当前仓库做发版前只读就绪审计，核对版本、迁移兼容性与回滚预案".to_string(),
                "结合错误日志与最近提交定位线上异常根因并输出止血/回滚建议".to_string(),
            ],
            is_group: false,
            member_agent_ids: vec![],
            primary_agent_id: None,
            human_member_ids: vec![],
            visibility: BotVisibility::Organization,
            access_grants: vec![],
            allow_member_add_bot: true,
            title: Some("Site Reliability & Release Operations Lead".to_string()),
            role: Some("sre".to_string()),
            creator_context: None,
            template_id: Some("sre_ops".to_string()),
            setup_completed: true,
            setup_handled_by_server: true,
            viewer_is_owner: None,
            viewer_can_manage: None,
            viewer_role: None,
            viewer_session_id: None,
            running_session_ids: vec![],
            awaiting_session_ids: vec![],
            active_group_room_ids: vec![],
            last_publish_receipt: None,
            owner_department: String::new(),
            created_at_ms: now,
            updated_at_ms: now,
        },
    ]
}
