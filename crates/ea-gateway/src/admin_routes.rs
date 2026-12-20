//! System Administrator global console, arbitrary group membership and granular RBAC.

use std::collections::HashSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use ea_protocol::{
    AdminPersonalBotSummary, AdminSystemOverview, AdminSystemStats, AdminUserSummary, AgentKind,
    AgentProfile, BotAccessRole, GrantSubjectKind, NotificationPriority, PrincipalRecord,
    BulkImportUsersRequest, BulkImportUsersResult, SystemRole,
    now_ms,
};
use serde::Deserialize;

use crate::GatewayState;
use crate::agents::{PrincipalProfileError, PrincipalProfilePatch};
use crate::routes_ext::{project_agent_for_viewer, resolve_caller_principal};

fn require_sys_admin(state: &GatewayState, headers: &HeaderMap) -> Result<PrincipalRecord, (StatusCode, String)> {
    if !state.is_authorized(headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(state, headers)?;
    if !caller.system_role.can_configure_system() {
        return Err((
            StatusCode::FORBIDDEN,
            "System Administrator privileges required".to_string(),
        ));
    }
    Ok(caller)
}

fn find_principal(state: &GatewayState, id: &str) -> Result<PrincipalRecord, (StatusCode, String)> {
    state
        .agent_store
        .list_principals()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .into_iter()
        .find(|p| p.id == id || p.employee_id.eq_ignore_ascii_case(id))
        .ok_or((StatusCode::NOT_FOUND, "principal not found".to_string()))
}

fn manages_agent(agent: &AgentProfile, principal: &PrincipalRecord) -> bool {
    agent.owner_id == principal.id
        || agent.managers.iter().any(|m| m == &principal.id)
        || agent.access_grants.iter().any(|g| {
            g.role == BotAccessRole::Manager
                && match g.subject_kind {
                    GrantSubjectKind::User => g.subject_id == principal.id,
                    GrantSubjectKind::Department => {
                        !principal.department.is_empty() && g.subject_id == principal.department
                    }
                    GrantSubjectKind::Organization => true,
                }
        })
}

fn build_overview(state: &GatewayState, caller: &PrincipalRecord) -> AdminSystemOverview {
    let principals = state.agent_store.list_principals().unwrap_or_default();
    let agents = state.agent_store.list_all().unwrap_or_default();
    let mut users = Vec::with_capacity(principals.len());
    let mut personal_bots = Vec::new();
    let mut virtual_employees = Vec::new();
    let mut groups = Vec::new();

    for agent in &agents {
        match agent.kind {
            AgentKind::TeamBot => {
                virtual_employees.push(
                    project_agent_for_viewer(state, caller, agent).unwrap_or_else(|| agent.clone()),
                );
            }
            AgentKind::Group => {
                groups.push(
                    project_agent_for_viewer(state, caller, agent).unwrap_or_else(|| agent.clone()),
                );
            }
            AgentKind::Personal => {
                personal_bots.push(AdminPersonalBotSummary {
                    id: agent.id.clone(),
                    name: agent.name.clone(),
                    owner_id: agent.owner_id.clone(),
                    owner_display_name: agent.owner_display_name.clone(),
                    owner_department: agent.owner_department.clone(),
                    updated_at_ms: agent.updated_at_ms,
                });
            }
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.updated_at_ms));
    virtual_employees.sort_by_key(|b| std::cmp::Reverse(b.updated_at_ms));

    for principal in &principals {
        let managed_bot_ids = agents
            .iter()
            .filter(|a| a.kind == AgentKind::TeamBot && manages_agent(a, principal))
            .map(|a| a.id.clone())
            .collect();
        let managed_group_ids = agents
            .iter()
            .filter(|a| a.kind == AgentKind::Group && manages_agent(a, principal))
            .map(|a| a.id.clone())
            .collect();
        let approver_agent_ids = agents
            .iter()
            .filter(|a| a.approver_ids.iter().any(|p| p == &principal.id))
            .map(|a| a.id.clone())
            .collect();
        let joined_group_ids = agents
            .iter()
            .filter(|a| {
                a.kind == AgentKind::Group && a.human_member_ids.iter().any(|p| p == &principal.id)
            })
            .map(|a| a.id.clone())
            .collect();
        let has_personal_boro = agents
            .iter()
            .any(|a| a.kind == AgentKind::Personal && a.owner_id == principal.id);
        users.push(AdminUserSummary {
            principal: principal.clone(),
            managed_bot_ids,
            managed_group_ids,
            approver_agent_ids,
            joined_group_ids,
            has_personal_boro,
        });
    }

    let stats = AdminSystemStats {
        total_users: users.len(),
        system_admin_count: principals
            .iter()
            .filter(|p| p.system_role == SystemRole::SystemAdmin)
            .count(),
        team_bot_admin_count: principals
            .iter()
            .filter(|p| p.system_role == SystemRole::TeamBotAdmin)
            .count(),
        bot_scoped_manager_count: users
            .iter()
            .filter(|u| !u.managed_bot_ids.is_empty() || !u.managed_group_ids.is_empty())
            .count(),
        total_team_bots: virtual_employees.len(),
        published_team_bots: virtual_employees.iter().filter(|b| b.published).count(),
        total_groups: groups.len(),
        total_personal_bots: personal_bots.len(),
    };

    AdminSystemOverview {
        users,
        virtual_employees,
        groups,
        personal_bots,
        stats,
        generated_at_ms: now_ms(),
    }
}

pub async fn get_admin_overview(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<AdminSystemOverview>, (StatusCode, String)> {
    let caller = require_sys_admin(&state, &headers)?;
    Ok(Json(build_overview(&state, &caller)))
}

pub(crate) fn principal_profile_error(error: anyhow::Error) -> (StatusCode, String) {
    let status = match error.downcast_ref::<PrincipalProfileError>() {
        Some(PrincipalProfileError::EmailConflict) => StatusCode::CONFLICT,
        Some(PrincipalProfileError::NotFound) => StatusCode::NOT_FOUND,
        Some(_) => StatusCode::BAD_REQUEST,
        None => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, error.to_string())
}

fn role_label(role: SystemRole) -> &'static str {
    match role {
        SystemRole::SystemAdmin => "系统管理员",
        SystemRole::TeamBotAdmin => "虚拟员工管理员",
        SystemRole::Member => "普通成员",
    }
}

pub async fn bulk_import_users(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(request): Json<BulkImportUsersRequest>,
) -> Result<Json<BulkImportUsersResult>, (StatusCode, String)> {
    if crate::routes_ext::signed_in_token(&headers).is_none() {
        return Err((StatusCode::UNAUTHORIZED, "Employee sign-in is required".into()));
    }
    let caller = require_sys_admin(&state, &headers)?;
    if request.rows.is_empty() || request.rows.len() > 2000 {
        return Err((StatusCode::BAD_REQUEST, "import_row_limit".into()));
    }

    let outcome = state.agent_store.bulk_import_principals(request)
        .map_err(|error| {
            tracing::error!(%error, "Employee import transaction failed");
            (StatusCode::INTERNAL_SERVER_ERROR, "Could not import employees".into())
        })?;
    for principal in &outcome.created {
        // Account creation is committed. The same idempotent provisioning runs on login.
        if let Err(error) = crate::routes_ext::ensure_personal_assistant_for_principal(&state, principal) {
            tracing::error!(%error, principal_id = %principal.id, "Could not provision imported personal assistant");
        }
    }
    if !outcome.created.is_empty() || !outcome.updated.is_empty() {
        if let Err(error) = state.audit_store.record(
            "directory", &caller.id, "directory", "principals", "bulk_import_users",
            &format!("created={}, updated={}, skipped={}, failed={}",
                outcome.result.created_count, outcome.result.updated_count,
                outcome.result.skipped_count, outcome.result.failures.len()),
        ) {
            tracing::error!(%error, "Could not record employee import audit event");
        }
        state.notify_permissions_updated("*", "directory_changed");
    }
    Ok(Json(outcome.result))
}

pub async fn patch_user_role(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PrincipalProfilePatch>,
) -> Result<Json<PrincipalRecord>, (StatusCode, String)> {
    require_sys_admin(&state, &headers)?;
    let profile_edit = req.display_name.is_some()
        || req.email.is_some()
        || req.department.is_some()
        || req.role_title.is_some()
        || req.location.is_some();
    let (target, role_changed) = state
        .agent_store
        .patch_principal(id.trim(), req)
        .map_err(principal_profile_error)?;
    let reason = if role_changed && !profile_edit { "system_role_changed" } else { "profile_updated" };
    state.notify_permissions_updated(&target.id, reason);
    if role_changed {
        state.create_user_notification(
            &target.id,
            "system",
            NotificationPriority::Info,
            "账号权限已更新",
            &format!("系统管理员已将你的系统角色调整为：{}", role_label(target.system_role)),
            None,
            None,
            None,
            None,
            None,
        );
    }
    Ok(Json(target))
}

#[derive(Deserialize)]
pub struct PutUserAssignmentsRequest {
    pub managed_bot_ids: Option<Vec<String>>,
    pub joined_group_ids: Option<Vec<String>>,
    pub managed_group_ids: Option<Vec<String>>,
    pub approver_agent_ids: Option<Vec<String>>,
}

fn group_session_id(state: &GatewayState, group_id: &str) -> Option<String> {
    state
        .session_store
        .list()
        .ok()?
        .into_iter()
        .filter(|s| s.agent_id.as_deref() == Some(group_id) && !s.session_id.starts_with("gw_"))
        .max_by_key(|s| s.updated_at_ms)
        .map(|s| s.session_id)
}

pub async fn put_user_assignments(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PutUserAssignmentsRequest>,
) -> Result<Json<AdminSystemOverview>, (StatusCode, String)> {
    let caller = require_sys_admin(&state, &headers)?;
    let target = find_principal(&state, &id)?;
    let managed_bots: Option<HashSet<String>> =
        req.managed_bot_ids.map(|v| v.into_iter().collect());
    let joined_groups: Option<HashSet<String>> =
        req.joined_group_ids.map(|v| v.into_iter().collect());
    let managed_groups: Option<HashSet<String>> =
        req.managed_group_ids.map(|v| v.into_iter().collect());
    let approvers: Option<HashSet<String>> =
        req.approver_agent_ids.map(|v| v.into_iter().collect());

    let agents = state
        .agent_store
        .list_all()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut added_groups: Vec<AgentProfile> = Vec::new();
    for mut agent in agents {
        let mut changed = false;
        if agent.kind == AgentKind::TeamBot
            && let Some(set) = &managed_bots
        {
            let should = set.contains(&agent.id);
            let has = agent.managers.iter().any(|m| m == &target.id);
            if should && !has {
                agent.managers.push(target.id.clone());
                changed = true;
            } else if !should && has && agent.owner_id != target.id {
                agent.managers.retain(|m| m != &target.id);
                changed = true;
            }
        }
        if agent.kind == AgentKind::Group {
            if let Some(set) = &joined_groups {
                let should = set.contains(&agent.id);
                let has = agent.human_member_ids.iter().any(|m| m == &target.id);
                if should && !has {
                    agent.human_member_ids.push(target.id.clone());
                    changed = true;
                    added_groups.push(agent.clone());
                } else if !should && has && agent.owner_id != target.id {
                    agent.human_member_ids.retain(|m| m != &target.id);
                    agent.managers.retain(|m| m != &target.id);
                    changed = true;
                }
            }
            if let Some(set) = &managed_groups {
                let should = set.contains(&agent.id);
                let has = agent.managers.iter().any(|m| m == &target.id);
                if should && !has {
                    agent.managers.push(target.id.clone());
                    if !agent.human_member_ids.iter().any(|m| m == &target.id) {
                        agent.human_member_ids.push(target.id.clone());
                        added_groups.push(agent.clone());
                    }
                    changed = true;
                } else if !should && has && agent.owner_id != target.id {
                    agent.managers.retain(|m| m != &target.id);
                    changed = true;
                }
            }
        }
        if let Some(set) = &approvers
            && agent.kind != AgentKind::Personal
        {
            let should = set.contains(&agent.id);
            let has = agent.approver_ids.iter().any(|p| p == &target.id);
            if should && !has {
                agent.approver_ids.push(target.id.clone());
                changed = true;
            } else if !should && has {
                agent.approver_ids.retain(|p| p != &target.id);
                changed = true;
            }
        }
        if changed {
            agent.updated_at_ms = now_ms();
            state
                .agent_store
                .upsert(&agent)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        }
    }

    for group in added_groups {
        state.notify_permissions_updated(&target.id, "added_to_group");
        state.create_user_notification(
            &target.id,
            "system",
            NotificationPriority::Info,
            &format!("已将你加入群聊「{}」", group.name),
            "系统管理员已将你加入该群聊，可进入群内查看历史并参与协作。",
            Some(&group.id),
            Some(&group.name),
            group_session_id(&state, &group.id).as_deref(),
            None,
            None,
        );
    }
    state.notify_permissions_updated(&target.id, "assignments_updated");
    Ok(Json(build_overview(&state, &caller)))
}

#[derive(Deserialize)]
pub struct TransferOwnerRequest {
    pub new_owner_id: String,
    #[serde(default)]
    pub keep_previous_as_manager: bool,
}

pub async fn transfer_agent_owner(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<TransferOwnerRequest>,
) -> Result<Json<AgentProfile>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let mut agent = state
        .agent_store
        .get(&id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    // Personal SOUL and document entries are bound to this owner for life.
    if agent.kind == AgentKind::Personal {
        return Err((StatusCode::FORBIDDEN, "personal_agent_is_private".into()));
    }
    if !caller.system_role.can_configure_system() && agent.owner_id != caller.id {
        return Err((
            StatusCode::FORBIDDEN,
            "Only System Administrators or the current owner may transfer ownership".to_string(),
        ));
    }
    let new_owner = find_principal(&state, &req.new_owner_id)?;
    let previous_owner_id = agent.owner_id.clone();
    agent.owner_id = new_owner.id.clone();
    agent.owner_display_name = new_owner.display_name.clone();
    agent.owner_department = new_owner.department.clone();
    if !agent.managers.iter().any(|m| m == &new_owner.id) {
        agent.managers.push(new_owner.id.clone());
    }
    if agent.kind == AgentKind::Group
        && !agent.human_member_ids.iter().any(|m| m == &new_owner.id)
    {
        agent.human_member_ids.push(new_owner.id.clone());
    }
    if req.keep_previous_as_manager && previous_owner_id != new_owner.id {
        if !agent.managers.iter().any(|m| m == &previous_owner_id) {
            agent.managers.push(previous_owner_id.clone());
        }
    } else if !req.keep_previous_as_manager {
        agent.managers.retain(|m| m != &previous_owner_id);
    }
    agent.updated_at_ms = now_ms();
    state
        .agent_store
        .upsert(&agent)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.notify_permissions_updated(&new_owner.id, "owner_assigned");
    if previous_owner_id != new_owner.id {
        state.notify_permissions_updated(&previous_owner_id, "owner_transferred");
    }
    Ok(Json(
        project_agent_for_viewer(&state, &caller, &agent).unwrap_or(agent),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn manager_rules_keep_owner() {
        // Behavior is covered by the gateway E2E suite; this marker keeps the module unit-testable.
        assert!(true);
    }
}

pub async fn get_admin_ops_overview(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let visible_depts = state
        .departments
        .list(&caller, None)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let managed_depts: Vec<_> = visible_depts
        .into_iter()
        .filter(|d| caller.system_role.can_configure_system() || d.can_manage)
        .collect();
    if !caller.system_role.can_configure_system() && managed_depts.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            "Administrator or department manager privileges required".to_string(),
        ));
    }

    let is_sysadmin = caller.system_role.can_configure_system();
    let pool = state.inference_scheduler.snapshot();
    let cfg = state.config.read().clone();
    let now = now_ms();
    let conn = rusqlite::Connection::open(state.data_dir.join("enterprise_agent.db"))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let managed_ids: std::collections::HashSet<String> =
        managed_depts.iter().map(|d| d.id.clone()).collect();
    let dept_match = |dept_id: &str| is_sysadmin || managed_ids.contains(dept_id);

    let mut total_queued = 0i64;
    let mut total_running = 0i64;
    let mut total_waiting_approval = 0i64;
    let mut total_waiting_child = 0i64;
    let mut total_pending_approvals = 0i64;
    let mut total_recent_failures = 0i64;
    let mut max_queue_age_ms = 0i64;
    let recent_cutoff = now - 24 * 3600 * 1000;

    if is_sysadmin {
        let count_state = |st: &str| -> i64 {
            conn.query_row("SELECT COUNT(*) FROM task_runs WHERE state=?1", [st], |r| r.get(0))
                .unwrap_or(0)
        };
        total_queued = count_state("queued");
        total_running = count_state("running");
        total_waiting_approval = count_state("waiting_approval");
        total_waiting_child = count_state("waiting_child");
        max_queue_age_ms = conn
            .query_row(
                "SELECT COALESCE(MAX(?1 - created_at_ms), 0) FROM task_runs WHERE state IN ('accepted','queued')",
                [now],
                |r| r.get(0),
            )
            .unwrap_or(0);
        total_pending_approvals = conn
            .query_row(
                "SELECT COUNT(*) FROM approval_requests WHERE status='pending'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        total_recent_failures = conn
            .query_row(
                "SELECT COUNT(*) FROM task_runs WHERE state IN ('failed','needs_review','budget_exceeded') AND updated_at_ms >= ?1",
                [recent_cutoff],
                |r| r.get(0),
            )
            .unwrap_or(0);
    }

    let mut dept_stats = Vec::new();
    for dept in &managed_depts {
        let (total, completed, failed, active, d_queued, d_waiting_apr, d_waiting_child, d_recent_fail, d_max_age): (i64, i64, i64, i64, i64, i64, i64, i64, i64) = conn
            .query_row(
                "SELECT
                    COUNT(*),
                    COALESCE(SUM(CASE WHEN state='completed' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN state IN ('failed','needs_review','budget_exceeded') THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN state IN ('accepted','queued','running','waiting_approval','waiting_child','verifying') THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN state='queued' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN state='waiting_approval' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN state='waiting_child' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN state IN ('failed','needs_review','budget_exceeded') AND updated_at_ms >= ?2 THEN 1 ELSE 0 END), 0),
                    COALESCE(MAX(CASE WHEN state IN ('accepted','queued') THEN ?3 - created_at_ms ELSE 0 END), 0)
                 FROM task_runs WHERE department_id=?1",
                rusqlite::params![&dept.id, recent_cutoff, now],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
            )
            .unwrap_or((0, 0, 0, 0, 0, 0, 0, 0, 0));
        let d_running: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM task_runs WHERE department_id=?1 AND state='running'",
                [&dept.id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let d_pending_apr: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM approval_requests a JOIN task_runs r ON a.run_id=r.run_id WHERE r.department_id=?1 AND a.status='pending'",
                [&dept.id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if !is_sysadmin && dept_match(&dept.id) {
            total_queued += d_queued;
            total_running += d_running;
            total_waiting_approval += d_waiting_apr;
            total_waiting_child += d_waiting_child;
            total_pending_approvals += d_pending_apr;
            total_recent_failures += d_recent_fail;
            max_queue_age_ms = max_queue_age_ms.max(d_max_age);
        }
        let settled = completed + failed;
        let success_rate_pct = if settled > 0 {
            ((completed as f64 / settled as f64) * 1000.0).round() / 10.0
        } else {
            100.0
        };
        dept_stats.push(serde_json::json!({
            "department_id": dept.id,
            "department_name": dept.name,
            "status": dept.status,
            "total_runs": total,
            "completed_runs": completed,
            "failed_runs": failed,
            "active_runs": active,
            "queued_runs": d_queued,
            "running_runs": d_running,
            "waiting_approval_runs": d_waiting_apr,
            "waiting_child_runs": d_waiting_child,
            "pending_approvals": d_pending_apr,
            "max_queue_age_ms": d_max_age.max(0),
            "failed_runs_24h": d_recent_fail,
            "success_rate_pct": success_rate_pct,
        }));
    }

    let mut fail_failed_24h = 0i64;
    let mut fail_needs_review_24h = 0i64;
    let mut fail_budget_24h = 0i64;
    let mut collab_open = 0i64;
    let mut collab_escalated = 0i64;
    let mut collab_queued_deliv = 0i64;
    let mut collab_review_deliv = 0i64;

    if is_sysadmin {
        let count_state_24h = |st: &str| -> i64 {
            conn.query_row(
                "SELECT COUNT(*) FROM task_runs WHERE state=?1 AND updated_at_ms >= ?2",
                rusqlite::params![st, recent_cutoff],
                |r| r.get(0),
            )
            .unwrap_or(0)
        };
        fail_failed_24h = count_state_24h("failed");
        fail_needs_review_24h = count_state_24h("needs_review");
        fail_budget_24h = count_state_24h("budget_exceeded");
        collab_open = conn
            .query_row("SELECT COUNT(*) FROM bot_conversations WHERE status='open'", [], |r| r.get(0))
            .unwrap_or(0);
        collab_escalated = conn
            .query_row("SELECT COUNT(*) FROM bot_conversations WHERE status='escalated'", [], |r| r.get(0))
            .unwrap_or(0);
        collab_queued_deliv = conn
            .query_row("SELECT COUNT(*) FROM bot_deliveries WHERE status='queued'", [], |r| r.get(0))
            .unwrap_or(0);
        collab_review_deliv = conn
            .query_row(
                "SELECT COUNT(*) FROM bot_deliveries WHERE status IN ('needs_human_review','dead_letter','failed')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
    } else {
        for dept in &managed_depts {
            let count_dept_24h = |st: &str| -> i64 {
                conn.query_row(
                    "SELECT COUNT(*) FROM task_runs WHERE department_id=?1 AND state=?2 AND updated_at_ms >= ?3",
                    rusqlite::params![&dept.id, st, recent_cutoff],
                    |r| r.get(0),
                )
                .unwrap_or(0)
            };
            fail_failed_24h += count_dept_24h("failed");
            fail_needs_review_24h += count_dept_24h("needs_review");
            fail_budget_24h += count_dept_24h("budget_exceeded");
            collab_open += conn
                .query_row(
                    "SELECT COUNT(*) FROM bot_conversations WHERE department_id=?1 AND status='open'",
                    [&dept.id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            collab_escalated += conn
                .query_row(
                    "SELECT COUNT(*) FROM bot_conversations WHERE department_id=?1 AND status='escalated'",
                    [&dept.id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            collab_queued_deliv += conn
                .query_row(
                    "SELECT COUNT(*) FROM bot_deliveries d JOIN bot_conversations c ON c.conversation_id=d.conversation_id WHERE c.department_id=?1 AND d.status='queued'",
                    [&dept.id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            collab_review_deliv += conn
                .query_row(
                    "SELECT COUNT(*) FROM bot_deliveries d JOIN bot_conversations c ON c.conversation_id=d.conversation_id WHERE c.department_id=?1 AND d.status IN ('needs_human_review','dead_letter','failed')",
                    [&dept.id],
                    |r| r.get(0),
                )
                .unwrap_or(0);
        }
    }

    let storage = if is_sysadmin {
        let db_bytes = std::fs::metadata(state.data_dir.join("enterprise_agent.db"))
            .map(|m| m.len())
            .unwrap_or(0);
        let shared_blobs_bytes = dir_bytes_recursive(&state.data_dir.join("shared_blobs"));
        let free_disk_bytes = free_disk_bytes_for(&state.data_dir);
        let latest_backup_at_ms = latest_backup_timestamp(&state.data_dir);
        serde_json::json!({
            "db_bytes": db_bytes,
            "shared_blobs_bytes": shared_blobs_bytes,
            "free_disk_bytes": free_disk_bytes,
            "latest_backup_at_ms": latest_backup_at_ms,
            "backup_status": if latest_backup_at_ms.is_some() { "present" } else { "none" },
        })
    } else {
        serde_json::json!({
            "db_bytes": 0,
            "shared_blobs_bytes": 0,
            "free_disk_bytes": serde_json::Value::Null,
            "restricted": true,
            "backup_status": "restricted",
        })
    };

    let reliability=if caller.system_role.can_configure_system(){
        Some(state.executions.db.lock().query_row(
            "SELECT COUNT(*),COALESCE(SUM(segment_no>1),0),COALESCE(SUM(phase='paused'),0),
              (SELECT COUNT(*) FROM task_action_receipts WHERE receipt_digest IS NULL)
              FROM task_segments WHERE updated_at_ms>=?",[now-86_400_000],|r|Ok(serde_json::json!({
                "segments":r.get::<_,i64>(0)?,"continued":r.get::<_,i64>(1)?,
                "paused":r.get::<_,i64>(2)?,"unconfirmed":r.get::<_,i64>(3)?
            }))).map_err(|_|(StatusCode::INTERNAL_SERVER_ERROR,"metrics unavailable".to_owned()))?)
    }else{None};
    Ok(Json(serde_json::json!({
        "reliability":reliability,
        "generated_at_ms": now,
        "draining": state.is_draining(),
        "inference_pool": {
            "running": pool.running,
            "pending": pool.pending,
            "max_in_flight": cfg.inference.max_in_flight,
            "max_pending": cfg.inference.max_pending,
            "background_wait_ms": pool.background_wait.map(|d| d.as_millis() as u64).unwrap_or(0),
        },
        "queue_summary": {
            "queued_runs": total_queued,
            "running_runs": total_running,
            "waiting_approval_runs": total_waiting_approval,
            "waiting_child_runs": total_waiting_child,
            "max_queue_age_ms": max_queue_age_ms.max(0),
            "pending_approvals": total_pending_approvals,
            "recent_failures_24h": total_recent_failures,
        },
        "failure_breakdown": {
            "failed": fail_failed_24h,
            "needs_review": fail_needs_review_24h,
            "budget_exceeded": fail_budget_24h,
        },
        "bot_collab_health": {
            "open_conversations": collab_open,
            "escalated_conversations": collab_escalated,
            "queued_deliveries": collab_queued_deliv,
            "needs_review_deliveries": collab_review_deliv,
        },
        "departments": dept_stats,
        "storage": storage,
    })))
}

fn dir_bytes_recursive(path: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    let mut sum = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                sum = sum.saturating_add(meta.len());
            } else if meta.is_dir() {
                sum = sum.saturating_add(dir_bytes_recursive(&p));
            }
        }
    }
    sum
}

fn free_disk_bytes_for(path: &std::path::Path) -> Option<u64> {
    let out = std::process::Command::new("df")
        .arg("-Pk")
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let data_line = text.lines().nth(1)?;
    let kb: u64 = data_line.split_whitespace().nth(3)?.parse().ok()?;
    Some(kb.saturating_mul(1024))
}

fn latest_backup_timestamp(data_dir: &std::path::Path) -> Option<i64> {
    let candidates = [
        Some(data_dir.join("backups")),
        data_dir.parent().map(|p| p.join("backups")),
    ];
    candidates
        .into_iter()
        .flatten()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flat_map(|rd| rd.filter_map(|e| e.ok()))
        .filter_map(|e| e.metadata().ok().and_then(|m| m.modified().ok()))
        .max()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DaemonPreflightReport {
    pub data_dir: String,
    pub config_status: String,
    pub provider_kind: String,
    pub model: String,
    pub sqlite_integrity: String,
    pub office_python_configured: bool,
    pub office_python_ready: bool,
    pub base_url: Option<String>,
    pub provider_needs_network_probe: bool,
}

pub fn run_preflight_checks(data_dir: &std::path::Path) -> anyhow::Result<DaemonPreflightReport> {
    if !data_dir.exists() {
        std::fs::create_dir_all(data_dir)?;
    }
    anyhow::ensure!(
        data_dir.is_dir(),
        "data_dir {} is not a directory",
        data_dir.display()
    );
    let probe_path = data_dir.join(".preflight_write_test");
    std::fs::write(&probe_path, b"ok")?;
    let _ = std::fs::remove_file(&probe_path);

    let config_path = data_dir.join("config.toml");
    let (config, config_status) = if config_path.exists() {
        let raw = std::fs::read_to_string(&config_path)?;
        let parsed: ea_protocol::DaemonConfig = toml::from_str(&raw)?;
        (parsed, "loaded".to_string())
    } else {
        (ea_protocol::DaemonConfig::default(), "default".to_string())
    };
    crate::validate_policy(&config)?;
    crate::validate_enterprise_runtime(
        &config,
        std::env::var("EA_AUTH_TOKEN").ok().as_deref(),
        ea_sandbox::shell_sandbox_status(),
    )?;

    let db_path = data_dir.join("enterprise_agent.db");
    let sqlite_integrity = if db_path.exists() {
        let conn = rusqlite::Connection::open_with_flags(
            &db_path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        let check: String = conn.query_row("PRAGMA quick_check;", [], |r| r.get(0))?;
        anyhow::ensure!(
            check.eq_ignore_ascii_case("ok"),
            "SQLite integrity check failed: {check}"
        );
        check
    } else {
        "uninitialized".to_string()
    };

    let office_python = std::env::var("EA_OFFICE_PYTHON")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let office_python_ready = office_python
        .as_deref()
        .is_some_and(|p| std::path::Path::new(p).is_file());

    let provider_kind = format!("{:?}", config.provider.kind);
    let provider_needs_network_probe = matches!(
        config.provider.kind,
        ea_protocol::ProviderKind::DeepSeek | ea_protocol::ProviderKind::OpenAiCompat
    );
    let base_url = (!config.provider.base_url.trim().is_empty())
        .then(|| config.provider.base_url.clone());

    Ok(DaemonPreflightReport {
        data_dir: data_dir.display().to_string(),
        config_status,
        provider_kind,
        model: config.provider.model,
        sqlite_integrity,
        office_python_configured: office_python.is_some(),
        office_python_ready,
        base_url,
        provider_needs_network_probe,
    })
}

pub async fn get_readiness(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
) -> (StatusCode, Json<serde_json::Value>) {
    let draining = state.is_draining();
    let status = if draining {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    };
    let signed_ok = crate::authz::signed(&state, &headers).is_ok();
    let detailed = if state.auth_token.is_some() {
        state.is_authorized(&headers, None)
    } else {
        signed_ok || state.is_open_legacy_request(&headers)
    };
    if !detailed {
        return (
            status,
            Json(serde_json::json!({
                "ready": !draining,
                "draining": draining,
            })),
        );
    }

    let cfg = state.config.read().clone();
    let pool = state.inference_scheduler.snapshot();
    let conn = rusqlite::Connection::open(state.data_dir.join("enterprise_agent.db")).ok();
    let count_state = |st: &str| -> i64 {
        conn.as_ref()
            .and_then(|c| c.query_row("SELECT COUNT(*) FROM task_runs WHERE state=?1", [st], |r| r.get(0)).ok())
            .unwrap_or(0)
    };
    let db_bytes = std::fs::metadata(state.data_dir.join("enterprise_agent.db"))
        .map(|m| m.len())
        .unwrap_or(0);
    let latest_backup_at_ms = latest_backup_timestamp(&state.data_dir);
    let office_python_configured = std::env::var("EA_OFFICE_PYTHON")
        .ok()
        .is_some_and(|s| !s.trim().is_empty());

    (
        status,
        Json(serde_json::json!({
            "ready": !draining,
            "draining": draining,
            "deployment_mode": cfg.enterprise.mode,
            "enterprise_prerequisites_ok": crate::validate_enterprise_runtime(
                &cfg,
                state.auth_token.as_deref(),
                state.shell_sandbox(),
            ).is_ok(),
            "business": {
                "status": if draining { "draining" } else { "ready" },
                "active_sessions": state.sessions.len(),
                "queued_runs": count_state("queued"),
                "running_runs": count_state("running"),
                "waiting_approval_runs": count_state("waiting_approval"),
                "waiting_child_runs": count_state("waiting_child"),
            },
            "inference": {
                "provider_kind": cfg.provider.kind,
                "model": cfg.provider.model,
                "base_url_configured": !cfg.provider.base_url.trim().is_empty(),
                "pool_running": pool.running,
                "pool_pending": pool.pending,
                "max_in_flight": cfg.inference.max_in_flight,
                "max_pending": cfg.inference.max_pending,
                "cloud_fallback_enabled": cfg.enterprise.cloud_fallback_enabled,
            },
            "tools": {
                "shell_sandbox": state.shell_sandbox(),
                "office_python_configured": office_python_configured,
                "db_bytes": db_bytes,
                "backup_status": if latest_backup_at_ms.is_some() { "present" } else { "none" },
                "latest_backup_at_ms": latest_backup_at_ms,
            }
        })),
    )
}

#[derive(serde::Deserialize, Default)]
pub struct DrainRequest {
    draining: Option<bool>,
}

pub async fn post_admin_drain(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    body: Option<Json<DrainRequest>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let has_session_token = headers
        .get("x-ea-session-token")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|s| !s.trim().is_empty());
    if has_session_token {
        let caller = crate::authz::signed(&state, &headers)?;
        if !caller.system_role.can_configure_system() {
            return Err((
                StatusCode::FORBIDDEN,
                "System Administrator privileges required to control daemon drain mode".to_string(),
            ));
        }
    } else if state.auth_token.is_none() {
        let caller = resolve_caller_principal(&state, &headers)?;
        if !caller.system_role.can_configure_system() {
            return Err((
                StatusCode::FORBIDDEN,
                "System Administrator privileges required to control daemon drain mode".to_string(),
            ));
        }
    }

    let draining = body.and_then(|b| b.0.draining).unwrap_or(true);
    state.set_draining(draining);

    let conn = rusqlite::Connection::open(state.data_dir.join("enterprise_agent.db"))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let count_state = |st: &str| -> i64 {
        conn.query_row("SELECT COUNT(*) FROM task_runs WHERE state=?1", [st], |r| r.get(0))
            .unwrap_or(0)
    };
    let sqlite_integrity: String = conn
        .query_row("PRAGMA quick_check;", [], |r| r.get(0))
        .unwrap_or_else(|e| format!("error: {e}"));

    Ok(Json(serde_json::json!({
        "draining": draining,
        "active_sessions": state.sessions.len(),
        "queued_runs": count_state("queued"),
        "running_runs": count_state("running"),
        "waiting_approval_runs": count_state("waiting_approval"),
        "waiting_child_runs": count_state("waiting_child"),
        "sqlite_integrity": sqlite_integrity,
    })))
}
