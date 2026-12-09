use std::sync::Arc;
use std::time::Duration;

use ea_gateway::{GatewayState, build_router};
use ea_protocol::{
    AgentKind, AgentProfile, AuthSessionInfo, BotMarkdownDocView, BulkImportUsersResult,
    ProviderConfig,
};
use futures_util::StreamExt;
use reqwest::{Client, Response, StatusCode};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

const DEMO_PASSWORD: &str = "123456";

struct Server {
    data: tempfile::TempDir,
    base: String,
    client: Client,
    state: Arc<GatewayState>,
}

impl Server {
    async fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
        state.config.write().provider = ProviderConfig::mock_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = build_router(state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            data,
            base: format!("http://{address}"),
            client: Client::new(),
            state,
        }
    }

    async fn login_response(&self, employee_id: &str, password: &str) -> Response {
        self.client
            .post(format!("{}/api/auth/login", self.base))
            .json(&json!({
                "employee_id": employee_id, "password": password, "remember_me": false
            }))
            .send()
            .await
            .unwrap()
    }

    async fn login(&self, employee_id: &str, password: &str) -> AuthSessionInfo {
        self.login_response(employee_id, password)
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn post(&self, path: &str, auth: &AuthSessionInfo, value: &Value) -> Response {
        self.client
            .post(format!("{}{path}", self.base))
            .header("X-EA-Session-Token", &auth.session_token)
            .json(value)
            .send()
            .await
            .unwrap()
    }

    async fn get(&self, path: &str, auth: &AuthSessionInfo) -> Response {
        self.client
            .get(format!("{}{path}", self.base))
            .header("X-EA-Session-Token", &auth.session_token)
            .send()
            .await
            .unwrap()
    }

    async fn doc(&self, bot_id: &str, kind: &str, auth: &AuthSessionInfo) -> BotMarkdownDocView {
        self.get(&format!("/api/agents/{bot_id}/{kind}-doc"), auth)
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn password(&self, auth: &AuthSessionInfo, old: &str, new: &str) -> Response {
        self.post(
            "/api/auth/me/password",
            auth,
            &json!({ "current_password": old, "new_password": new }),
        )
        .await
    }
}

#[tokio::test]
async fn administrators_provision_team_bots_with_shared_workspaces_and_initial_documents() {
    let server = Server::new().await;
    let alice = server.login("E1001", DEMO_PASSWORD).await;
    let bob = server.login("E1003", DEMO_PASSWORD).await;
    let carol = server.login("E1002", DEMO_PASSWORD).await;
    let draft = json!({
        "kind":"team_bot", "name":"Service Coordinator", "handle":"Service-Coordinator",
        "instructions":"Help maintain service ownership.",
        "initial_directives":["Keep a change record for service configuration.", "Verify the on-call handoff."],
        "visibility":"organization",
    });
    let template = json!({
        "template_id":"secops_guardian", "target_kind":"team_bot", "visibility":"department",
    });
    assert_eq!(
        server.post("/api/agents", &bob, &draft).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        server
            .post("/api/agents/from-template", &bob, &template)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    let empty = json!({"kind": "team_bot", "name": " "});
    assert_eq!(
        server.post("/api/agents", &alice, &empty).await.status(),
        StatusCode::BAD_REQUEST
    );
    let reserved = json!({"kind": "team_bot", "name": "Draft", "handle": "BORO"});
    assert_eq!(
        server.post("/api/agents", &carol, &reserved).await.status(),
        StatusCode::CONFLICT
    );

    let mut pushes = server.state.user_push_tx.subscribe();
    let custom: AgentProfile = server
        .post("/api/agents", &alice, &draft)
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let from_template: AgentProfile = server
        .post("/api/agents/from-template", &carol, &template)
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(custom.id.starts_with("agt_team_") && from_template.id.starts_with("agt_team_"));
    assert_eq!(custom.handle, "service-coordinator");
    assert_eq!(from_template.kind, AgentKind::TeamBot);
    assert!(from_template.published);
    assert_eq!(from_template.owner_id, carol.principal.id);
    for bot in [&custom, &from_template] {
        assert!(
            server
                .data
                .path()
                .join("workspaces/team_bots")
                .join(&bot.id)
                .is_dir()
        );
    }
    assert!(
        server
            .doc(&custom.id, "soul", &bob)
            .await
            .markdown
            .contains("Help maintain service ownership.")
    );
    let memory = server.doc(&custom.id, "memory", &bob).await;
    assert!(memory.markdown.contains("Standing Directives"));
    assert!(memory.markdown.contains("Verify the on-call handoff."));
    assert_eq!(memory.memory_version, Some(1));
    assert!(
        server
            .doc(&from_template.id, "memory", &carol)
            .await
            .markdown
            .contains("Always verify lockfile integrity")
    );
    assert_eq!(
        server
            .get(&format!("/api/agents/{}", from_template.id), &bob)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    let duplicate = server.post("/api/agents", &carol, &draft).await;
    assert_eq!(duplicate.status(), StatusCode::CONFLICT);
    assert!(
        duplicate
            .text()
            .await
            .unwrap()
            .contains("@service-coordinator is already in use")
    );
    assert!(
        std::iter::from_fn(|| pushes.try_recv().ok()).any(|(_, event)| {
            matches!(event, ea_protocol::UserPushEvent::AgentStateChanged { agent_id, families, .. }
            if agent_id == custom.id && families.iter().any(|family| family == "soulDoc"))
        })
    );
}

#[tokio::test]
async fn bulk_import_partially_accepts_rows_and_preserves_existing_passwords() {
    let server = Server::new().await;
    let alice = server.login("E1001", DEMO_PASSWORD).await;
    let bob = server.login("E1003", DEMO_PASSWORD).await;
    let carol = server.login("E1002", DEMO_PASSWORD).await;
    let rows = json!([
        {"row_number":2,"employee_id":"E2010","display_name":"陆佳","email":"lu@example.test","password":"chosen-pass","department":"工程部"},
        {"row_number":3,"employee_id":"E2011","display_name":"Ito Ken"},
        {"row_number":4,"employee_id":"E1003","display_name":"Skip Bob","email":"bob-updated@example.test"},
        {"row_number":5,"employee_id":"E2012","display_name":"Email duplicate","email":"LU@example.test"},
        {"row_number":6,"employee_id":"E2013","display_name":"Invalid password","password":"short"}
    ]);
    let request = json!({ "rows": rows, "on_conflict": "skip", "default_password": "batch-pass" });
    let path = "/api/admin/users/bulk-import";
    for unauthorized in [&bob, &carol] {
        assert_eq!(
            server.post(path, unauthorized, &request).await.status(),
            StatusCode::FORBIDDEN
        );
    }

    let result: BulkImportUsersResult = server
        .post(path, &alice, &request)
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        (
            result.created_count,
            result.updated_count,
            result.skipped_count
        ),
        (2, 0, 1)
    );
    assert_eq!(
        result
            .failures
            .iter()
            .map(|failure| (failure.row_number, failure.reason.as_str()))
            .collect::<Vec<_>>(),
        [(5, "duplicate_email"), (6, "invalid_password")]
    );
    assert!(
        server
            .state
            .agent_store
            .list_all()
            .unwrap()
            .iter()
            .any(|agent| agent.kind == AgentKind::Personal && agent.owner_id == "usr_e2010")
    );
    assert_eq!(
        server
            .login("E2010", "chosen-pass")
            .await
            .principal
            .department,
        "工程部"
    );
    assert_eq!(
        server.login("E2011", "batch-pass").await.principal.email,
        "e2011@enterprise.local"
    );
    assert_eq!(
        server
            .login("E1003", DEMO_PASSWORD)
            .await
            .principal
            .display_name,
        "Bob Wu"
    );

    let update = json!({
        "rows":[
            {"row_number":2,"employee_id":"E1003","display_name":"Updated Bob","email":"bob-updated@example.test","manager_name":"Carol Lin"},
            {"row_number":3,"employee_id":"E1001","display_name":"Alice Chen","system_role":"member"}
        ],
        "on_conflict":"update", "default_password":"unused-default",
    });
    let result: BulkImportUsersResult = server
        .post(path, &alice, &update)
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        (
            result.created_count,
            result.updated_count,
            result.skipped_count
        ),
        (0, 1, 0)
    );
    assert_eq!(result.failures[0].reason, "last_system_admin");
    let preserved = server.login("E1003", DEMO_PASSWORD).await.principal;
    assert_eq!(preserved.display_name, "Updated Bob");
    assert_eq!(preserved.manager_name, "Carol Lin");
    assert_eq!(
        server
            .login_response("E1003", "unused-default")
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert!(
        server
            .login("E1001", DEMO_PASSWORD)
            .await
            .capabilities
            .can_configure_system
    );
    assert!(
        server
            .state
            .audit_store
            .list_recent(Some("directory"), 10)
            .unwrap()
            .iter()
            .all(|record| record.decision == "bulk_import_users"
                && !record.reason.contains("batch-pass"))
    );
}

#[tokio::test]
async fn changing_a_password_keeps_the_current_session_and_revokes_other_devices() {
    let server = Server::new().await;
    let device_a = server.login("E1003", DEMO_PASSWORD).await;
    let device_b = server.login("E1003", DEMO_PASSWORD).await;
    let password_path = "/api/auth/me/password";
    let unsigned = server
        .client
        .post(format!("{}{password_path}", server.base))
        .header("X-EA-Principal", "usr_bob")
        .json(&json!({"current_password":DEMO_PASSWORD,"new_password":"next-pass"}))
        .send()
        .await
        .unwrap();
    assert_eq!(unsigned.status(), StatusCode::UNAUTHORIZED);
    for (old, new, code) in [
        ("bad-current", "next-pass", "invalid_current_password"),
        (DEMO_PASSWORD, "short", "invalid_new_password_length"),
        (DEMO_PASSWORD, DEMO_PASSWORD, "same_as_current_password"),
    ] {
        let response = server.password(&device_a, old, new).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(response.text().await.unwrap(), code);
    }
    let websocket = format!(
        "{}/ws/user?session_token={}",
        server.base.replacen("http", "ws", 1),
        device_b.session_token
    );
    let (mut stream, _) = tokio_tungstenite::connect_async(websocket).await.unwrap();
    assert!(stream.next().await.unwrap().unwrap().is_text());

    let result: Value = server
        .password(&device_a, DEMO_PASSWORD, "next-pass")
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result, json!({"ok":true,"revoked_other_sessions":1}));
    assert_eq!(
        server.get("/api/auth/me", &device_a).await.status(),
        StatusCode::OK
    );
    assert_eq!(
        server.get("/api/auth/me", &device_b).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let event = tokio::time::timeout(Duration::from_secs(3), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(event.to_text().unwrap().contains("password_changed"));
    assert!(matches!(
        tokio::time::timeout(Duration::from_secs(3), stream.next())
            .await
            .unwrap(),
        Some(Ok(Message::Close(_)))
    ));
    assert_eq!(
        server.login_response("E1003", DEMO_PASSWORD).await.status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        server.login("E1003", "next-pass").await.principal.id,
        "usr_bob"
    );
    let audit = server
        .state
        .audit_store
        .list_recent(Some("auth"), 10)
        .unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].decision, "change_own_password");
    let serialized = serde_json::to_string(&audit).unwrap();
    assert!(
        !serialized.contains("next-pass")
            && !serialized.contains(DEMO_PASSWORD)
            && !serialized.contains(&device_a.session_token)
    );
}

#[tokio::test]
async fn external_directory_auth_stays_read_only_after_session_refresh() {
    let server = Server::new().await;
    let external = server
        .state
        .agent_store
        .create_auth_session("usr_bob", false, "external_directory")
        .unwrap();
    let refreshed: AuthSessionInfo = server
        .get("/api/auth/me", &external)
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(refreshed.source, "external_directory");
    assert_eq!(
        server
            .password(&refreshed, DEMO_PASSWORD, "next-pass")
            .await
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        server.login("E1003", DEMO_PASSWORD).await.principal.id,
        "usr_bob"
    );
}

#[tokio::test]
async fn only_authenticated_system_admins_can_delete_team_bots() {
    let server = Server::new().await;
    let admin = server.login("E1001", DEMO_PASSWORD).await;
    let owner = server.login("E1002", DEMO_PASSWORD).await;
    let manager = server.login("E1003", DEMO_PASSWORD).await;
    let bot: AgentProfile = server.post("/api/agents", &owner, &json!({
        "kind":"team_bot", "name":"Retirement Fixture",
        "managers":[manager.principal.id], "visibility":"organization",
    })).await.error_for_status().unwrap().json().await.unwrap();
    let path = format!("/api/agents/{}", bot.id);
    let group: AgentProfile = server.post("/api/groups", &admin, &json!({
        "name":"Retirement Room",
        "member_agent_ids":[bot.id,"agt_team_release_steward"],
        "primary_agent_id":bot.id,
        "visibility":"organization"
    })).await.error_for_status().unwrap().json().await.unwrap();
    let session: ea_protocol::SessionMeta = server.post(&format!("{path}/sessions"), &owner, &json!({
        "title":"Keep this transcript",
    })).await.error_for_status().unwrap().json().await.unwrap();
    let routine = server.state.scheduler.create_full(
        "Bot routine".into(),
        session.cwd.clone(),
        "Prepare the weekly report".into(),
        ea_protocol::AgentMode::Execute,
        ea_protocol::RoutineTrigger::Interval { seconds: 600 },
        true,
        Some(bot.id.clone()),
        Some(owner.principal.id.clone()),
        Some(session.session_id.clone()),
        false,
    ).unwrap();
    server.state.agent_store.put_secret(
        &bot.id, "fixture", "", "example.test", "Authorization", "fixture-secret"
    ).unwrap();

    for caller in [&owner, &manager] {
        let response = server.client.delete(format!("{}{path}", server.base))
            .header("X-EA-Session-Token", &caller.session_token)
            .header("X-EA-Principal", &admin.principal.id).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    let forged = server.client.delete(format!("{}{path}", server.base))
        .header("X-EA-Principal", &admin.principal.id).send().await.unwrap();
    assert_eq!(forged.status(), StatusCode::UNAUTHORIZED);
    assert!(server.state.agent_store.get(&bot.id).unwrap().is_some());

    let response: Value = server.client.delete(format!("{}{path}", server.base))
        .header("X-EA-Session-Token", &admin.session_token)
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(response["deleted"], true);
    assert!(server.state.agent_store.get(&bot.id).unwrap().is_none());
    assert!(server.state.agent_store.list_secrets_redacted(&bot.id).unwrap().is_empty());
    assert!(server.state.session_store.get(&session.session_id).unwrap().is_some());
    assert!(server.state.ensure_session_loaded(&session.session_id).await.is_none());
    assert!(!server.state.scheduler.get(&routine.id).unwrap().unwrap().enabled);
    let group = server.state.agent_store.get(&group.id).unwrap().unwrap();
    assert!(!group.member_agent_ids.contains(&bot.id));
    assert_eq!(group.primary_agent_id.as_deref(), Some("agt_team_release_steward"));
}
