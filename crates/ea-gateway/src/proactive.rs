//! Proactive Leader chat, per-recipient delivery outbox, privacy splitting, and reply-to-resume.

use std::path::Path;
use std::sync::{Arc, Weak};

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Json, Router, routing::{get, post}};
use ea_protocol::{
    AgentKind, MessageAuthor, NotificationPriority, Op, ProactiveMessageMeta, Submission,
    UserPushEvent, now_ms,
};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::GatewayState;
use crate::authz::signed;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecipientRule {
    Submitter {
        #[serde(default)]
        principal_id: Option<String>,
    },
    ProjectOwner {
        project_id: String,
        #[serde(default)]
        owner_principal_id: Option<String>,
    },
    ApprovedApprover {
        #[serde(default)]
        principal_id: Option<String>,
    },
    DepartmentOwner,
    AuthorizedWatcher {
        principal_id: String,
    },
    ProjectGroup {
        group_id: String,
        #[serde(default)]
        private_recipient_id: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProactiveItemInput {
    pub item_key: String,
    pub project_id: String,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub step_key: Option<String>,
    #[serde(default = "default_revision")]
    pub expected_revision: i64,
}

fn default_revision() -> i64 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DispatchProactiveRequest {
    pub event_key: String,
    #[serde(default)]
    pub department_id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub step_key: Option<String>,
    #[serde(default)]
    pub origin_agent_id: Option<String>,
    #[serde(default)]
    pub speaker_agent_id: Option<String>,
    pub recipient_rule: RecipientRule,
    #[serde(default = "default_revision")]
    pub expected_revision: i64,
    #[serde(default = "default_action_kind")]
    pub action_kind: String,
    #[serde(default)]
    pub reply_required: bool,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub confidential_detail: Option<String>,
    #[serde(default)]
    pub origin_session_id: Option<String>,
    #[serde(default)]
    pub expires_at_ms: Option<i64>,
    #[serde(default)]
    pub urgent: bool,
    #[serde(default)]
    pub dedup_tag: Option<String>,
    #[serde(default)]
    pub current_hour_utc_override: Option<u8>,
    #[serde(default)]
    pub items: Vec<ProactiveItemInput>,
}

fn default_action_kind() -> String {
    "proactive_action_required".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProactiveMessageItemRecord {
    pub item_key: String,
    pub project_id: String,
    pub run_id: Option<String>,
    pub step_key: Option<String>,
    pub expected_revision: i64,
    pub recipient_id: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProactiveMessageRecord {
    pub message_id: String,
    pub event_key: String,
    pub run_id: Option<String>,
    pub step_key: Option<String>,
    pub department_id: Option<String>,
    pub origin_agent_id: Option<String>,
    pub speaker_agent_id: String,
    pub recipient_id: String,
    pub target_session_id: Option<String>,
    pub expected_revision: i64,
    pub action_kind: String,
    pub reply_required: bool,
    pub title: String,
    pub body: String,
    pub delivery_state: String,
    pub reply_state: String,
    pub expires_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub items: Vec<ProactiveMessageItemRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProactiveItemAction {
    pub item_key: String,
    pub action: String,
    #[serde(default)]
    pub deferred_until_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProactiveResponseRequest {
    #[serde(default)]
    pub response_key: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub reply_text: String,
    #[serde(default)]
    pub expected_revision: Option<i64>,
    #[serde(default)]
    pub selected_item_keys: Vec<String>,
    #[serde(default)]
    pub item_actions: Vec<ProactiveItemAction>,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProactiveDeliveryPrefs {
    #[serde(default = "default_tz")]
    pub timezone: String,
    #[serde(default)]
    pub quiet_start_hour: Option<u8>,
    #[serde(default)]
    pub quiet_end_hour: Option<u8>,
    #[serde(default)]
    pub cooldown_secs: u64,
}

fn default_tz() -> String {
    "UTC".to_string()
}

pub struct ProactiveDeliveryService {
    conn: Mutex<Connection>,
    state: parking_lot::RwLock<Weak<GatewayState>>,
}

impl ProactiveDeliveryService {
    fn upgrade_state(&self) -> anyhow::Result<Arc<GatewayState>> {
        self.state
            .read()
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("gateway shutting down"))
    }

    pub fn open(db_path: &Path) -> anyhow::Result<Self> {
        let mut conn = xai_sqlite_journal::JournalMode::for_db_path(db_path).open(db_path)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(include_str!("proactive.sql"))?;
        for alter in [
            "ALTER TABLE proactive_channel_deliveries ADD COLUMN target_record_id TEXT",
            "ALTER TABLE proactive_channel_deliveries ADD COLUMN updated_at_ms INTEGER NOT NULL DEFAULT 0",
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
            state: parking_lot::RwLock::new(Weak::new()),
        })
    }

    pub fn attach(&self, weak: Weak<GatewayState>) {
        *self.state.write() = weak;
    }

    pub fn set_preferences(&self, principal_id: &str, prefs: &ProactiveDeliveryPrefs) -> anyhow::Result<()> {
        if let Some(h) = prefs.quiet_start_hour {
            anyhow::ensure!(h < 24, "quiet_start_hour must be 0..=23");
        }
        if let Some(h) = prefs.quiet_end_hour {
            anyhow::ensure!(h < 24, "quiet_end_hour must be 0..=23");
        }
        self.conn.lock().execute(
            "INSERT INTO proactive_delivery_prefs(principal_id, timezone, quiet_start_hour, quiet_end_hour, cooldown_secs, updated_at_ms)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(principal_id) DO UPDATE SET
               timezone=excluded.timezone,
               quiet_start_hour=excluded.quiet_start_hour,
               quiet_end_hour=excluded.quiet_end_hour,
               cooldown_secs=excluded.cooldown_secs,
               updated_at_ms=excluded.updated_at_ms",
            params![
                principal_id,
                prefs.timezone,
                prefs.quiet_start_hour.map(i64::from),
                prefs.quiet_end_hour.map(i64::from),
                prefs.cooldown_secs as i64,
                now_ms(),
            ],
        )?;
        Ok(())
    }

    pub fn get_preferences(&self, principal_id: &str) -> ProactiveDeliveryPrefs {
        self.conn
            .lock()
            .query_row(
                "SELECT timezone, quiet_start_hour, quiet_end_hour, cooldown_secs
                 FROM proactive_delivery_prefs WHERE principal_id=?1",
                [principal_id],
                |r| {
                    Ok(ProactiveDeliveryPrefs {
                        timezone: r.get(0)?,
                        quiet_start_hour: r.get::<_, Option<i64>>(1)?.map(|v| v as u8),
                        quiet_end_hour: r.get::<_, Option<i64>>(2)?.map(|v| v as u8),
                        cooldown_secs: r.get::<_, i64>(3)?.max(0) as u64,
                    })
                },
            )
            .ok()
            .unwrap_or_else(|| ProactiveDeliveryPrefs {
                timezone: "UTC".to_string(),
                quiet_start_hour: None,
                quiet_end_hour: None,
                cooldown_secs: 0,
            })
    }

    fn is_in_quiet_window(prefs: &ProactiveDeliveryPrefs, hour_utc_override: Option<u8>) -> bool {
        let (Some(start), Some(end)) = (prefs.quiet_start_hour, prefs.quiet_end_hour) else {
            return false;
        };
        let tz_offset: i32 = match prefs.timezone.trim() {
            "Asia/Shanghai" | "Asia/Singapore" | "UTC+8" | "+08:00" => 8,
            "Asia/Tokyo" | "UTC+9" | "+09:00" => 9,
            "America/Los_Angeles" | "UTC-8" | "-08:00" => -8,
            "America/New_York" | "UTC-5" | "-05:00" => -5,
            _ => 0,
        };
        let utc_hour = if let Some(h) = hour_utc_override {
            i32::from(h % 24)
        } else {
            let secs = (now_ms() / 1000).rem_euclid(86_400);
            (secs / 3600) as i32
        };
        let local_hour = (utc_hour + tz_offset).rem_euclid(24) as u8;
        if start <= end {
            local_hour >= start && local_hour < end
        } else {
            local_hour >= start || local_hour < end
        }
    }

    pub fn list_for_recipient(
        &self,
        principal_id: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<ProactiveMessageRecord>> {
        self.list_for_recipient_filtered(principal_id, limit, None, None)
    }

    pub fn list_for_recipient_filtered(
        &self,
        principal_id: &str,
        limit: usize,
        reply_state: Option<&str>,
        department_id: Option<&str>,
    ) -> anyhow::Result<Vec<ProactiveMessageRecord>> {
        let conn = self.conn.lock();
        let limit = i64::try_from(limit.clamp(1, 200)).unwrap_or(50);
        let reply_filter = reply_state.map(str::trim).filter(|s| !s.is_empty());
        let dept_filter = department_id.map(str::trim).filter(|s| !s.is_empty());
        let mut stmt = conn.prepare(
            "SELECT message_id, event_key, run_id, step_key, department_id, origin_agent_id,
                    speaker_agent_id, recipient_id, target_session_id, expected_revision,
                    action_kind, reply_required, title, body, delivery_state, reply_state,
                    expires_at_ms, created_at_ms, updated_at_ms
             FROM proactive_messages
             WHERE recipient_id=?1
               AND (?2 IS NULL OR reply_state=?2)
               AND (?3 IS NULL OR department_id=?3)
             ORDER BY created_at_ms DESC
             LIMIT ?4",
        )?;
        let rows = stmt
            .query_map(params![principal_id, reply_filter, dept_filter, limit], |r| {
                Ok(ProactiveMessageRecord {
                    message_id: r.get(0)?,
                    event_key: r.get(1)?,
                    run_id: r.get(2)?,
                    step_key: r.get(3)?,
                    department_id: r.get(4)?,
                    origin_agent_id: r.get(5)?,
                    speaker_agent_id: r.get(6)?,
                    recipient_id: r.get(7)?,
                    target_session_id: r.get(8)?,
                    expected_revision: r.get(9)?,
                    action_kind: r.get(10)?,
                    reply_required: r.get::<_, i64>(11)? != 0,
                    title: r.get(12)?,
                    body: r.get(13)?,
                    delivery_state: r.get(14)?,
                    reply_state: r.get(15)?,
                    expires_at_ms: r.get(16)?,
                    created_at_ms: r.get(17)?,
                    updated_at_ms: r.get(18)?,
                    items: Vec::new(),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        let mut out = Vec::with_capacity(rows.len());
        for mut msg in rows {
            msg.items = load_items(&conn, &msg.message_id)?;
            out.push(msg);
        }
        Ok(out)
    }

    pub fn get_message(&self, message_id: &str) -> anyhow::Result<Option<ProactiveMessageRecord>> {
        let conn = self.conn.lock();
        let row = conn
            .query_row(
                "SELECT message_id, event_key, run_id, step_key, department_id, origin_agent_id,
                        speaker_agent_id, recipient_id, target_session_id, expected_revision,
                        action_kind, reply_required, title, body, delivery_state, reply_state,
                        expires_at_ms, created_at_ms, updated_at_ms
                 FROM proactive_messages WHERE message_id=?1",
                [message_id],
                |r| {
                    Ok(ProactiveMessageRecord {
                        message_id: r.get(0)?,
                        event_key: r.get(1)?,
                        run_id: r.get(2)?,
                        step_key: r.get(3)?,
                        department_id: r.get(4)?,
                        origin_agent_id: r.get(5)?,
                        speaker_agent_id: r.get(6)?,
                        recipient_id: r.get(7)?,
                        target_session_id: r.get(8)?,
                        expected_revision: r.get(9)?,
                        action_kind: r.get(10)?,
                        reply_required: r.get::<_, i64>(11)? != 0,
                        title: r.get(12)?,
                        body: r.get(13)?,
                        delivery_state: r.get(14)?,
                        reply_state: r.get(15)?,
                        expires_at_ms: r.get(16)?,
                        created_at_ms: r.get(17)?,
                        updated_at_ms: r.get(18)?,
                        items: Vec::new(),
                    })
                },
            )
            .optional()?;
        let Some(mut msg) = row else {
            return Ok(None);
        };
        msg.items = load_items(&conn, &msg.message_id)?;
        Ok(Some(msg))
    }

    fn resolve_department_and_speaker(
        state: &GatewayState,
        req: &DispatchProactiveRequest,
    ) -> anyhow::Result<(String, String)> {
        let dept_id = if let Some(d) = req.department_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            d.to_string()
        } else if let Some(origin) = req.origin_agent_id.as_deref() {
            state
                .departments
                .department_of(origin)?
                .ok_or_else(|| anyhow::anyhow!("proactive event requires an active department"))?
        } else {
            anyhow::bail!("proactive event requires department_id");
        };
        let leader = state.departments.leader_of(&dept_id)?;
        let speaker = req
            .speaker_agent_id
            .as_deref()
            .filter(|id| {
                state
                    .departments
                    .department_of(id)
                    .ok()
                    .flatten()
                    .as_deref()
                    == Some(dept_id.as_str())
            })
            .map(ToString::to_string)
            .or(leader)
            .ok_or_else(|| anyhow::anyhow!("department `{dept_id}` has no active Leader or speaker"))?;
        Ok((dept_id, speaker))
    }

    fn resolve_recipient(
        state: &GatewayState,
        dept_id: &str,
        speaker_id: &str,
        req: &DispatchProactiveRequest,
    ) -> anyhow::Result<(String, bool, Option<String>)> {
        let dept_owner: String = state
            .departments
            .database()
            .query_row(
                "SELECT owner_principal_id FROM departments WHERE id=?1 AND status='active'",
                [dept_id],
                |r| r.get(0),
            )
            .map_err(|_| anyhow::anyhow!("department `{dept_id}` is not active"))?;
        let is_active_dept_member = |pid: &str| -> bool {
            state
                .departments
                .database()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM department_members WHERE department_id=?1 AND principal_id=?2 AND status='active')",
                    params![dept_id, pid],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap_or(false)
        };
        match &req.recipient_rule {
            RecipientRule::DepartmentOwner => Ok((dept_owner, false, None)),
            RecipientRule::Submitter { principal_id } => {
                let candidate = principal_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
                if let Some(pid) = candidate
                    && is_active_dept_member(pid)
                    && state.departments.active_member(dept_id, speaker_id, pid)
                {
                    return Ok((pid.to_string(), false, None));
                }
                Ok((dept_owner, true, None))
            }
            RecipientRule::ProjectOwner {
                owner_principal_id,
                ..
            } => {
                if let Some(pid) = owner_principal_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    && is_active_dept_member(pid)
                    && state.departments.active_member(dept_id, speaker_id, pid)
                {
                    return Ok((pid.to_string(), false, None));
                }
                Ok((dept_owner, true, None))
            }
            RecipientRule::ApprovedApprover { principal_id } => {
                let agent = state
                    .agent_store
                    .get(speaker_id)?
                    .ok_or_else(|| anyhow::anyhow!("speaker agent not found"))?;
                if let Some(pid) = principal_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    && is_active_dept_member(pid)
                    && (agent.approver_ids.iter().any(|a| a == pid) || pid == dept_owner)
                {
                    return Ok((pid.to_string(), false, None));
                }
                Ok((dept_owner, true, None))
            }
            RecipientRule::AuthorizedWatcher { principal_id } => {
                let pid = principal_id.trim();
                anyhow::ensure!(
                    !pid.is_empty()
                        && is_active_dept_member(pid)
                        && state.departments.active_member(dept_id, speaker_id, pid),
                    "recipient `{pid}` is not an authorized active member of department `{dept_id}`"
                );
                Ok((pid.to_string(), false, None))
            }
            RecipientRule::ProjectGroup {
                group_id,
                private_recipient_id,
            } => {
                let group = state
                    .agent_store
                    .get(group_id)?
                    .filter(|a| a.kind == AgentKind::Group)
                    .ok_or_else(|| anyhow::anyhow!("group `{group_id}` not found"))?;
                let private_pid = private_recipient_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && is_active_dept_member(s) && group.human_member_ids.iter().any(|h| h == s))
                    .map(ToString::to_string)
                    .unwrap_or(dept_owner);
                Ok((private_pid, false, Some(group.id)))
            }
        }
    }

    /// Atomically persists a proactive business event and delivers idempotent chat + notification outbox entries.
    pub async fn dispatch(&self, req: DispatchProactiveRequest) -> anyhow::Result<ProactiveMessageRecord> {
        let state = self.upgrade_state()?;
        let (dept_id, speaker_id) = Self::resolve_department_and_speaker(&state, &req)?;
        let (recipient_id, escalated_owner, group_id) =
            Self::resolve_recipient(&state, &dept_id, &speaker_id, &req)?;
        let speaker_profile = state
            .agent_store
            .get(&speaker_id)?
            .ok_or_else(|| anyhow::anyhow!("speaker agent `{speaker_id}` missing"))?;

        // Check existing event + recipient first for exact idempotency (and channel retry without re-execution).
        let existing = {
            let conn = self.conn.lock();
            conn.query_row(
                "SELECT message_id FROM proactive_messages WHERE event_key=?1 AND recipient_id=?2",
                params![req.event_key, recipient_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        };
        if let Some(msg_id) = existing {
            return self
                .get_message(&msg_id)?
                .ok_or_else(|| anyhow::anyhow!("proactive message vanished"));
        }

        // Re-verify recipient access immediately prior to session lookup/provisioning.
        anyhow::ensure!(
            state.departments.active_member(&dept_id, &speaker_id, &recipient_id),
            "recipient `{recipient_id}` failed pre-delivery permission check"
        );

        let prefs = self.get_preferences(&recipient_id);
        let in_quiet = !req.urgent && Self::is_in_quiet_window(&prefs, req.current_hour_utc_override);
        let in_cooldown = if !req.urgent && prefs.cooldown_secs > 0 {
            let cutoff = now_ms() - (prefs.cooldown_secs as i64) * 1000;
            let conn = self.conn.lock();
            let tag_match = req.dedup_tag.as_deref().unwrap_or(&req.title);
            conn.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM proactive_messages
                    WHERE recipient_id=?1 AND title=?2 AND reply_state='pending' AND created_at_ms >= ?3
                )",
                params![recipient_id, tag_match, cutoff],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
        } else {
            false
        };
        let suppress_push = in_quiet || in_cooldown;

        // If ProjectGroup + confidential_detail, sanitize group summary into an existing room session and
        // deliver confidential detail ONLY via private DM to the authorized recipient.
        if let Some(ref gid) = group_id
            && req.confidential_detail.as_deref().is_some_and(|d| !d.trim().is_empty())
        {
            let room_sessions: Vec<_> = state
                .session_store
                .list()
                .unwrap_or_default()
                .into_iter()
                .filter(|s| s.agent_id.as_deref() == Some(gid.as_str()))
                .collect();
            for room_meta in room_sessions {
                if let Some(handle) = state.ensure_session_loaded(&room_meta.session_id).await {
                    let _ = handle.deliver_proactive_assistant_message_with_meta(
                        &req.title,
                        &req.body,
                        Some(MessageAuthor::Agent {
                            agent_id: speaker_profile.id.clone(),
                            handle: speaker_profile.handle.clone(),
                            name: speaker_profile.name.clone(),
                        }),
                        None,
                        None,
                    );
                }
            }
        }

        // Resolve target private/origin session (creating a Leader DM automatically even if never chatted before).
        let mut target_session_id = req
            .origin_session_id
            .as_deref()
            .and_then(|sid| state.session_store.get(sid).ok().flatten())
            .filter(|meta| {
                let principal = state.agent_store.resolve_principal(&recipient_id);
                state.can_read_session(&principal, meta) && meta.agent_kind != Some(AgentKind::Group)
            })
            .map(|m| m.session_id)
            .or_else(|| crate::resolve_main_chat_session(&state, Some(&speaker_id), &recipient_id));

        if target_session_id.is_none() {
            let meta = state
                .create_session_for_agent_with_prefix(
                    Some(format!("{} · {}", speaker_profile.name, req.title)),
                    None,
                    None,
                    None,
                    None,
                    Some(speaker_profile.id.clone()),
                    Some(recipient_id.clone()),
                    None,
                    Some("sess_"),
                    None,
                )
                .await?;
            target_session_id = Some(meta.session_id);
        }

        let dm_body = if let Some(ref detail) = req.confidential_detail {
            if escalated_owner {
                format!("{}\n\n[Escalated to department owner due to missing project owner]\n{}", req.body, detail)
            } else {
                format!("{}\n\n{}", req.body, detail)
            }
        } else if escalated_owner {
            format!("{}\n\n[Escalated to department owner due to missing project owner]", req.body)
        } else {
            req.body.clone()
        };

        let message_id = format!("pmsg_{}", Uuid::new_v4().simple());
        let delivery_state = if suppress_push {
            "suppressed_quiet"
        } else {
            "delivered"
        };
        let item_keys: Vec<String> = req.items.iter().map(|i| i.item_key.clone()).collect();
        let now = now_ms();

        {
            let mut conn = self.conn.lock();
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "INSERT INTO proactive_messages(
                    message_id, event_key, run_id, step_key, department_id, origin_agent_id,
                    speaker_agent_id, recipient_id, target_session_id, expected_revision,
                    action_kind, reply_required, title, body, delivery_state, reply_state,
                    expires_at_ms, created_at_ms, updated_at_ms
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,'pending',?16,?17,?17)",
                params![
                    message_id,
                    req.event_key,
                    req.run_id,
                    req.step_key,
                    dept_id,
                    req.origin_agent_id,
                    speaker_id,
                    recipient_id,
                    target_session_id,
                    req.expected_revision,
                    req.action_kind,
                    if req.reply_required { 1i64 } else { 0i64 },
                    req.title,
                    dm_body,
                    delivery_state,
                    req.expires_at_ms,
                    now,
                ],
            )?;
            for item in &req.items {
                tx.execute(
                    "INSERT INTO proactive_message_items(
                        message_id, item_key, project_id, run_id, step_key, expected_revision, recipient_id, state
                     ) VALUES(?1,?2,?3,?4,?5,?6,?7,'pending')",
                    params![
                        message_id,
                        item.item_key,
                        item.project_id,
                        item.run_id,
                        item.step_key,
                        item.expected_revision,
                        recipient_id,
                    ],
                )?;
            }
            for ch in ["chat", "inbox"] {
                tx.execute(
                    "INSERT INTO proactive_channel_deliveries(
                        event_key, recipient_id, channel, message_id, state, target_record_id, attempts, last_error, delivered_at_ms, updated_at_ms
                     ) VALUES(?1,?2,?3,?4,'pending',NULL,1,NULL,NULL,?5)",
                    params![
                        req.event_key,
                        recipient_id,
                        ch,
                        message_id,
                        now,
                    ],
                )?;
            }
            tx.commit()?;
        }

        let proactive_meta = ProactiveMessageMeta {
            message_id: message_id.clone(),
            run_id: req.run_id.clone(),
            step_key: req.step_key.clone(),
            reply_required: req.reply_required,
            action_kind: req.action_kind.clone(),
            department_id: Some(dept_id.clone()),
            speaker_agent_id: Some(speaker_id.clone()),
            origin_agent_id: req.origin_agent_id.clone(),
            expires_at_ms: req.expires_at_ms,
            item_keys,
        };

        let mut chat_delivered = false;
        if let Some(ref target_sid) = target_session_id
            && let Some(handle) = state.ensure_session_loaded(target_sid).await
        {
            chat_delivered = handle
                .deliver_proactive_assistant_message_with_meta(
                    &req.title,
                    &dm_body,
                    Some(MessageAuthor::Agent {
                        agent_id: speaker_profile.id.clone(),
                        handle: speaker_profile.handle.clone(),
                        name: speaker_profile.name.clone(),
                    }),
                    None,
                    Some(proactive_meta),
                )
                .is_ok();
        }
        let delivered_at = now_ms();
        let _ = self.conn.lock().execute(
            "UPDATE proactive_channel_deliveries
             SET state=?1, target_record_id=?2, delivered_at_ms=?3, updated_at_ms=?4
             WHERE event_key=?5 AND recipient_id=?6 AND channel='chat'",
            params![
                if chat_delivered { "delivered" } else { "failed" },
                target_session_id,
                chat_delivered.then_some(delivered_at),
                delivered_at,
                req.event_key,
                recipient_id,
            ],
        );

        // Persist durable notification; suppress live WS push / OS interrupt if inside quiet window or cooldown.
        let priority = if req.urgent {
            NotificationPriority::Urgent
        } else if req.reply_required {
            NotificationPriority::Warning
        } else {
            NotificationPriority::Info
        };
        let summary_body = req.body.chars().take(240).collect::<String>();
        let mut inbox_record_id: Option<String> = None;
        let mut inbox_error: Option<String> = None;
        match state.notifications.insert_with_proactive(
            &recipient_id,
            &req.action_kind,
            priority,
            &req.title,
            &summary_body,
            Some(&speaker_profile.id),
            Some(&speaker_profile.name),
            target_session_id.as_deref(),
            None,
            None,
            Some(&message_id),
            req.run_id.as_deref(),
        ) {
            Ok(rec) => {
                inbox_record_id = Some(rec.id.clone());
                if !suppress_push {
                    let unread = state.notifications.count_unread(&recipient_id);
                    let _ = state.user_push_tx.send((
                        recipient_id.clone(),
                        UserPushEvent::NotificationCreated {
                            notification: rec,
                            unread_count: unread,
                        },
                    ));
                }
            }
            Err(err) => {
                inbox_error = Some(err.to_string());
            }
        }
        let inbox_done_at = now_ms();
        let inbox_state = if suppress_push {
            "suppressed"
        } else if inbox_record_id.is_some() {
            "delivered"
        } else {
            "failed"
        };
        let _ = self.conn.lock().execute(
            "UPDATE proactive_channel_deliveries
             SET state=?1, target_record_id=?2, last_error=?3, delivered_at_ms=?4, updated_at_ms=?5
             WHERE event_key=?6 AND recipient_id=?7 AND channel='inbox'",
            params![
                inbox_state,
                inbox_record_id,
                inbox_error,
                (inbox_state == "delivered").then_some(inbox_done_at),
                inbox_done_at,
                req.event_key,
                recipient_id,
            ],
        );

        state.notify_agent_state_changed(&speaker_profile.id, &["proactiveMessages", "sessions"]);

        self.get_message(&message_id)?
            .ok_or_else(|| anyhow::anyhow!("proactive message vanished after insert"))
    }

    pub async fn handle_response(
        &self,
        message_id: &str,
        responder_id: &str,
        req: ProactiveResponseRequest,
    ) -> Result<Value, (StatusCode, String)> {
        self.handle_response_async(message_id, responder_id, req).await
    }

    pub async fn handle_response_async(
        &self,
        message_id: &str,
        responder_id: &str,
        req: ProactiveResponseRequest,
    ) -> Result<Value, (StatusCode, String)> {
        let state = self
            .upgrade_state()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        if state.is_draining() {
            return Err((StatusCode::SERVICE_UNAVAILABLE, "daemon_draining".into()));
        }

        let msg = self
            .get_message(message_id)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or_else(|| (StatusCode::NOT_FOUND, "proactive message not found".into()))?;

        if msg.recipient_id != responder_id {
            return Err((
                StatusCode::FORBIDDEN,
                "proactive message does not belong to caller".into(),
            ));
        }

        if let Some(ref dept_id) = msg.department_id {
            let member_ok: bool = state
                .departments
                .database()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM department_members WHERE department_id=?1 AND principal_id=?2 AND status='active')",
                    params![dept_id, responder_id],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if !member_ok {
                return Err((
                    StatusCode::FORBIDDEN,
                    "caller is no longer an active member of this department".into(),
                ));
            }
        }

        let response_key = req
            .response_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|k| format!("{message_id}:{responder_id}:{k}"))
            .unwrap_or_else(|| format!("{message_id}:{responder_id}:{}", Uuid::new_v4().simple()));

        if let Some(existing_json) = self
            .conn
            .lock()
            .query_row(
                "SELECT outcome_json FROM proactive_responses WHERE response_key=?1",
                [&response_key],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            && let Ok(parsed) = serde_json::from_str::<Value>(&existing_json)
        {
            return Ok(parsed);
        }

        if let Some(exp) = msg.expires_at_ms
            && now_ms() > exp
        {
            let _ = self.conn.lock().execute(
                "UPDATE proactive_messages SET reply_state='expired', updated_at_ms=?1
                 WHERE message_id=?2 AND reply_state='pending'",
                params![now_ms(), message_id],
            );
            let latest = self.get_message(message_id).ok().flatten();
            return Ok(json!({
                "status": "expired",
                "message_id": message_id,
                "executed": false,
                "latest_state": latest,
            }));
        }

        if msg.reply_state != "pending" {
            return Ok(json!({
                "status": "already_handled",
                "message_id": message_id,
                "executed": false,
                "latest_state": msg,
            }));
        }

        if let Some(exp_rev) = req.expected_revision
            && exp_rev != msg.expected_revision
        {
            return Err((
                StatusCode::CONFLICT,
                format!(
                    "expected_revision mismatch: client sent {exp_rev}, current is {}",
                    msg.expected_revision
                ),
            ));
        }

        let lower_reply = req.reply_text.trim().to_ascii_lowercase();
        let requested_action = req
            .action
            .as_deref()
            .unwrap_or("reply")
            .trim()
            .to_ascii_lowercase();
        if msg.action_kind == "approval_required"
            && (requested_action == "approve"
                || req.reply_text.contains("同意")
                || lower_reply == "approve"
                || lower_reply.starts_with("approve ")
                || lower_reply == "ok"
                || lower_reply == "lgtm")
        {
            return Err((
                StatusCode::FORBIDDEN,
                "approval_channel_required: informal chat replies cannot bypass formal approvals"
                    .into(),
            ));
        }

        let active_leader = msg
            .department_id
            .as_deref()
            .and_then(|d| state.departments.leader_of(d).ok().flatten())
            .unwrap_or_else(|| msg.speaker_agent_id.clone());

        let outcome = if msg.items.len() > 1 {
            self.resolve_multi_item_actions(&state, &msg, responder_id, &active_leader, &req)
                .await?
        } else {
            self.resolve_single_reply(
                &state,
                &msg,
                responder_id,
                &active_leader,
                &requested_action,
                &req,
                &response_key,
            )
            .await?
        };

        let outcome_state = outcome["status"].as_str().unwrap_or("handled").to_string();
        if outcome_state == "handled" {
            let now = now_ms();
            let conn = self.conn.lock();
            let _ = conn.execute(
                "UPDATE proactive_messages
                 SET reply_state='handled', expected_revision=expected_revision+1, updated_at_ms=?1
                 WHERE message_id=?2",
                params![now, message_id],
            );
            let _ = conn.execute(
                "INSERT OR IGNORE INTO proactive_responses(
                    response_key, message_id, responder_id, action, reply_text,
                    selected_item_keys_json, outcome_state, outcome_json, created_at_ms
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    response_key,
                    message_id,
                    responder_id,
                    requested_action,
                    req.reply_text,
                    serde_json::to_string(&req.selected_item_keys).unwrap_or_else(|_| "[]".into()),
                    outcome_state,
                    outcome.to_string(),
                    now,
                ],
            );
            state.notify_agent_state_changed(&active_leader, &["proactiveMessages", "tasks"]);
        }
        Ok(outcome)
    }

    async fn resolve_multi_item_actions(
        &self,
        state: &Arc<GatewayState>,
        msg: &ProactiveMessageRecord,
        responder_id: &str,
        active_leader: &str,
        req: &ProactiveResponseRequest,
    ) -> Result<Value, (StatusCode, String)> {
        let mut resolved_actions: Vec<ProactiveItemAction> = req.item_actions.clone();
        if resolved_actions.is_empty() && !req.reply_text.trim().is_empty() {
            for clause in req.reply_text.split(&[',', '，', ';', '；', '\n'][..]) {
                let lc = clause.trim().to_ascii_lowercase();
                if lc.is_empty() {
                    continue;
                }
                for item in &msg.items {
                    if lc.contains(&item.item_key.to_ascii_lowercase())
                        || lc.contains(&item.project_id.to_ascii_lowercase())
                    {
                        let act = if lc.contains("qa") || lc.contains("验收") {
                            "qa"
                        } else if lc.contains("defer") || lc.contains("推迟") || lc.contains("延期") {
                            "defer"
                        } else {
                            continue;
                        };
                        if !resolved_actions.iter().any(|a| a.item_key == item.item_key) {
                            resolved_actions.push(ProactiveItemAction {
                                item_key: item.item_key.clone(),
                                action: act.to_string(),
                                deferred_until_ms: (act == "defer")
                                    .then(|| now_ms() + 7 * 24 * 3600 * 1000),
                            });
                        }
                    }
                }
            }
        }

        if resolved_actions.len() < msg.items.len() {
            return Ok(json!({
                "status": "clarification_required",
                "message_id": msg.message_id,
                "executed": false,
                "reason": "Multi-item proactive updates require explicit selection per item",
                "items": msg.items,
            }));
        }

        let mut results = Vec::new();
        for item_act in &resolved_actions {
            let Some(item) = msg.items.iter().find(|i| i.item_key == item_act.item_key) else {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("unknown item_key `{}`", item_act.item_key),
                ));
            };
            match item_act.action.as_str() {
                "qa" => {
                    let dept_id = msg.department_id.as_deref().unwrap_or("");
                    let qa_bot = crate::dispatch::resolve_independent_qa_job(
                        state,
                        dept_id,
                        msg.origin_agent_id.as_deref().unwrap_or(""),
                    )
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
                    .ok_or_else(|| {
                        (
                            StatusCode::CONFLICT,
                            "independent_qa_required: no distinct active QA job available".into(),
                        )
                    })?;
                    let qa_meta = state
                        .create_session_for_agent_with_prefix(
                            Some(format!("QA Verification · {}", item.project_id)),
                            None,
                            None,
                            None,
                            None,
                            Some(qa_bot.id.clone()),
                            Some(responder_id.to_string()),
                            None,
                            Some("qa_"),
                            None,
                        )
                        .await
                        .map_err(|e| (StatusCode::CONFLICT, format!("qa_session_failed: {e}")))?;
                    let qa_handle = state
                        .ensure_session_loaded(&qa_meta.session_id)
                        .await
                        .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "qa_session_unavailable".into()))?;
                    let principal = state.agent_store.resolve_principal(responder_id);
                    let qa_prompt = format!(
                        "Independent QA verification for item `{}` on project `{}` (source run: {}).",
                        item.item_key,
                        item.project_id,
                        item.run_id.as_deref().unwrap_or(msg.run_id.as_deref().unwrap_or("none")),
                    );
                    let qa_client_turn_id = format!(
                        "qa_{}_{}",
                        msg.message_id,
                        blake3::hash(item.item_key.as_bytes()).to_hex()
                    );
                    let qa_sub = Submission {
                        id: format!("pr_qa_{}", Uuid::new_v4().simple()),
                        session_id: qa_meta.session_id.clone(),
                        op: Op::UserTurn {
                            prompt: qa_prompt,
                            author: Some(MessageAuthor::from_principal(&principal)),
                            mentioned_agent_ids: Vec::new(),
                            reply_to_seq: None,
                            attachments: Vec::new(),
                            client_turn_id: Some(qa_client_turn_id),
                            display_text: None,
                            initiator: Some("proactive_qa".into()),
                            delivery_mode: None,
                            in_reply_to_message_id: None,
                            client_stream_id: None,
                            client_seq: None,
                            pending_attachments: Vec::new(),
                        },
                    };
                    let (_qid, qa_run_id) = state
                        .team_bot_queues
                        .submit_with_run(state, &qa_bot, &qa_handle, &principal, qa_sub, None)
                        .map_err(|e| (StatusCode::CONFLICT, format!("qa_enqueue_failed: {e}")))?;
                    let created_task = state.tasks.create(
                        &qa_bot.id,
                        responder_id,
                        msg.target_session_id.as_deref(),
                        &qa_meta.session_id,
                        None,
                        Some(&format!("Proactive follow-up for {}", item.item_key)),
                        &format!("QA Verification · {}", item.project_id),
                    );
                    let _ = self.conn.lock().execute(
                        "UPDATE proactive_message_items SET state='qa_dispatched', run_id=?3 WHERE message_id=?1 AND item_key=?2",
                        params![msg.message_id, item.item_key, qa_run_id],
                    );
                    results.push(json!({
                        "item_key": item.item_key,
                        "project_id": item.project_id,
                        "action": "qa",
                        "qa_agent_id": qa_bot.id,
                        "qa_session_id": qa_meta.session_id,
                        "qa_run_id": qa_run_id,
                        "task_id": created_task.ok().map(|t| t.task_id),
                    }));
                }
                "defer" => {
                    let until = item_act
                        .deferred_until_ms
                        .unwrap_or_else(|| now_ms() + 7 * 24 * 3600 * 1000);
                    let _ = self.conn.lock().execute(
                        "UPDATE proactive_message_items SET state='deferred' WHERE message_id=?1 AND item_key=?2",
                        params![msg.message_id, item.item_key],
                    );
                    if let Some(dept_id) = msg.department_id.as_deref() {
                        let _ = state.workflows.upsert_maintenance_item(
                            dept_id,
                            &item.project_id,
                            &item.item_key,
                            &item.project_id,
                            "deferred",
                            Some(responder_id),
                            None,
                            Some(until),
                        );
                    }
                    results.push(json!({
                        "item_key": item.item_key,
                        "project_id": item.project_id,
                        "action": "defer",
                        "deferred_until_ms": until,
                    }));
                }
                other => {
                    return Err((
                        StatusCode::BAD_REQUEST,
                        format!("unsupported item action `{other}`"),
                    ));
                }
            }
        }

        Ok(json!({
            "status": "handled",
            "message_id": msg.message_id,
            "executed": true,
            "historical_speaker_agent_id": msg.speaker_agent_id,
            "routed_leader_agent_id": active_leader,
            "item_results": results,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_single_reply(
        &self,
        state: &Arc<GatewayState>,
        msg: &ProactiveMessageRecord,
        responder_id: &str,
        active_leader: &str,
        action: &str,
        req: &ProactiveResponseRequest,
        response_key: &str,
    ) -> Result<Value, (StatusCode, String)> {
        let leader_profile = state
            .agent_store
            .get(active_leader)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
            .ok_or_else(|| (StatusCode::CONFLICT, format!("leader agent `{active_leader}` unavailable")))?;
        let principal = state.agent_store.resolve_principal(responder_id);
        if !leader_profile.is_visible_to_principal(&principal) {
            return Err((StatusCode::FORBIDDEN, "caller cannot access active department leader".into()));
        }

        let candidate_sid = if let Some(explicit_sid) = req.session_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            state
                .session_store
                .get(explicit_sid)
                .ok()
                .flatten()
                .filter(|m| m.agent_id.as_deref() == Some(active_leader) && state.can_read_session(&principal, m))
                .map(|m| m.session_id)
        } else if active_leader != msg.speaker_agent_id {
            crate::resolve_main_chat_session(state, Some(active_leader), responder_id)
        } else {
            msg.target_session_id
                .clone()
                .or_else(|| crate::resolve_main_chat_session(state, Some(active_leader), responder_id))
        };

        let target_sid = match candidate_sid {
            Some(sid) => sid,
            None => {
                let meta = state
                    .create_session_for_agent_with_prefix(
                        Some(format!("{} · {}", leader_profile.name, msg.title)),
                        None,
                        None,
                        None,
                        None,
                        Some(leader_profile.id.clone()),
                        Some(responder_id.to_string()),
                        None,
                        None,
                        None,
                    )
                    .await
                    .map_err(|e| (StatusCode::CONFLICT, format!("proactive_session_unavailable: {e}")))?;
                meta.session_id
            }
        };

        let handle = state
            .ensure_session_loaded(&target_sid)
            .await
            .ok_or_else(|| (StatusCode::SERVICE_UNAVAILABLE, "proactive_session_load_failed".into()))?;
        let sub = Submission {
            id: format!("pr_res_{}", Uuid::new_v4().simple()),
            session_id: target_sid.clone(),
            op: Op::UserTurn {
                prompt: if req.reply_text.trim().is_empty() {
                    format!("[proactive_response:{action}] {}", msg.title)
                } else {
                    req.reply_text.clone()
                },
                author: Some(MessageAuthor::from_principal(&principal)),
                mentioned_agent_ids: Vec::new(),
                reply_to_seq: None,
                attachments: Vec::new(),
                client_turn_id: Some(req.response_key.clone().unwrap_or_else(|| response_key.to_string())),
                display_text: None,
                initiator: Some("proactive_reply".into()),
                delivery_mode: None,
                in_reply_to_message_id: None,
                client_stream_id: None,
                client_seq: None,
                pending_attachments: Vec::new(),
            },
        };
        let (_queue_id, continuation_run_id) = state
            .team_bot_queues
            .submit_with_run(state, &leader_profile, &handle, &principal, sub, None)
            .map_err(|e| (StatusCode::CONFLICT, format!("proactive_enqueue_failed: {e}")))?;

        Ok(json!({
            "status": "handled",
            "message_id": msg.message_id,
            "executed": true,
            "run_id": msg.run_id,
            "continuation_run_id": continuation_run_id,
            "target_session_id": target_sid,
            "step_key": msg.step_key,
            "historical_speaker_agent_id": msg.speaker_agent_id,
            "routed_leader_agent_id": active_leader,
            "action": action,
        }))
    }
}

fn load_items(conn: &Connection, message_id: &str) -> anyhow::Result<Vec<ProactiveMessageItemRecord>> {
    let mut stmt = conn.prepare(
        "SELECT item_key, project_id, run_id, step_key, expected_revision, recipient_id, state
         FROM proactive_message_items WHERE message_id=?1 ORDER BY item_key",
    )?;
    let items = stmt
        .query_map([message_id], |r| {
            Ok(ProactiveMessageItemRecord {
                item_key: r.get(0)?,
                project_id: r.get(1)?,
                run_id: r.get(2)?,
                step_key: r.get(3)?,
                expected_revision: r.get(4)?,
                recipient_id: r.get(5)?,
                state: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(items)
}

#[derive(Deserialize)]
struct ListQuery {
    limit: Option<usize>,
    reply_state: Option<String>,
    department_id: Option<String>,
}

async fn list_proactive_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> Result<Json<Vec<ProactiveMessageRecord>>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    state
        .proactive
        .list_for_recipient_filtered(
            &caller.id,
            q.limit.unwrap_or(50),
            q.reply_state.as_deref(),
            q.department_id.as_deref(),
        )
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn dispatch_proactive_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(department_id): AxumPath<String>,
    Json(mut req): Json<DispatchProactiveRequest>,
) -> Result<Json<ProactiveMessageRecord>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    if !state.departments.is_department_admin(&department_id, &caller) {
        return Err((
            StatusCode::FORBIDDEN,
            "department admin privileges required".into(),
        ));
    }
    req.department_id = Some(department_id);
    state
        .proactive
        .dispatch(req)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))
}

async fn respond_proactive_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(message_id): AxumPath<String>,
    Json(req): Json<ProactiveResponseRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    let out = state
        .proactive
        .handle_response(&message_id, &caller.id, req)
        .await?;
    Ok(Json(out))
}

async fn get_proactive_prefs_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<ProactiveDeliveryPrefs>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    Ok(Json(state.proactive.get_preferences(&caller.id)))
}

async fn update_proactive_prefs_handler(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(prefs): Json<ProactiveDeliveryPrefs>,
) -> Result<Json<ProactiveDeliveryPrefs>, (StatusCode, String)> {
    let caller = signed(&state, &headers)?;
    state
        .proactive
        .set_preferences(&caller.id, &prefs)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(prefs))
}

pub fn routes() -> Router<Arc<GatewayState>> {
    Router::new()
        .route("/api/proactive-messages", get(list_proactive_handler))
        .route(
            "/api/proactive-messages/preferences",
            get(get_proactive_prefs_handler).put(update_proactive_prefs_handler),
        )
        .route(
            "/api/departments/{id}/proactive-messages",
            post(dispatch_proactive_handler),
        )
        .route(
            "/api/proactive-messages/{id}/responses",
            post(respond_proactive_handler),
        )
}

/// Rotate only within the department job that the administrator bound.
pub(crate) fn configure_duty(
    tx: &Connection,
    b: &crate::workflow_host::RoutineBindingRecord,
) -> anyhow::Result<()> {
    let ids = &b.rotation_agent_ids;
    if ids.is_empty() {
        tx.execute(
            "DELETE FROM department_routines WHERE routine_id=?",
            [&b.routine_id],
        )?;
        return Ok(());
    }
    let job: String = tx.query_row(
        "SELECT job_code FROM department_bots WHERE department_id=? AND agent_id=?",
        params![b.department_id, b.agent_id],
        |r| r.get(0),
    )?;
    let mut unique = std::collections::HashSet::new();
    for id in ids {
        anyhow::ensure!(unique.insert(id) && tx.prepare("SELECT 1 FROM department_bots WHERE department_id=? AND agent_id=? AND job_code=?")?
        .exists(params![b.department_id,id,job])?,"invalid_duty_roster");
    }
    tx.execute("INSERT INTO department_routines(routine_id,rotation_agent_ids,job_code) VALUES(?,?,?)
        ON CONFLICT(routine_id) DO UPDATE SET rotation_agent_ids=excluded.rotation_agent_ids, job_code=excluded.job_code",
        params![b.routine_id,json!(ids).to_string(),job])?;
    Ok(())
}

/// Only the transaction that wins the schedule key can advance the index.
pub(crate) fn assign_duty(tx: &Connection, routine: &str, key: &str) -> anyhow::Result<()> {
    let Some((dept, job, roster, index)) = tx
        .query_row(
            "SELECT department_id,job_code,rotation_agent_ids,fire_index FROM department_routines
        JOIN routine_bindings USING(routine_id) WHERE routine_id=?",
            [routine],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, usize>(3)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(());
    };
    let ids: Vec<String> = serde_json::from_str(&roster)?;
    anyhow::ensure!(!tx.prepare("SELECT 1 FROM collab_operations o JOIN collab_work_items w USING(work_id)
        JOIN collab_work_items top ON top.root_id=w.root_id JOIN collab_work_sources s ON s.work_id=top.work_id
        WHERE s.source_kind='routine' AND s.source_key=json_array(?,?) AND o.state IN ('reserved','in_flight','unknown')")?
        .exists(params![routine,key])?,"unconfirmed_routine_effect");
    for offset in 0..ids.len() {
        let id = &ids[(index + offset) % ids.len()];
        if tx.prepare("SELECT 1 FROM department_bots b JOIN agents a ON a.id=b.agent_id JOIN departments d ON d.id=b.department_id
            WHERE b.agent_id=? AND b.department_id=? AND b.job_code=? AND b.status='active' AND d.status='active'
            AND json_extract(a.profile_json,'$.published') AND json_extract(a.profile_json,'$.allow_bot_collaboration')")?.exists(params![id,dept,job])?{
            tx.execute("INSERT INTO routine_duty VALUES(?,?,?,?,?,?)",params![routine,key,dept,job,index,id])?;
            tx.execute("UPDATE department_routines SET fire_index=fire_index+1 WHERE routine_id=?",[routine])?;
            return Ok(())
        }
    }
    anyhow::bail!("no_active_duty_specialist")
}
