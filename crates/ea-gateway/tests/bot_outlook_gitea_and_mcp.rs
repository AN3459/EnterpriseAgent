use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Form, State};
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use ea_core::context::tool_definitions_for_session_with_filter;
use ea_gateway::{GatewayState, build_router};
use ea_llm::{
    LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk, ToolCallSpec,
    ToolDefinition,
};
use ea_protocol::{
    AgentKind, AgentProfile, Event, EventMsg, ProviderConfig, SessionMeta, SystemRole,
};
use reqwest::Client;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

const TEAM: &str = "agt_team_sec_fixer";
const BOB_TOKEN: &str = "bob-outlook-test-access-A111";
const ALICE_TOKEN: &str = "alice-outlook-test-access-B222";
const TEAM_TOKEN: &str = "sec-fixer-gitea-test-access-C333";
const APP_TOKEN: &str = "sec-fixer-outlook-app-test-access-D444";
const REFRESH: &str = "outlook-test-refresh-R555";

type Seen = Arc<Mutex<Vec<(Method, String, String)>>>;

async fn run(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{address}")
}

async fn seen_request(seen: &Seen, method: Method, uri: &Uri, headers: &HeaderMap) -> String {
    let auth = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("")
        .to_owned();
    seen.lock()
        .await
        .push((method, uri.path().to_owned(), auth.clone()));
    auth
}

async fn graph_graph_api(
    State(seen): State<Seen>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let auth = seen_request(&seen, method.clone(), &uri, &headers).await;
    let path = uri.path().replace("%40", "@");
    let principal = match (path.starts_with("/v1.0/me"), auth.strip_prefix("Bearer ")) {
        (true, Some(BOB_TOKEN)) => "bob",
        (true, Some(ALICE_TOKEN)) => "alice",
        (false, Some(APP_TOKEN))
            if path.starts_with("/v1.0/users/sec-fixer-bot@enterprise.local") =>
        {
            "sec-fixer-bot"
        }
        _ => return StatusCode::UNAUTHORIZED.into_response(),
    };
    if path.ends_with("/sendMail") && method == Method::POST {
        return StatusCode::ACCEPTED.into_response();
    }
    if path.ends_with("/messages") {
        return Json(
            json!({"value": [{"id":"m1", "subject":format!("{principal} inbox"), "isRead":false}]}),
        )
        .into_response();
    }
    if path.ends_with("/me") || path.ends_with("@enterprise.local") {
        return Json(
            json!({"mail":format!("{principal}@enterprise.local"), "displayName":principal}),
        )
        .into_response();
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn graph_token(Form(form): Form<std::collections::HashMap<String, String>>) -> Response {
    let token = match form.get("grant_type").map(String::as_str) {
        Some("client_credentials")
            if form
                .get("client_secret")
                .is_some_and(|secret| secret == "team-app-test-secret-X777") =>
        {
            APP_TOKEN
        }
        Some("refresh_token")
            if form
                .get("refresh_token")
                .is_some_and(|token| token == REFRESH) =>
        {
            BOB_TOKEN
        }
        Some("urn:ietf:params:oauth:grant-type:device_code")
            if form
                .get("device_code")
                .is_some_and(|code| code == "private-device-challenge") =>
        {
            BOB_TOKEN
        }
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    Json(json!({"access_token": token, "refresh_token": REFRESH, "expires_in":3600}))
        .into_response()
}

async fn graph_mock() -> (String, Seen) {
    let seen = Seen::default();
    let app = Router::new().route("/{tenant}/oauth2/v2.0/token", axum::routing::post(graph_token))
        .route("/{tenant}/oauth2/v2.0/devicecode", axum::routing::post(|| async {
            Json(json!({"device_code":"private-device-challenge", "user_code":"ABCD-EFGH",
                "verification_uri":"https://microsoft.com/devicelogin","expires_in":60,"interval":1}))
        }))
        .fallback(graph_graph_api).with_state(seen.clone());
    (run(app).await, seen)
}

async fn gitea_api(
    State(seen): State<Seen>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let auth = seen_request(&seen, method.clone(), &uri, &headers).await;
    if auth != format!("token {TEAM_TOKEN}") {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let data = match uri.path() {
        "/api/v1/user" => {
            json!({"login":"sec-fixer-bot","full_name":"Security Bot","email":"sec-fixer-bot@enterprise.local"})
        }
        "/api/v1/repos/security/demo/pulls" => json!([{"title":"Dependency upgrade","number":2}]),
        "/api/v1/repos/security/demo/pulls/2" => json!({"title":"Dependency upgrade","number":2}),
        "/api/v1/repos/security/demo/pulls/2/files" => json!([{"filename":"Cargo.toml"}]),
        "/api/v1/repos/security/demo/pulls/2.diff" => {
            return "diff --git a/Cargo.toml b/Cargo.toml".into_response();
        }
        "/api/v1/repos/security/demo/issues/2/comments" if method == Method::POST => {
            json!({"body":"Reviewed","user":{"login":"sec-fixer-bot"}})
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    Json(data).into_response()
}

#[derive(Default)]
struct ConnectorLlm {
    results: Mutex<Vec<String>>,
    contexts: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl LlmClient for ConnectorLlm {
    async fn complete_streaming(
        &self,
        _: &ProviderConfig,
        messages: &[LlmMessage],
        _: &[ToolDefinition],
        _: mpsc::UnboundedSender<StreamChunk>,
        _: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let mut calls = Vec::new();
        if let Some(i) = messages
            .iter()
            .rposition(|m| matches!(m, LlmMessage::User { .. }))
        {
            let LlmMessage::User { content, .. } = &messages[i] else {
                unreachable!()
            };
            if content.contains("CONNECTOR_") {
                let previous: Vec<_> = messages[i + 1..]
                    .iter()
                    .filter_map(|message| match message {
                        LlmMessage::Tool { content, .. } => Some(content.clone()),
                        _ => None,
                    })
                    .collect();
                if previous.is_empty() {
                    self.contexts
                        .lock()
                        .await
                        .push(serde_json::to_string(&messages[..=i]).unwrap());
                    let search = ToolCallSpec { id: uuid::Uuid::new_v4().to_string(), name: "search_tool".into(),
                        arguments: json!({"query":if content.contains("CONNECTOR_TEAM") || content.contains("CONNECTOR_PLAN") {"gitea"} else {"outlook"}}).to_string() };
                    calls.push(search);
                    let mut add = |name, args: Value| {
                        calls.push(ToolCallSpec {
                            id: uuid::Uuid::new_v4().to_string(),
                            name: "use_tool".into(),
                            arguments: json!({"tool_name":name, "arguments":args}).to_string(),
                        })
                    };
                    if content.contains("CONNECTOR_GROUP") {
                        add("outlook__list_messages", json!({}));
                    } else if content.contains("CONNECTOR_PLAN") {
                        add("gitea__list_pull_requests", json!({"repo":"demo"}));
                        add(
                            "gitea__create_pull_request",
                            json!({"repo":"demo","head":"work","base":"main","title":"Test"}),
                        );
                        add(
                            "outlook__send_email",
                            json!({"to":["reader@enterprise.local"],"subject":"Plan test","body":"No writes"}),
                        );
                    } else {
                        if content.contains("CONNECTOR_TEAM") {
                            add("gitea__get_pull_request", json!({"repo":"demo","index":2}));
                            add(
                                "gitea__comment_issue",
                                json!({"repo":"demo","index":2,"body":"Reviewed"}),
                            );
                        } else {
                            add("outlook__list_messages", json!({}));
                        }
                        add(
                            "outlook__send_email",
                            json!({"to":["reader@enterprise.local"],"subject":"Summary","body":"Test message"}),
                        );
                    }
                } else {
                    self.results.lock().await.extend(previous);
                }
            }
        }
        Ok(LlmResponse {
            content: "Connector test complete.".into(),
            reasoning_content: None,
            tool_calls: calls,
            usage: LlmUsage::default(),
        })
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    state: Arc<GatewayState>,
    llm: Arc<ConnectorLlm>,
    client: Client,
    base: String,
}

impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let llm = Arc::new(ConnectorLlm::default());
        let state =
            GatewayState::initialize_with_llm(dir.path().to_owned(), None, llm.clone()).unwrap();
        state.config.write().provider = ProviderConfig::mock_default();
        let base = run(build_router(state.clone())).await;
        Self {
            dir,
            state,
            llm,
            client: Client::new(),
            base,
        }
    }

    async fn token(&self, user: &str) -> String {
        let principal = self.state.agent_store.resolve_principal(user);
        let auth: ea_protocol::AuthSessionInfo = json_body(
            self.client.post(format!("{}/api/auth/login", self.base))
                .json(&json!({"employee_id": principal.employee_id, "password": "123456", "remember_me": false}))
        ).await;
        auth.session_token
    }

    fn request(&self, method: Method, path: &str, token: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base))
            .header("X-EA-Session-Token", token)
    }

    async fn boro(&self, token: &str) -> String {
        let agents: Vec<AgentProfile> =
            json_body(self.request(Method::GET, "/api/agents", token)).await;
        agents
            .into_iter()
            .find(|agent| agent.kind == AgentKind::Personal)
            .unwrap()
            .id
    }

    async fn upsert(&self, agent: &str, token: &str, request: Value) -> Value {
        json_body(
            self.request(
                Method::POST,
                &format!("/api/agents/{agent}/connectors"),
                token,
            )
            .json(&request),
        )
        .await
    }

    async fn session(&self, agent: &str, token: &str, mode: &str) -> SessionMeta {
        json_body(
            self.request(
                Method::POST,
                &format!("/api/agents/{agent}/sessions"),
                token,
            )
            .json(&json!({"mode":mode, "security":"auto_safe"})),
        )
        .await
    }

    async fn submit(&self, session: &str, token: &str, op: Value) {
        let response = self
            .request(
                Method::POST,
                &format!("/api/sessions/{session}/submit"),
                token,
            )
            .json(&json!({"id": uuid::Uuid::new_v4().to_string(), "session_id":session, "op":op}))
            .send()
            .await
            .unwrap();
        assert!(
            response.status().is_success(),
            "{:?}",
            response.text().await
        );
    }

    async fn turn(&self, session: &SessionMeta, token: &str, prompt: &str) {
        self.submit(
            &session.session_id,
            token,
            json!({"type":"user_turn","prompt":prompt}),
        )
        .await;
    }

    async fn wait_for(&self, session: &SessionMeta, check: impl Fn(&EventMsg) -> bool) -> EventMsg {
        let path = self
            .dir
            .path()
            .join("sessions")
            .join(&session.session_id)
            .join("rollout.jsonl");
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                if let Some(event) = ea_core::read_rollout_events_after(&path, 0)
                    .into_iter()
                    .find(|event: &Event| check(&event.msg))
                {
                    return event.msg;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "Expected event in {}: {:?}",
                session.session_id,
                ea_core::read_rollout_events_after(&path, 0)
            )
        })
    }
}

async fn json_body<T: serde::de::DeserializeOwned>(request: reqwest::RequestBuilder) -> T {
    let response = request.send().await.unwrap();
    let status = response.status();
    let body = response.text().await.unwrap();
    assert!(status.is_success(), "{status}: {body}");
    serde_json::from_str(&body).unwrap()
}

fn delegated(graph: &str, token: &str, expires: i64) -> Value {
    json!({"name":"outlook","spec":{
        "transport":"builtin_outlook","graph_base_url":format!("{graph}/v1.0"),
        "authority_base_url":graph,"pub_auth":{"mode":"delegated_oauth","tenant_id":"common",
            "client_id":"client","access_token":token,"refresh_token":REFRESH,"expires_at_ms":expires}
    }})
}

fn end(msg: &EventMsg) -> bool {
    matches!(msg, EventMsg::TurnCompleted { .. })
}

#[tokio::test]
async fn personal_boro_outlook_is_self_service_and_strictly_isolated_per_employee_e2e() {
    let fixture = Fixture::new().await;
    let bob = fixture.token("usr_bob").await;
    let alice = fixture.token("usr_alice").await;
    let bob_boro = fixture.boro(&bob).await;
    let alice_boro = fixture.boro(&alice).await;
    let bob_chat = fixture.session(&bob_boro, &bob, "execute").await;
    let (graph, seen) = graph_mock().await;
    let bob_status = fixture
        .upsert(&bob_boro, &bob, delegated(&graph, "expired-test-token", 1))
        .await;
    let alice_status = fixture
        .upsert(
            &alice_boro,
            &alice,
            delegated(&graph, ALICE_TOKEN, i64::MAX),
        )
        .await;
    assert_eq!(
        bob_status["server"]["account_identity"],
        "bob@enterprise.local"
    );
    assert_eq!(
        alice_status["server"]["account_identity"],
        "alice@enterprise.local"
    );
    assert_eq!(
        bob_status["server"]["spec"]["pub_auth"]["access_token"],
        "••••••••A111"
    );
    assert_eq!(
        bob_status["server"]["spec"]["pub_auth"]["refresh_token"],
        "••••••••R555"
    );

    for (agent, actor) in [(&bob_boro, &alice), (&alice_boro, &bob)] {
        assert_eq!(
            fixture
                .request(
                    Method::GET,
                    &format!("/api/agents/{agent}/connectors"),
                    actor
                )
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        fixture
            .client
            .get(format!("{}/api/agents/{bob_boro}/connectors", fixture.base))
            .header("X-EA-Principal", "usr_bob")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    // A supplied ID cannot overwrite a record in another scope.
    let mut malicious = delegated(&graph, BOB_TOKEN, i64::MAX);
    malicious["id"] = alice_status["server"]["id"].clone();
    assert_eq!(
        fixture
            .request(
                Method::POST,
                &format!("/api/agents/{bob_boro}/connectors"),
                &bob
            )
            .json(&malicious)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    // A masked edit preserves the persisted rotated token.
    let saved = fixture
        .upsert(&bob_boro, &bob, bob_status["server"].clone())
        .await;
    assert_eq!(
        saved["server"]["spec"]["pub_auth"]["access_token"],
        "••••••••A111"
    );

    let challenge: Value = json_body(fixture.request(Method::POST, &format!("/api/agents/{bob_boro}/connectors/outlook/device-code"), &bob)
        .json(&json!({"client_id":"client", "graph_base_url":format!("{graph}/v1.0"),"authority_base_url":graph,"require_write_approval":false}))).await;
    assert_eq!(challenge["user_code"], "ABCD-EFGH");
    assert!(!challenge.to_string().contains("private-device-challenge"));
    tokio::time::sleep(Duration::from_millis(1050)).await;
    let polled: Value = json_body(
        fixture
            .request(
                Method::POST,
                &format!("/api/agents/{bob_boro}/connectors/outlook/device-poll"),
                &bob,
            )
            .json(&json!({"challenge_id":challenge["challenge_id"]})),
    )
    .await;
    assert_eq!(polled["state"], "authorized");
    assert_eq!(
        polled["status"]["server"]["account_identity"],
        "bob@enterprise.local"
    );

    fixture.turn(&bob_chat, &bob, "CONNECTOR_BOB").await;
    fixture.wait_for(&bob_chat, end).await;
    let alice_chat = fixture.session(&alice_boro, &alice, "execute").await;
    fixture.turn(&alice_chat, &alice, "CONNECTOR_ALICE").await;
    fixture.wait_for(&alice_chat, end).await;
    let group: AgentProfile = json_body(fixture.request(Method::POST, "/api/groups", &alice).json(
        &json!({
            "name":"Outlook isolation","member_agent_ids":[alice_boro, TEAM],
            "primary_agent_id":alice_boro,"human_member_ids":["usr_alice", "usr_bob"]
        }),
    ))
    .await;
    let room = fixture.session(&group.id, &bob, "execute").await;
    fixture.turn(&room, &bob, "CONNECTOR_GROUP").await;
    fixture.wait_for(&room, |msg| matches!(msg, EventMsg::TurnCompleted {turn_id, ..} if turn_id.starts_with("gturn_"))).await;

    let results = fixture.llm.results.lock().await.join("\n");
    assert!(results.contains("bob inbox") && results.contains("alice inbox"));
    assert!(results.contains("MCP tool not connected"));
    assert!(
        fixture
            .llm
            .results
            .lock()
            .await
            .iter()
            .any(|result| result.trim() == "[]")
    );
    let contexts = fixture.llm.contexts.lock().await.join("\n");
    assert!(
        contexts.contains("live_integrations_synced") && contexts.contains("bob@enterprise.local")
    );
    assert!(
        !contexts.contains(BOB_TOKEN)
            && !contexts.contains(ALICE_TOKEN)
            && !contexts.contains(REFRESH)
    );
    let seen = seen.lock().await;
    let mail: Vec<_> = seen
        .iter()
        .filter(|(_, path, _)| path.ends_with("/messages") || path.ends_with("/sendMail"))
        .collect();
    for token in [BOB_TOKEN, ALICE_TOKEN] {
        assert_eq!(
            mail.iter()
                .filter(|(_, _, auth)| *auth == format!("Bearer {token}"))
                .count(),
            2
        );
    }
    assert_eq!(mail.len(), 4);
}

#[tokio::test]
async fn gitea_public_version_and_authenticated_account_checks_are_distinct() {
    let fixture = Fixture::new().await;
    let alice = fixture.token("usr_alice").await;
    let mock = run(
        Router::new()
            .route("/forge/api/v1/version", axum::routing::get(|| async {
                Json(json!({"version": "1.26.0"}))
            }))
            .route("/forge/api/v1/user", axum::routing::get(|headers: HeaderMap| async move {
                let auth = headers.get("authorization").and_then(|value| value.to_str().ok());
                match auth {
                    Some("token no-user-scope-token") =>
                        (StatusCode::FORBIDDEN, "upstream text includes no-user-scope-token").into_response(),
                    Some("token sign-in-proxy-token") =>
                        (StatusCode::FOUND, [("location", "/forge/login")]).into_response(),
                    Some("token html-response-token") =>
                        axum::response::Html("<html>html-response-token</html>").into_response(),
                    Some("token bad-gateway-token") => StatusCode::BAD_GATEWAY.into_response(),
                    Some(header) if header == format!("token {TEAM_TOKEN}") =>
                        Json(json!({"login":"sec-fixer-bot","email":"bot@enterprise.local"})).into_response(),
                    _ => StatusCode::UNAUTHORIZED.into_response(),
                }
            })),
    ).await;
    let version: Value = json_body(fixture.client.get(format!("{mock}/forge/api/v1/version"))).await;
    assert_eq!(version["version"], "1.26.0");

    let route = format!("/api/agents/{TEAM}/connectors");
    let mut id = None;
    for (token, path, expected) in [
        ("invalid-credential-token", "/forge/api/v1/version", "gitea_account_http_401"),
        ("no-user-scope-token", "/forge/api/v1/", "gitea_account_http_403"),
        ("sign-in-proxy-token", "/forge", "gitea_account_http_302"),
        ("html-response-token", "/forge", "gitea_account_invalid_profile"),
        ("bad-gateway-token", "/forge", "gitea_account_http_502"),
        ("wrong-subdirectory-token", "/elsewhere", "gitea_account_http_404"),
    ] {
        let saved: Value = json_body(fixture.request(Method::POST, &route, &alice).json(&json!({
            "id": id, "name": "gitea",
            "spec": { "transport": "builtin_gitea", "base_url": format!("{mock}{path}"),
                "access_token": token, "require_write_approval": true }
        }))).await;
        assert_eq!(saved["connected"], false);
        assert_eq!(saved["error"], expected);
        assert!(!saved.to_string().contains(token));
        let connector_id = saved["server"]["id"].as_str().unwrap();
        let probe: Value = json_body(fixture.request(Method::POST, &format!("{route}/{connector_id}/test"), &alice)).await;
        assert_eq!(probe["status"]["error"], expected);
        assert!(!probe.to_string().contains(token));
        id = Some(connector_id.to_owned());
    }
    let saved: Value = json_body(fixture.request(Method::POST, &route, &alice).json(&json!({
        "id": id, "name": "gitea",
        "spec": { "transport": "builtin_gitea", "base_url": format!("{mock}/forge/api/v1/user"),
            "access_token": format!(" {TEAM_TOKEN} "), "require_write_approval": true }
    }))).await;
    assert_eq!(saved["connected"], true);
    assert_eq!(saved["server"]["account_identity"], "@sec-fixer-bot (bot@enterprise.local)");
    assert_eq!(fixture.state.mcp_hub.gitea_git_credentials(TEAM).unwrap().base_url, format!("{mock}/forge"));
    assert!(!saved.to_string().contains(TEAM_TOKEN));
}

#[tokio::test]
async fn team_bot_outlook_and_gitea_act_as_independent_employee_and_enforce_admin_rbac_e2e() {
    let fixture = Fixture::new().await;
    let mut carol = fixture.state.agent_store.resolve_principal("usr_carol");
    carol.system_role = SystemRole::Member;
    fixture.state.agent_store.upsert_principal(&carol).unwrap();
    let mut team = fixture.state.agent_store.get(TEAM).unwrap().unwrap();
    team.managers = vec![carol.id.clone()];
    fixture.state.agent_store.upsert(&team).unwrap();
    let carol = fixture.token("usr_carol").await;
    let bob = fixture.token("usr_bob").await;
    let alice = fixture.token("usr_alice").await;
    let (graph, graph_seen) = graph_mock().await;
    let gitea_seen = Seen::default();
    let gitea = run(Router::new()
        .fallback(gitea_api)
        .with_state(gitea_seen.clone()))
    .await;
    let mailbox = json!({"name":"outlook","spec":{
        "transport":"builtin_outlook","graph_base_url":format!("{graph}/v1.0"),"authority_base_url":graph,
        "pub_auth":{"mode":"client_credentials","tenant_id":"tenant","client_id":"client","client_secret":"team-app-test-secret-X777",
            "mailbox_email":"sec-fixer-bot@enterprise.local"}
    }});
    let git = json!({"name":"gitea","spec":{"transport":"builtin_gitea","base_url":gitea,
        "access_token":TEAM_TOKEN,"default_owner":"security","require_write_approval":true}});
    let route = format!("/api/agents/{TEAM}/connectors");
    // A published Bot collaborator cannot modify any transport.
    for request in [
        &mailbox,
        &git,
        &json!({"name":"custom","spec":{"transport":"http","url":"https://example.com/mcp"}}),
    ] {
        assert_eq!(
            fixture
                .request(Method::POST, &route, &bob)
                .json(request)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    let outlook = fixture.upsert(TEAM, &alice, mailbox).await;
    let gitea = fixture.upsert(TEAM, &carol, git).await;
    for (status, account, count) in [
        (outlook, "sec-fixer-bot@enterprise.local", 7),
        (gitea, "@sec-fixer-bot (sec-fixer-bot@enterprise.local)", 13),
    ] {
        let id = status["server"]["id"].as_str().unwrap();
        let tested: Value =
            json_body(fixture.request(Method::POST, &format!("{route}/{id}/test"), &carol)).await;
        assert_eq!(tested["status"]["server"]["account_identity"], account);
        assert_eq!(tested["status"]["tools"].as_array().unwrap().len(), count);
        assert_eq!(
            fixture
                .request(Method::POST, &format!("{route}/{id}/test"), &bob)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            fixture
                .request(Method::DELETE, &format!("{route}/{id}"), &bob)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    let read: Value = json_body(fixture.request(Method::GET, &route, &bob)).await;
    assert_eq!(read["can_configure"], false);
    let records = read["connectors"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert!(
        records
            .iter()
            .all(|record| record["server"].get("spec").is_none())
    );
    let manage: Value = json_body(fixture.request(Method::GET, &route, &carol)).await;
    assert_eq!(manage["can_configure"], true);
    assert!(
        manage.to_string().contains("••••••••C333") && !manage.to_string().contains(TEAM_TOKEN)
    );

    let execute = fixture.session(TEAM, &bob, "execute").await;
    fixture.turn(&execute, &bob, "CONNECTOR_TEAM").await;
    let approval = fixture
        .wait_for(&execute, |msg| {
            matches!(msg, EventMsg::ApprovalRequired { .. })
        })
        .await;
    let EventMsg::ApprovalRequired {
        approval_id,
        detail,
        ..
    } = approval
    else {
        unreachable!()
    };
    assert!(detail.contains("@sec-fixer-bot") && detail.contains("gitea__comment_issue"));
    assert!(
        !gitea_seen
            .lock()
            .await
            .iter()
            .any(|(method, _, _)| *method == Method::POST)
    );
    fixture.submit(&execute.session_id, &carol, json!({"type":"approval_decision","approval_id":approval_id,"decision":{"kind":"approve_once"}})).await;
    fixture.wait_for(&execute, end).await;

    let plan = fixture.session(TEAM, &bob, "plan").await;
    fixture.turn(&plan, &bob, "CONNECTOR_PLAN").await;
    fixture.wait_for(&plan, end).await;
    let results = fixture.llm.results.lock().await.join("\n");
    assert!(
        results.contains("diff --git")
            && results.contains("Reviewed")
            && results.contains("Dependency upgrade")
    );
    assert_eq!(results.matches("read-only Plan Mode").count(), 2);
    assert!(!results.contains(TEAM_TOKEN) && !results.contains(APP_TOKEN));
    let gitea_seen = gitea_seen.lock().await;
    assert_eq!(
        gitea_seen
            .iter()
            .filter(|(meth, _, _)| *meth == Method::POST)
            .count(),
        1
    );
    assert!(
        gitea_seen
            .iter()
            .all(|(_, _, auth)| *auth == format!("token {TEAM_TOKEN}"))
    );
    let graph_seen = graph_seen.lock().await;
    assert_eq!(
        graph_seen
            .iter()
            .filter(|(meth, _, _)| *meth == Method::POST)
            .count(),
        1
    );
    assert!(
        graph_seen
            .iter()
            .all(|(_, path, auth)| path.contains("sec-fixer-bot")
                && *auth == format!("Bearer {APP_TOKEN}"))
    );
}

#[tokio::test]
async fn smart_mcp_snippet_parser_and_block_zero_invariance_e2e() {
    let fixture = Fixture::new().await;
    let bob = fixture.token("usr_bob").await;
    let alice = fixture.token("usr_alice").await;
    let agent = fixture.boro(&bob).await;
    let hub = &fixture.state.mcp_hub;
    let before = serde_json::to_vec(&tool_definitions_for_session_with_filter(None, None)).unwrap();
    let (graph, _) = graph_mock().await;
    fixture
        .upsert(&agent, &bob, delegated(&graph, BOB_TOKEN, i64::MAX))
        .await;
    let gitea = run(Router::new()
        .fallback(gitea_api)
        .with_state(Seen::default()))
    .await;
    fixture.upsert(TEAM, &alice, json!({"name":"gitea","spec":{"transport":"builtin_gitea","base_url":gitea,"access_token":TEAM_TOKEN}})).await;

    for (snippet, name, transport) in [
        (
            r#"{"mcpServers":{"docs":{"command":"npx","args":["-y","example"],"env":{"API_KEY":"test-key-Z999"}}}}"#,
            "docs",
            "stdio",
        ),
        (
            r#"{"name":"http-dev","url":"https://example.com/mcp","headers":{"Authorization":"Bearer test-auth-Y555"}}"#,
            "http-dev",
            "http",
        ),
        (
            "npx -y @modelcontextprotocol/server-filesystem '/tmp/Team Docs'",
            "server-filesystem",
            "stdio",
        ),
        ("https://mcp.internal/mcp", "mcp_internal", "http"),
    ] {
        let parsed: Value = json_body(
            fixture
                .request(Method::POST, "/api/mcp/parse-snippet", &bob)
                .json(&json!({"snippet":snippet})),
        )
        .await;
        let parsed = &parsed["servers"][0];
        assert_eq!(parsed["name"], name);
        assert_eq!(parsed["spec"]["transport"], transport);
        if name == "docs" {
            assert_eq!(parsed["sensitive_fields"], json!(["env.API_KEY"]));
            assert_eq!(parsed["spec"]["env"]["API_KEY"], "••••••••Z999");
        }
        if name == "server-filesystem" {
            assert_eq!(parsed["spec"]["args"][2], "/tmp/Team Docs");
        }
        let mut imported = parsed.clone();
        imported["enabled"] = json!(false);
        fixture.upsert(&agent, &bob, imported).await;
    }
    let filter = [
        String::from("outlook"),
        String::from("gitea"),
        String::from("docs"),
    ];
    let after = serde_json::to_vec(&tool_definitions_for_session_with_filter(
        Some(hub),
        Some(&filter),
    ))
    .unwrap();
    assert_eq!(before, after);
    let global: Value = json_body(fixture.request(Method::GET, "/api/mcp/servers", &alice)).await;
    assert!(
        global
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["server"].get("owner_agent_id").is_none())
    );
    assert_eq!(
        fixture
            .request(Method::POST, "/api/mcp/servers", &alice)
            .json(&delegated(&graph, ALICE_TOKEN, i64::MAX))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST,
    );
}
