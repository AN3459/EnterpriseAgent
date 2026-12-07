//! System administrator console, group membership and granular RBAC acceptance tests.

use std::sync::Arc;

use ea_gateway::{GatewayState, build_router};
use ea_protocol::{
    AgentKind, BotAccessRole, BotVisibility, MemoryScope, MemoryTier, ProviderConfig, SystemRole,
};
use reqwest::Client;
use serde_json::{Value, json};

const ALICE: (&str, &str) = ("X-EA-Principal", "usr_alice");
const BOB: (&str, &str) = ("X-EA-Principal", "usr_bob");
const CAROL: (&str, &str) = ("X-EA-Principal", "usr_carol");
const DAVE: (&str, &str) = ("X-EA-Principal", "usr_dave");

async fn start_server(state: Arc<GatewayState>) -> (Client, String) {
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (Client::new(), format!("http://{addr}"))
}

fn mock_state(data: &std::path::Path) -> Arc<GatewayState> {
    let state = GatewayState::initialize(data.to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    state
}

async fn agents(client: &Client, base: &str, who: (&str, &str)) -> Vec<ea_protocol::AgentProfile> {
    client
        .get(format!("{base}/api/agents"))
        .header(who.0, who.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn system_admin_overview_sees_all_users_private_bots_and_restricted_groups_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;

    let mut draft = state
        .agent_store
        .get("agt_team_sec_fixer")
        .unwrap()
        .unwrap();
    draft.id = "agt_private_draft".to_string();
    draft.name = "Private Draft".to_string();
    draft.handle = "private-draft".to_string();
    draft.owner_id = "usr_carol".to_string();
    draft.owner_display_name = "Carol Lin".to_string();
    draft.published = false;
    draft.visibility = BotVisibility::Private;
    draft.managers.clear();
    state.agent_store.upsert(&draft).unwrap();

    let secret_group: ea_protocol::AgentProfile = client
        .post(format!("{base}/api/groups"))
        .header(CAROL.0, CAROL.1)
        .json(&json!({
            "name": "Secret Ops Group",
            "description": "Restricted Carol project",
            "member_agent_ids": ["agt_team_sec_fixer"],
            "primary_agent_id": "agt_team_sec_fixer",
            "human_member_ids": ["usr_carol"],
            "visibility": "restricted",
            "client_nonce": "admin-console-secret-1"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let bob_forbidden = client
        .get(format!("{base}/api/admin/overview"))
        .header(BOB.0, BOB.1)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_forbidden.status(), reqwest::StatusCode::FORBIDDEN);
    let bob_agents = agents(&client, &base, BOB).await;
    assert!(!bob_agents.iter().any(|a| a.id == "agt_private_draft"));
    assert!(!bob_agents.iter().any(|a| a.id == secret_group.id));

    let overview: Value = client
        .get(format!("{base}/api/admin/overview"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(overview["stats"]["total_users"], 3);
    assert!(
        overview["users"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["principal"]["id"] == "usr_bob")
    );
    assert!(
        overview["virtual_employees"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["id"] == "agt_private_draft")
    );
    assert!(
        overview["groups"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["id"] == secret_group.id)
    );
    let personal = overview["personal_bots"].as_array().unwrap();
    assert!(!personal.is_empty());
    assert!(personal.iter().all(|p| p.get("instructions").is_none()));
}

#[tokio::test]
async fn admin_pulls_user_into_restricted_group_and_pushes_permissions_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let group: ea_protocol::AgentProfile = client
        .post(format!("{base}/api/groups"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "name": "Project Titan",
            "description": "Restricted launch group",
            "member_agent_ids": ["agt_team_sec_fixer"],
            "primary_agent_id": "agt_team_sec_fixer",
            "human_member_ids": ["usr_alice"],
            "visibility": "restricted",
            "client_nonce": "admin-console-titan-1"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !agents(&client, &base, BOB)
            .await
            .iter()
            .any(|a| a.id == group.id)
    );

    let mut rx = state.user_push_tx.subscribe();
    let updated: Value = client
        .put(format!("{base}/api/groups/{}/members", group.id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "member_agent_ids": ["agt_team_sec_fixer"],
            "primary_agent_id": "agt_team_sec_fixer",
            "human_member_ids": ["usr_alice", "usr_bob"],
            "managers": []
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(updated["human_member_ids"].as_array().unwrap().iter().any(|v| v == "usr_bob"));
    let pushed = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            if let Ok((target, event)) = rx.recv().await {
                if target == "usr_bob" {
                    match event {
                        ea_protocol::UserPushEvent::PermissionsUpdated { reason, .. } => {
                            return Some(reason);
                        }
                        _ => {}
                    }
                }
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(pushed.as_deref(), Some("added_to_group"));
    let notifications: Value = client
        .get(format!("{base}/api/notifications"))
        .header(BOB.0, BOB.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        notifications["notifications"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["body"].as_str().unwrap_or("").contains("Project Titan") || n["title"].as_str().unwrap_or("").contains("Project Titan"))
    );
    assert!(
        agents(&client, &base, BOB)
            .await
            .iter()
            .any(|a| a.id == group.id)
    );
    let room: ea_protocol::SessionMeta = client
        .post(format!("{base}/api/agents/{}/sessions", group.id))
        .header(BOB.0, BOB.1)
        .json(&json!({ "mode": "execute" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(room.agent_id.as_deref(), Some(group.id.as_str()));

    let assigned_group: ea_protocol::AgentProfile = client
        .post(format!("{base}/api/groups"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "name": "Project Assignments",
            "description": "Assignments path",
            "member_agent_ids": ["agt_team_sec_fixer"],
            "primary_agent_id": "agt_team_sec_fixer",
            "human_member_ids": ["usr_alice"],
            "visibility": "restricted",
            "client_nonce": "admin-console-assignments-1"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let assignments: Value = client
        .put(format!("{base}/api/admin/users/usr_bob/assignments"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "joined_group_ids": [assigned_group.id] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_summary = assignments["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["principal"]["id"] == "usr_bob")
        .unwrap();
    assert!(
        bob_summary["joined_group_ids"]
            .as_array()
            .unwrap()
            .contains(&json!(assigned_group.id))
    );
    let persisted = state.agent_store.get(&assigned_group.id).unwrap().unwrap();
    assert!(persisted.human_member_ids.iter().any(|id| id == "usr_bob"));
}

#[tokio::test]
async fn admin_promotes_scoped_bot_manager_and_global_bot_admin_with_last_admin_guard_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;

    let assignments: Value = client
        .put(format!("{base}/api/admin/users/usr_bob/assignments"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "managed_bot_ids": ["agt_team_sec_fixer"],
            "joined_group_ids": [],
            "managed_group_ids": [],
            "approver_agent_ids": ["agt_team_sec_fixer"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(assignments["users"].as_array().unwrap().iter().any(|u| {
        u["principal"]["id"] == "usr_bob"
            && u["managed_bot_ids"]
                .as_array()
                .unwrap()
                .contains(&json!("agt_team_sec_fixer"))
    }));
    let bob = state.agent_store.resolve_principal("usr_bob");
    let capabilities = state.agent_store.compute_capabilities(&bob);
    assert!(
        capabilities
            .managed_team_bot_ids
            .iter()
            .any(|id| id == "agt_team_sec_fixer")
    );
    let soul_ok = client
        .put(format!("{base}/api/agents/agt_team_sec_fixer/soul-doc"))
        .header(BOB.0, BOB.1)
        .json(&json!({ "markdown": "# SOUL.md\n\n## Instructions\nBob scoped manager rule." }))
        .send()
        .await
        .unwrap();
    assert_eq!(soul_ok.status(), reqwest::StatusCode::OK);
    let soul_denied = client
        .put(format!("{base}/api/agents/agt_team_release_steward/soul-doc"))
        .header(BOB.0, BOB.1)
        .json(&json!({ "markdown": "# SOUL.md\n\n## Instructions\nBob hijack." }))
        .send()
        .await
        .unwrap();
    assert_eq!(soul_denied.status(), reqwest::StatusCode::FORBIDDEN);

    let promoted = client
        .patch(format!("{base}/api/admin/users/usr_bob/role"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "system_role": "team_bot_admin" }))
        .send()
        .await
        .unwrap();
    assert_eq!(promoted.status(), reqwest::StatusCode::OK);
    let bob = state.agent_store.resolve_principal("usr_bob");
    assert_eq!(bob.system_role, SystemRole::TeamBotAdmin);

    let last_admin = client
        .patch(format!("{base}/api/admin/users/usr_alice/role"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "system_role": "member" }))
        .send()
        .await
        .unwrap();
    assert_eq!(last_admin.status(), reqwest::StatusCode::BAD_REQUEST);
    let self_delete = client
        .delete(format!("{base}/api/principals/usr_alice"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap();
    assert_eq!(self_delete.status(), reqwest::StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn owner_transfer_and_viewer_collaborator_approver_grants_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let transferred: Value = client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/owner"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "new_owner_id": "usr_carol", "keep_previous_as_manager": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(transferred["owner_id"], "usr_carol");
    assert!(transferred["managers"].as_array().unwrap().iter().any(|v| v == "usr_alice"));

    let assigned: Value = client
        .put(format!("{base}/api/admin/users/usr_bob/assignments"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "managed_bot_ids": [],
            "approver_agent_ids": ["agt_team_sec_fixer"]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(assigned["users"].as_array().unwrap().iter().any(|u| {
        u["principal"]["id"] == "usr_bob"
            && u["approver_agent_ids"]
                .as_array()
                .unwrap()
                .contains(&json!("agt_team_sec_fixer"))
    }));

    let mut agent = state.agent_store.get("agt_team_release_steward").unwrap().unwrap();
    agent.access_grants.push(ea_protocol::BotAccessGrant {
        subject_kind: ea_protocol::GrantSubjectKind::User,
        subject_id: "usr_bob".to_string(),
        role: BotAccessRole::Viewer,
    });
    agent.updated_at_ms = ea_protocol::now_ms();
    state.agent_store.upsert(&agent).unwrap();
    let viewer_session: ea_protocol::SessionMeta = client
        .post(format!("{base}/api/agents/agt_team_release_steward/sessions"))
        .header(BOB.0, BOB.1)
        .json(&json!({ "mode": "execute" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(viewer_session.mode, ea_protocol::AgentMode::Plan);
    let projected = ea_gateway::routes_ext::project_agent_for_viewer(
        &state,
        &state.agent_store.resolve_principal("usr_bob"),
        &agent,
    )
    .unwrap();
    assert_eq!(projected.viewer_role, Some(BotAccessRole::Viewer));

    if let Some(mut collaborator) = state.agent_store.get("agt_team_release_steward").unwrap() {
        collaborator.access_grants = collaborator
            .access_grants
            .into_iter()
            .map(|mut grant| {
                if grant.subject_id == "usr_bob" {
                    grant.role = BotAccessRole::Collaborator;
                }
                grant
            })
            .collect();
        collaborator.approver_ids.push("usr_bob".to_string());
        state.agent_store.upsert(&collaborator).unwrap();
    }
    let collaborator_session: ea_protocol::SessionMeta = client
        .post(format!("{base}/api/agents/agt_team_release_steward/sessions"))
        .header(BOB.0, BOB.1)
        .json(&json!({ "mode": "execute" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(collaborator_session.mode, ea_protocol::AgentMode::Execute);
    let _ = (MemoryScope::Agent, MemoryTier::Profile, AgentKind::TeamBot);
}


#[tokio::test]
async fn create_group_with_humans_and_one_boro_notifies_invitees_and_restricts_outsiders_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let mut dave = state.agent_store.resolve_principal("usr_carol");
    dave.id = "usr_dave".to_string();
    dave.employee_id = "E1004".to_string();
    dave.display_name = "Dave Outside".to_string();
    dave.email = "dave@enterprise.local".to_string();
    dave.system_role = SystemRole::Member;
    state.agent_store.upsert_principal(&dave).unwrap();
    let roster = agents(&client, &base, ALICE).await;
    let boro = roster
        .iter()
        .find(|a| a.kind == AgentKind::Personal)
        .expect("personal Boro")
        .id
        .clone();

    let mut rx = state.user_push_tx.subscribe();
    let group: ea_protocol::AgentProfile = client
        .post(format!("{base}/api/groups"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "name": "Human Group",
            "description": "One Boro and three humans",
            "member_agent_ids": [boro],
            "primary_agent_id": boro,
            "human_member_ids": ["usr_alice", "usr_bob", "usr_carol"],
            "visibility": "restricted",
            "client_nonce": "group-humans-1"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(group.member_agent_ids.len(), 1);
    for uid in ["usr_alice", "usr_bob", "usr_carol"] {
        assert!(group.human_member_ids.iter().any(|id| id == uid));
    }

    let mut invited = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_millis(800), async {
        while let Ok((target, event)) = rx.recv().await {
            if let ea_protocol::UserPushEvent::PermissionsUpdated { reason, .. } = event
                && reason == "invited_to_group"
            {
                invited.push(target);
            }
        }
    })
    .await;
    assert!(invited.iter().any(|id| id == "usr_bob"));
    assert!(invited.iter().any(|id| id == "usr_carol"));
    assert!(!invited.iter().any(|id| id == "usr_alice"));

    let bob_agents = agents(&client, &base, BOB).await;
    assert!(bob_agents.iter().any(|a| a.id == group.id));
    let dave_agents = agents(&client, &base, DAVE).await;
    assert!(!dave_agents.iter().any(|a| a.id == group.id));
    let dave_open = client
        .get(format!("{base}/api/agents/{}", group.id))
        .header(DAVE.0, DAVE.1)
        .send()
        .await
        .unwrap();
    assert_eq!(dave_open.status(), reqwest::StatusCode::FORBIDDEN);

    let bob_notifications: Value = client
        .get(format!("{base}/api/notifications"))
        .header(BOB.0, BOB.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(bob_notifications["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n["title"].as_str().unwrap_or("").contains("Human Group")));

    let room: ea_protocol::SessionMeta = client
        .post(format!("{base}/api/agents/{}/sessions", group.id))
        .header(BOB.0, BOB.1)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(room.agent_id.as_deref(), Some(group.id.as_str()));
}

#[tokio::test]
async fn administrators_can_edit_employee_profiles_and_refresh_the_target_session() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let session = state.agent_store.create_auth_session("usr_bob", false, "test").unwrap();
    let (client, base) = start_server(state.clone()).await;
    let mut events = state.user_push_tx.subscribe();
    let updated: ea_protocol::PrincipalRecord = client
        .patch(format!("{base}/api/admin/users/usr_bob/role"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "display_name": "  Bob Wu  ",
            "email": "  bob.wu@company.com  ",
            "role_title": "  Engineer  ",
            "department": "  Platform  ",
            "location": "  Shanghai  "
        }))
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(updated.display_name, "Bob Wu");
    assert_eq!(updated.email, "bob.wu@company.com");
    assert_eq!(updated.role_title, "Engineer");
    assert_eq!(updated.department, "Platform");
    assert_eq!(updated.location, "Shanghai");
    assert!(matches!(
        events.try_recv(),
        Ok((target, ea_protocol::UserPushEvent::PermissionsUpdated { reason, .. }))
            if target == "usr_bob" && reason == "profile_updated"
    ));
    let refreshed = state.agent_store.resolve_auth_session(&session.session_token)
        .unwrap().unwrap();
    assert_eq!(refreshed.principal.email, updated.email);

    let invalid = client
        .patch(format!("{base}/api/admin/users/usr_bob/role"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "display_name": "   " }))
        .send().await.unwrap();
    assert_eq!(invalid.status(), reqwest::StatusCode::BAD_REQUEST);
    let duplicate = client
        .patch(format!("{base}/api/admin/users/usr_bob/role"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "email": " ALICE@ENTERPRISE.LOCAL " }))
        .send().await.unwrap();
    assert_eq!(duplicate.status(), reqwest::StatusCode::CONFLICT);
}

#[tokio::test]
async fn employee_profile_updates_require_sign_in_and_keep_email_unique() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let session: ea_protocol::AuthSessionInfo = client
        .post(format!("{base}/api/auth/login"))
        .json(&json!({"employee_id": "E1003", "password": "123456"}))
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(session.principal.email, "bob@enterprise.local");
    let url = format!("{base}/api/auth/me/profile");
    let spoofed = client.patch(&url).header(BOB.0, BOB.1)
        .json(&json!({"email": "spoof@company.com"}))
        .send().await.unwrap();
    assert_eq!(spoofed.status(), reqwest::StatusCode::UNAUTHORIZED);

    let patch = |body: Value| client.patch(&url)
        .header("x-ea-session-token", &session.session_token)
        .header(ALICE.0, ALICE.1)
        .json(&body);
    let mut events = state.user_push_tx.subscribe();
    let updated: ea_protocol::PrincipalRecord = patch(json!({
        "email": "  bob.wu@company.com ",
        "location": " Office 2 ",
    })).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(updated.id, "usr_bob");
    assert_eq!(updated.email, "bob.wu@company.com");
    assert_eq!(updated.location, "Office 2");
    assert_eq!(updated.system_role, SystemRole::Member);
    assert!(matches!(
        events.try_recv(),
        Ok((target, ea_protocol::UserPushEvent::PermissionsUpdated { reason, .. }))
            if target == "usr_bob" && reason == "profile_updated"
    ));

    for (body, status) in [
        (json!({"email": " ALICE@enterprise.local "}), reqwest::StatusCode::CONFLICT),
        (json!({"email": "bob wu@company.com"}), reqwest::StatusCode::BAD_REQUEST),
        (json!({"system_role": "system_admin"}), reqwest::StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        assert_eq!(patch(body).send().await.unwrap().status(), status);
    }
    assert_eq!(state.agent_store.resolve_principal("usr_alice").email, "alice@enterprise.local");
    assert_eq!(state.agent_store.resolve_principal("usr_bob").email, updated.email);

    let other = state.agent_store.create_auth_session("usr_carol", false, "test").unwrap();
    let (a, b) = tokio::join!(
        patch(json!({"email": "shared@company.com"})).send(),
        client.patch(&url).header("x-ea-session-token", &other.session_token)
            .json(&json!({"email": "Shared@company.com"})).send(),
    );
    let mut statuses = [a.unwrap().status(), b.unwrap().status()];
    statuses.sort();
    assert_eq!(statuses, [reqwest::StatusCode::OK, reqwest::StatusCode::CONFLICT]);
}
