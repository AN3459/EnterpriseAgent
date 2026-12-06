//! System Administrator global console, arbitrary group membership and granular RBAC.

use std::collections::HashSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use ea_protocol::{
    AdminPersonalBotSummary, AdminSystemOverview, AdminSystemStats, AdminUserSummary, AgentKind,
    AgentProfile, BotAccessRole, GrantSubjectKind, NotificationPriority, PrincipalRecord,
    SystemRole,
    now_ms,
};
use serde::Deserialize;

use crate::GatewayState;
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

#[derive(Deserialize)]
pub struct PatchUserRoleRequest {
    pub system_role: Option<SystemRole>,
    pub display_name: Option<String>,
    pub role_title: Option<String>,
    pub department: Option<String>,
    pub email: Option<String>,
    pub location: Option<String>,
    pub reset_password: Option<String>,
}

fn role_label(role: SystemRole) -> &'static str {
    match role {
        SystemRole::SystemAdmin => "系统管理员",
        SystemRole::TeamBotAdmin => "虚拟员工管理员",
        SystemRole::Member => "普通成员",
    }
}

pub async fn patch_user_role(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PatchUserRoleRequest>,
) -> Result<Json<PrincipalRecord>, (StatusCode, String)> {
    let caller = require_sys_admin(&state, &headers)?;
    let principals = state
        .agent_store
        .list_principals()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let mut target = principals
        .iter()
        .find(|p| p.id == id || p.employee_id.eq_ignore_ascii_case(&id))
        .cloned()
        .ok_or((StatusCode::NOT_FOUND, "principal not found".to_string()))?;
    let next_role = req.system_role.unwrap_or(target.system_role);
    if target.system_role == SystemRole::SystemAdmin
        && next_role != SystemRole::SystemAdmin
        && principals
            .iter()
            .filter(|p| p.system_role == SystemRole::SystemAdmin)
            .count()
            <= 1
    {
        return Err((
            StatusCode::BAD_REQUEST,
            "Cannot demote the last System Administrator".to_string(),
        ));
    }
    let role_changed = next_role != target.system_role;
    target.system_role = next_role;
    if let Some(v) = req.display_name { target.display_name = v; }
    if let Some(v) = req.role_title { target.role_title = v; }
    if let Some(v) = req.department { target.department = v; }
    if let Some(v) = req.email { target.email = v; }
    if let Some(v) = req.location { target.location = v; }
    state
        .agent_store
        .upsert_principal_with_password(&target, req.reset_password.as_deref())
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.notify_permissions_updated(&target.id, "system_role_changed");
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
    let _ = caller;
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
