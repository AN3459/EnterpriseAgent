use std::sync::Arc;

use axum::Router;
use ea_gateway::{GatewayState, build_router};
use ea_protocol::{AgentMode, EventMsg, Op, Submission};
use reqwest::Client;
use serde_json::{Value, json};
use tempfile::TempDir;

async fn spawn_test_server(
    data_dir: &TempDir,
    auth_token: Option<&str>,
) -> (Arc<GatewayState>, String) {
    let state = GatewayState::initialize(
        data_dir.path().to_path_buf(),
        auth_token.map(|s| s.to_string()),
    )
    .expect("gateway init");
    let router: Router = build_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (state, format!("http://{addr}"))
}

async fn login(client: &Client, base: &str, gateway_token: Option<&str>, employee_id: &str) -> String {
    let mut req = client.post(format!("{base}/api/auth/login"));
    if let Some(tok) = gateway_token {
        req = req.bearer_auth(tok);
    }
    let resp: Value = req
        .json(&json!({
            "employee_id": employee_id,
            "password": "123456",
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    resp["session_token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn readiness_and_drain_gate_turns_and_workflows_while_preserving_reads_and_interrupt() {
    let dir = tempfile::tempdir().unwrap();
    let gw_tok = "gw-secret-tok";
    let (state, base) = spawn_test_server(&dir, Some(gw_tok)).await;
    let client = Client::builder().no_proxy().build().unwrap();

    let alice_tok = login(&client, &base, Some(gw_tok), "E1001").await;
    let bob_tok = login(&client, &base, Some(gw_tok), "E1003").await;

    // 1. Initial readiness is 200 OK with business/inference/tools breakdowns.
    let unauth_ready = client
        .get(format!("{base}/api/readiness"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_ready.status(), reqwest::StatusCode::OK);
    let unauth_json: Value = unauth_ready.json().await.unwrap();
    assert_eq!(unauth_json["ready"], true);
    assert!(unauth_json.get("inference").is_none());

    let auth_ready = client
        .get(format!("{base}/api/readiness"))
        .bearer_auth(gw_tok)
        .header("x-ea-session-token", &alice_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(auth_ready.status(), reqwest::StatusCode::OK);
    let ready_json: Value = auth_ready.json().await.unwrap();
    assert_eq!(ready_json["ready"], true);
    assert_eq!(ready_json["draining"], false);
    assert_eq!(ready_json["business"]["status"], "ready");
    assert!(ready_json["inference"]["model"].is_string());
    assert!(ready_json["tools"]["db_bytes"].as_u64().unwrap() > 0);

    // 2. Non-admin member is forbidden from toggling drain mode, while SystemAdmin & gateway token succeed.
    let bob_drain = client
        .post(format!("{base}/api/admin/drain"))
        .bearer_auth(gw_tok)
        .header("x-ea-session-token", &bob_tok)
        .json(&json!({ "draining": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_drain.status(), reqwest::StatusCode::FORBIDDEN);

    let unauth_drain = client
        .post(format!("{base}/api/admin/drain"))
        .json(&json!({ "draining": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_drain.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 3. Create a session before draining, then enter drain mode.
    let agents_list: Vec<ea_protocol::AgentProfile> = client
        .get(format!("{base}/api/agents"))
        .bearer_auth(gw_tok)
        .header("x-ea-session-token", &bob_tok)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let boro = agents_list
        .into_iter()
        .find(|a| a.kind == ea_protocol::AgentKind::Personal && a.owner_id == "usr_bob")
        .expect("bob personal boro");
    let sess = state
        .create_session_for_agent(
            Some("Drain check".into()),
            None,
            Some(AgentMode::Execute),
            None,
            None,
            Some(boro.id),
            Some("usr_bob".into()),
            Some(false),
        )
        .await
        .unwrap();
    let handle = state.sessions.get(&sess.session_id).unwrap().clone();

    let drain_res = client
        .post(format!("{base}/api/admin/drain"))
        .bearer_auth(gw_tok)
        .json(&json!({ "draining": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(drain_res.status(), reqwest::StatusCode::OK);
    let drain_json: Value = drain_res.json().await.unwrap();
    assert_eq!(drain_json["draining"], true);
    assert_eq!(drain_json["sqlite_integrity"].as_str().unwrap().to_lowercase(), "ok");

    // 4. Liveness (/api/health) stays 200 while readiness (/api/readiness) returns 503.
    let health = client
        .get(format!("{base}/api/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(health.status(), reqwest::StatusCode::OK);
    let ready_during_drain = client
        .get(format!("{base}/api/readiness"))
        .bearer_auth(gw_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(ready_during_drain.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);

    // 5. New turns & workflow runs are rejected while draining; read-only queries & Interrupt still work.
    let turn_err = state
        .submit_with_rbac(
            &handle,
            "usr_bob",
            Submission {
                id: "sub_turn_drain".into(),
                session_id: sess.session_id.clone(),
                op: Op::UserTurn {
                    prompt: "Hello while draining".into(),
                    author: None,
                    mentioned_agent_ids: Vec::new(),
                    reply_to_seq: None,
                    attachments: Vec::new(),
                    client_turn_id: None,
                    display_text: None,
                    initiator: None,
                    delivery_mode: None,
                    in_reply_to_message_id: None,
                    client_stream_id: None,
                    client_seq: None,
                    pending_attachments: Vec::new(),
                },
            },
        )
        .unwrap_err();
    assert!(turn_err.contains("draining"));

    state
        .submit_with_rbac(
            &handle,
            "usr_bob",
            Submission {
                id: "sub_interrupt_drain".into(),
                session_id: sess.session_id.clone(),
                op: Op::Interrupt,
            },
        )
        .expect("interrupt must remain allowed while draining");

    let sessions_list = client
        .get(format!("{base}/api/sessions"))
        .bearer_auth(gw_tok)
        .header("x-ea-session-token", &bob_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(sessions_list.status(), reqwest::StatusCode::OK);

    let wf_drain = client
        .post(format!("{base}/api/departments/dept_any/workflows/wf_any/runs"))
        .bearer_auth(gw_tok)
        .header("x-ea-session-token", &alice_tok)
        .json(&json!({ "args": {} }))
        .send()
        .await
        .unwrap();
    assert_eq!(wf_drain.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);

    // 6. Resuming restores readiness 200 and allows new turns.
    let resume_res = client
        .post(format!("{base}/api/admin/drain"))
        .bearer_auth(gw_tok)
        .header("x-ea-session-token", &alice_tok)
        .json(&json!({ "draining": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(resume_res.status(), reqwest::StatusCode::OK);
    assert_eq!(
        client
            .get(format!("{base}/api/readiness"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::OK
    );

    let mut rx = handle.subscribe();
    state
        .submit_with_rbac(
            &handle,
            "usr_bob",
            Submission {
                id: "sub_turn_resumed".into(),
                session_id: sess.session_id.clone(),
                op: Op::UserTurn {
                    prompt: "Hello after resume".into(),
                    author: None,
                    mentioned_agent_ids: Vec::new(),
                    reply_to_seq: None,
                    attachments: Vec::new(),
                    client_turn_id: None,
                    display_text: None,
                    initiator: None,
                    delivery_mode: None,
                    in_reply_to_message_id: None,
                    client_stream_id: None,
                    client_seq: None,
                    pending_attachments: Vec::new(),
                },
            },
        )
        .expect("turn should succeed after drain resume");

    let mut completed = false;
    for _ in 0..40 {
        if let Ok(Ok(ev)) =
            tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await
        {
            if matches!(ev.msg, EventMsg::TurnCompleted { .. }) {
                completed = true;
                break;
            }
        }
    }
    assert!(completed, "expected turn completion after resuming daemon");
}
