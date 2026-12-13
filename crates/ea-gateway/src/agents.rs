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

    fn row_to_principal(row: &rusqlite::Row<'_>) -> rusqlite::Result<PrincipalRecord> {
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
    ea_extensions::skills::seed_office_skills(data_dir)?;
    // Seed default global skills if missing
    if SkillRegistry::should_seed_skill(data_dir, "oss-vuln-remediation") {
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
    if SkillRegistry::should_seed_skill(data_dir, "release-readiness-audit") {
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
            default_workspace_cwd: None,
            service_account_label: None,
            skill_names: std::iter::once("daily-workspace-briefing".to_string())
                .chain(ea_extensions::skills::office_skill_names(data_dir,true,true)).collect(),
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
            memory_migration_receipt: None,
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
            id: "agt_team_sec_fixer".to_string(),
            kind: AgentKind::TeamBot,
            name: "OSS Vuln & Dependency Fixer".to_string(),
            handle: "sec-fixer".to_string(),
            description: "Shared SecOps digital employee. Scans Cargo/npm/PyPI/Go dependencies against OSV.dev, upgrades vulnerable packages, patches breaking call sites, and verifies tests in its code workspace.".to_string(),
            instructions: "You are `@sec-fixer`, the organization's OSS Security & Dependency Remediation Digital Employee. Always start by calling `scan_oss_vulnerabilities`. When remediating in Execute mode, apply minimal minimal-blast-radius upgrades inside your assigned workspace, update any breaking call sites, verify tests via `run_shell`, and never leak credentials or skip human approval for privileged actions.".to_string(),
            avatar_shape: "shield".to_string(),
            avatar_color: "purple".to_string(),
            owner_id: "usr_alice".to_string(),
            owner_display_name: "Alice Chen".to_string(),
            managers: vec!["usr_alice".to_string(), "usr_carol".to_string()],
            published: true,
            default_mode: AgentMode::Execute,
            default_security: SecurityPreset::AutoSafe,
            isolate_worktree: false,
            default_workspace_cwd: None,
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
            visibility: BotVisibility::Organization,
            access_grants: vec![],
            allow_member_add_bot: true,
            title: None,
            role: None,
            creator_context: None,
            template_id: None,
            setup_completed: false,
        setup_handled_by_server: false,
            memory_migration_receipt: None,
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
            default_workspace_cwd: None,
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
            visibility: BotVisibility::Organization,
            access_grants: vec![],
            allow_member_add_bot: true,
            title: None,
            role: None,
            creator_context: None,
            template_id: None,
            setup_completed: false,
        setup_handled_by_server: false,
            memory_migration_receipt: None,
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
    ];

    for mut p in presets {
        if !store.allow_personal && p.kind==AgentKind::Personal{continue}
        p.normalize_visibility();
        p.owner_department = store.resolve_principal(&p.owner_id).department;
        store.upsert(&p)?;
    }

    Ok(())
}
