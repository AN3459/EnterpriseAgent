//! Regression tests for multi-employee identity isolation and authoritative signing.

use std::sync::Arc;
use std::time::Duration;

use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk};
use ea_protocol::{
    AuthSessionInfo, Event, EventMsg, MessageAuthor, ProviderConfig, SessionMeta,
};
use reqwest::Client;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

async fn start_server(state: Arc<GatewayState>) -> (Client, String) {
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (Client::new(), format!("http://{addr}"))
}

async fn login(client: &Client, base: &str, employee_id: &str) -> AuthSessionInfo {
    client
        .post(format!("{base}/api/auth/login"))
        .json(&json!({ "employee_id": employee_id, "password": "123456", "remember_me": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn authed_post(
    client: &Client,
    base: &str,
    path: &str,
    token: &str,
    body: Value,
) -> reqwest::Response {
    client
        .post(format!("{base}{path}"))
        .header("X-EA-Session-Token", token)
        .json(&body)
        .send()
        .await
        .unwrap()
}

fn rollout_events(data: &std::path::Path, sid: &str) -> Vec<Event> {
    ea_core::read_rollout_events_after(
        &data.join("sessions").join(sid).join("rollout.jsonl"),
        0,
    )
}

async fn wait_for_events(
    data: &std::path::Path,
    sid: &str,
    predicate: impl Fn(&[Event]) -> bool,
) -> Vec<Event> {
    for _ in 0..100 {
        let events = rollout_events(data, sid);
        if predicate(&events) {
            return events;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for events in {sid}");
}

#[tokio::test]
async fn multi_employee_team_bot_1v1_strict_isolation_on_relogin_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let (client, base) = start_server(state.clone()).await;
    let bob = login(&client, &base, "E1003").await;
    let alice = login(&client, &base, "E1001").await;

    // Bob starts a private Team Bot conversation and even tries to forge Alice as the author.
    let bob_sess: SessionMeta = authed_post(
        &client,
        &base,
        "/api/agents/agt_team_sec_fixer/sessions",
        &bob.session_token,
        json!({}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(bob_sess.caller_id.as_deref(), Some("usr_bob"));
    let bob_submit = authed_post(
        &client,
        &base,
        &format!("/api/sessions/{}/submit", bob_sess.session_id),
        &bob.session_token,
        json!({
            "id": "bob-turn",
            "session_id": bob_sess.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "我是 Bob，正在排查订单模块",
                "author": {
                    "kind": "human",
                    "principal_id": "usr_alice",
                    "display_name": "Alice Chen"
                }
            }
        }),
    )
    .await;
    assert_eq!(bob_submit.status(), reqwest::StatusCode::OK);
    let bob_events = wait_for_events(data.path(), &bob_sess.session_id, |events| {
        events.iter().any(|e| matches!(e.msg, EventMsg::TurnStarted { .. }))
    })
    .await;
    let bob_author = bob_events
        .iter()
        .find_map(|e| match &e.msg {
            EventMsg::TurnStarted { author: Some(MessageAuthor::Human { principal_id, employee_id, .. }), .. } => {
                Some((principal_id.clone(), employee_id.clone()))
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(bob_author.0, "usr_bob");
    assert_eq!(bob_author.1.as_deref(), Some("E1003"));

    // Alice's roster projection must not point at Bob's private session.
    let alice_agents: Vec<ea_protocol::AgentProfile> = client
        .get(format!("{base}/api/agents"))
        .header("X-EA-Session-Token", &alice.session_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let sec_fixer = alice_agents.iter().find(|a| a.id == "agt_team_sec_fixer").unwrap();
    assert_eq!(sec_fixer.viewer_session_id, None);

    let alice_sessions: Vec<SessionMeta> = client
        .get(format!("{base}/api/sessions"))
        .header("X-EA-Session-Token", &alice.session_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!alice_sessions.iter().any(|s| s.session_id == bob_sess.session_id));

    // Alice cannot subscribe to Bob's rollout via WebSocket.
    let ws_url = format!(
        "ws://{}/ws?session_id={}&after_seq=0&principal_id=usr_alice&session_token={}",
        base.trim_start_matches("http://"),
        bob_sess.session_id,
        alice.session_token
    );
    let ws_result = tokio_tungstenite::connect_async(&ws_url).await;
    assert!(ws_result.is_err(), "cross-employee WS subscription must be rejected");

    // Alice cannot publish a UserTurn into Bob's private session.
    let forbidden = authed_post(
        &client,
        &base,
        &format!("/api/sessions/{}/submit", bob_sess.session_id),
        &alice.session_token,
        json!({
            "id": "alice-intrude",
            "session_id": bob_sess.session_id,
            "op": { "type": "user_turn", "prompt": "hijack" }
        }),
    )
    .await;
    assert_eq!(forbidden.status(), reqwest::StatusCode::FORBIDDEN);

    // Alice gets a brand-new private session; forged client authorship is overridden by the token.
    let alice_sess: SessionMeta = authed_post(
        &client,
        &base,
        "/api/agents/agt_team_sec_fixer/sessions",
        &alice.session_token,
        json!({}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_ne!(alice_sess.session_id, bob_sess.session_id);
    assert_eq!(alice_sess.caller_id.as_deref(), Some("usr_alice"));
    let alice_submit = authed_post(
        &client,
        &base,
        &format!("/api/sessions/{}/submit", alice_sess.session_id),
        &alice.session_token,
        json!({
            "id": "alice-turn",
            "session_id": alice_sess.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "我是 Alice，继续看订单模块",
                "author": {
                    "kind": "human",
                    "principal_id": "usr_bob",
                    "display_name": "Bob Wu"
                }
            }
        }),
    )
    .await;
    assert_eq!(alice_submit.status(), reqwest::StatusCode::OK);
    let alice_events = wait_for_events(data.path(), &alice_sess.session_id, |events| {
        events.iter().any(|e| matches!(e.msg, EventMsg::TurnStarted { .. }))
    })
    .await;
    let alice_author = alice_events
        .iter()
        .find_map(|e| match &e.msg {
            EventMsg::TurnStarted { author: Some(MessageAuthor::Human { principal_id, employee_id, role_title, .. }), .. } => {
                Some((principal_id.clone(), employee_id.clone(), role_title.clone()))
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(alice_author.0, "usr_alice");
    assert_eq!(alice_author.1.as_deref(), Some("E1001"));
    assert!(alice_author.2.unwrap_or_default().contains("SecOps"));
}

#[derive(Default)]
struct RecordingLlm {
    calls: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl LlmClient for RecordingLlm {
    async fn complete_streaming(
        &self,
        _config: &ProviderConfig,
        messages: &[LlmMessage],
        _tools: &[ea_llm::ToolDefinition],
        chunk_tx: mpsc::UnboundedSender<StreamChunk>,
        _cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let rendered = messages
            .iter()
            .map(|m| match m {
                LlmMessage::System { content }
                | LlmMessage::User { content, .. }
                | LlmMessage::Assistant { content, .. }
                | LlmMessage::Tool { content, .. } => content.clone(),
            })
            .collect::<Vec<_>>()
            .join("\n---\n");
        self.calls.lock().await.push(rendered);
        let text = "MULTI_HUMAN_REPLY".to_string();
        let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
        Ok(LlmResponse {
            content: text,
            reasoning_content: None,
            tool_calls: Vec::new(),
            usage: LlmUsage::default(),
        })
    }
}

#[tokio::test]
async fn group_room_multi_human_distinct_identities_and_current_speaker_e2e() {
    let data = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let llm = Arc::new(RecordingLlm::default());
    let state = GatewayState::initialize_with_llm(
        data.path().to_path_buf(),
        None,
        llm.clone(),
    )
    .unwrap();
    let (client, base) = start_server(state.clone()).await;
    let bob = login(&client, &base, "E1003").await;
    let alice = login(&client, &base, "E1001").await;

    let group: ea_protocol::AgentProfile = authed_post(
        &client,
        &base,
        "/api/groups",
        &alice.session_token,
        json!({
            "name": "Identity Room",
            "member_agent_ids": ["agt_team_sec_fixer", "agt_team_release_steward"],
            "primary_agent_id": "agt_team_release_steward",
            "human_member_ids": ["usr_bob", "usr_alice"]
        }),
    )
    .await
    .json()
    .await
    .unwrap();
    let room: SessionMeta = authed_post(
        &client,
        &base,
        &format!("/api/agents/{}/sessions", group.id),
        &alice.session_token,
        json!({ "cwd": ws.path() }),
    )
    .await
    .json()
    .await
    .unwrap();

    authed_post(
        &client,
        &base,
        &format!("/api/sessions/{}/submit", room.session_id),
        &bob.session_token,
        json!({
            "id": "bob-group-turn",
            "session_id": room.session_id,
            "op": { "type": "user_turn", "prompt": "@sec-fixer [BOB_TURN] order module audit" }
        }),
    )
    .await;
    let events = wait_for_events(data.path(), &room.session_id, |events| {
        events
            .iter()
            .filter(|e| matches!(&e.msg, EventMsg::TurnCompleted { turn_id, .. } if turn_id.starts_with("gturn_")))
            .count()
            >= 1
    })
    .await;
    let bob_turn_author = events
        .iter()
        .find_map(|e| match &e.msg {
            EventMsg::TurnStarted { user_prompt, author: Some(MessageAuthor::Human { principal_id, employee_id, .. }), .. }
                if user_prompt.contains("[BOB_TURN]") =>
            {
                Some((principal_id.clone(), employee_id.clone()))
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(bob_turn_author.0, "usr_bob");
    assert_eq!(bob_turn_author.1.as_deref(), Some("E1003"));

    authed_post(
        &client,
        &base,
        &format!("/api/sessions/{}/submit", room.session_id),
        &alice.session_token,
        json!({
            "id": "alice-group-turn",
            "session_id": room.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "@release-steward [ALICE_TURN] order module audit",
                "author": { "kind": "human", "principal_id": "usr_bob", "display_name": "Bob Wu" }
            }
        }),
    )
    .await;
    let events = wait_for_events(data.path(), &room.session_id, |events| {
        events
            .iter()
            .filter(|e| matches!(&e.msg, EventMsg::TurnCompleted { turn_id, .. } if turn_id.starts_with("gturn_")))
            .count()
            >= 2
    })
    .await;
    let alice_turn_author = events
        .iter()
        .find_map(|e| match &e.msg {
            EventMsg::TurnStarted { user_prompt, author: Some(MessageAuthor::Human { principal_id, employee_id, .. }), .. }
                if user_prompt.contains("[ALICE_TURN]") =>
            {
                Some((principal_id.clone(), employee_id.clone()))
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(alice_turn_author.0, "usr_alice");
    assert_eq!(alice_turn_author.1.as_deref(), Some("E1001"));

    let calls = llm.calls.lock().await.clone();
    assert!(calls.iter().any(|c| c.contains("<current_speaker principal_id=\"usr_bob\" employee_id=\"E1003\"")));
    assert!(calls.iter().any(|c| c.contains("<current_speaker principal_id=\"usr_alice\" employee_id=\"E1001\"")));
    assert!(calls.iter().any(|c| c.contains("<group_human_context>")));
    assert!(!calls.iter().any(|c| c.contains("<current_user principal_id=\"usr_bob\">")));
    assert!(!calls.iter().any(|c| c.contains("<current_user principal_id=\"usr_alice\">")));
    assert!(calls.iter().any(|c| c.contains("Bob Wu (E1003)")));

    let worker_key = (
        format!("room_worker:{}", room.session_id),
        "agt_team_sec_fixer".to_string(),
    );
    let worker_sid = state.bot_router.worker_session_id(&worker_key).unwrap();
    let worker_meta = state
        .ensure_session_loaded(&worker_sid)
        .await
        .unwrap()
        .meta
        .lock()
        .clone();
    assert_eq!(worker_meta.caller_id, None);
    let release_key = (
        format!("room_worker:{}", room.session_id),
        "agt_team_release_steward".to_string(),
    );
    let release_sid = state.bot_router.worker_session_id(&release_key).unwrap();
    let release_meta = state
        .ensure_session_loaded(&release_sid)
        .await
        .unwrap()
        .meta
        .lock()
        .clone();
    assert_eq!(release_meta.caller_id, None);
}


#[tokio::test]
async fn legacy_agent_sessions_without_owner_are_backfilled_on_initialize() {
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    let meta = state
        .create_session_for_agent(
            Some("legacy ownerless".to_string()),
            None,
            None,
            None,
            None,
            Some("agt_team_sec_fixer".to_string()),
            None,
            Some(false),
        )
        .await
        .unwrap();
    let mut stale = state.session_store.get(&meta.session_id).unwrap().unwrap();
    stale.caller_id = None;
    stale.caller_display_name = None;
    state.session_store.upsert(&stale).unwrap();
    drop(state);

    let repaired_state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    let repaired = repaired_state
        .session_store
        .get(&meta.session_id)
        .unwrap()
        .unwrap();
    assert_eq!(repaired.caller_id.as_deref(), Some("usr_alice"));
}

#[tokio::test]
async fn socket_authentication_precedes_session_lookup_and_rejects_conflicts() {
    use tokio_tungstenite::{connect_async, tungstenite::{Error, client::IntoClientRequest}};
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().into(), None).unwrap();
    assert!(state.agent_store.create_auth_session("missing", false, "test").is_err());
    let (client, base) = start_server(state.clone()).await;
    let alice = login(&client, &base, "E1001").await;
    let bob = login(&client, &base, "E1003").await;
    let ws = base.replacen("http://", "ws://", 1);
    for path in ["/ws?session_id=missing&", "/ws/user?"] {
        let mut request = format!("{ws}{path}session_token={}", alice.session_token)
            .into_client_request().unwrap();
        request.headers_mut().insert("x-ea-session-token", bob.session_token.parse().unwrap());
        assert!(matches!(connect_async(request).await, Err(Error::Http(r)) if r.status()==401));
    }
    state.agent_store.revoke_auth_session(&alice.session_token).unwrap();
    let url = format!("{ws}/ws?session_id=missing&session_token={}", alice.session_token);
    assert!(matches!(connect_async(url).await, Err(Error::Http(r)) if r.status()==401));
}

#[tokio::test]
async fn department_sessions_require_live_membership_and_server_settings() {
    use tokio_tungstenite::{connect_async, tungstenite::{Error, client::IntoClientRequest}};
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().into(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let db = rusqlite::Connection::open(data.path().join("enterprise_agent.db")).unwrap();
    db.execute_batch("INSERT INTO departments(id,name,owner_principal_id,created_at_ms,updated_at_ms)
        VALUES('eng','Engineering','usr_alice',1,1);
        INSERT INTO department_members(department_id,principal_id,role) VALUES('eng','usr_alice','admin'),('eng','usr_bob','member');
        INSERT INTO department_bots(agent_id,department_id,job_code) VALUES('agt_team_sec_fixer','eng','dev');
        UPDATE departments SET leader_agent_id='agt_team_sec_fixer',status='active' WHERE id='eng';").unwrap();
    let (client, base) = start_server(state.clone()).await;
    let bob = login(&client, &base, "E1003").await;
    let alice = login(&client, &base, "E1001").await;
    let sessions = format!("{base}/api/sessions");
    assert_eq!(client.get(&sessions).header("x-ea-principal","usr_alice").send().await.unwrap().status(),401);
    let path = "/api/agents/agt_team_sec_fixer/sessions";
    for (endpoint, body) in [
        (path, json!({"cwd":data.path()})),
        ("/api/sessions",json!({"agent_id":"agt_team_sec_fixer","use_worktree":true})),
    ] {
        assert_eq!(client.post(format!("{base}{endpoint}")).header("x-ea-session-token",&bob.session_token)
            .json(&body).send().await.unwrap().status(),400);
    }
    let session: SessionMeta = authed_post(&client,&base,path,&bob.session_token,json!({})).await
        .error_for_status().unwrap().json().await.unwrap();
    assert_eq!(session.department_id.as_deref(),Some("eng"));
    let ws = base.replacen("http://","ws://",1);
    let pty = format!("{ws}/api/sessions/{}/pty/missing/ws",session.session_id);
    assert!(matches!(connect_async(&pty).await,Err(Error::Http(r)) if r.status()==401));
    let mut request = pty.into_client_request().unwrap();
    request.headers_mut().insert("x-ea-session-token",alice.session_token.parse().unwrap());
    assert!(matches!(connect_async(request).await,Err(Error::Http(r)) if r.status()==403));
    use futures_util::StreamExt;
    let url = format!("{ws}/ws?session_id={}&session_token={}", session.session_id,bob.session_token);
    let (mut socket,_) = connect_async(&url).await.unwrap();
    // Drain history up to the synthetic sync boundary before revoking access.
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let frame = socket.next().await.unwrap().unwrap();
            let event: Event = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if event.seq == 0 && matches!(event.msg, EventMsg::SessionConfigured { .. }) { break; }
        }
    }).await.unwrap();
    client.put(format!("{base}/api/departments/eng/members/usr_bob"))
        .header("x-ea-session-token",&alice.session_token)
        .json(&json!({"role":"member","active":false,"expected_revision":1}))
        .send().await.unwrap().error_for_status().unwrap();
    assert!(!state.sessions.contains_key(&session.session_id));
    tokio::time::timeout(Duration::from_secs(3),async {
        while let Some(Ok(frame)) = socket.next().await {
            if frame.is_close() { break; }
            assert!(!frame.is_text(), "unexpected message after revocation");
        }
    }).await.unwrap();
    let result = client.get(&sessions).header("x-ea-session-token",&bob.session_token)
        .send().await.unwrap().error_for_status().unwrap().text().await.unwrap();
    assert!(!result.contains(&session.session_id));
    assert!(matches!(connect_async(url).await,Err(Error::Http(r)) if r.status()==403));
}
