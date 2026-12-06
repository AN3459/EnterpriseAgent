//! Routine runs must stay transient and record only in the user's main chat.

use std::sync::Arc;
use std::time::Duration;

use ea_gateway::{GatewayState, build_router};
use ea_protocol::{EventMsg, ProviderConfig, RoutineRecord, RoutineTrigger};
use ea_scheduler::RoutineExecutor;
use reqwest::Client;
use serde_json::json;

const ALICE: (&str, &str) = ("X-EA-Principal", "usr_alice");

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

async fn boro_id(client: &Client, base: &str) -> String {
    let agents: Vec<ea_protocol::AgentProfile> = client
        .get(format!("{base}/api/agents"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    agents
        .into_iter()
        .find(|a| a.kind == ea_protocol::AgentKind::Personal)
        .unwrap()
        .id
}

async fn wait_for(condition: impl Fn() -> bool, label: &str) {
    for _ in 0..200 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {label}");
}

#[tokio::test]
async fn routine_runs_do_not_pollute_session_list_and_record_only_in_main_boro_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let boro = boro_id(&client, &base).await;
    let main: ea_protocol::SessionMeta = client
        .post(format!("{base}/api/agents/{boro}/sessions"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "title": "Boro Main" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let routine = state
        .scheduler
        .create_full(
            "Main Chat Reminder".to_string(),
            std::env::temp_dir(),
            "Give a status summary".to_string(),
            ea_protocol::AgentMode::Execute,
            RoutineTrigger::Interval { seconds: 600 },
            true,
            Some(boro.clone()),
            Some("usr_alice".to_string()),
            Some(main.session_id.clone()),
            true,
        )
        .unwrap();

    let rollout = data
        .path()
        .join("sessions")
        .join(&main.session_id)
        .join("rollout.jsonl");
    for expected in 1..=3 {
        state
            .execute_routine(routine.clone(), None, "manual")
            .await
            .unwrap();
        wait_for(
            || {
                ea_core::read_rollout_events_after(&rollout, 0)
                    .iter()
                    .filter(|e| {
                        matches!(
                            &e.msg,
                            EventMsg::TurnStarted {
                                initiator: Some(kind),
                                ..
                            } if kind == "proactive_routine"
                        )
                    })
                    .count()
                    >= expected
            },
            "proactive main-chat delivery",
        )
        .await;
    }

    let sessions: Vec<ea_protocol::SessionMeta> = client
        .get(format!("{base}/api/sessions"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sessions.len(), 1, "only the user's main session may be listed");
    assert_eq!(sessions[0].session_id, main.session_id);
    assert!(!sessions[0].title.starts_with("[Routine]"));
    let main_text = std::fs::read_to_string(&rollout).unwrap();
    assert!(!main_text.contains("[Routine]"));
    assert!(!main_text.contains("View the full execution record in session"));

    tokio::time::sleep(Duration::from_secs(6)).await;
    let entries = std::fs::read_dir(data.path().join("sessions")).unwrap();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        assert!(
            !name.starts_with("rtw_"),
            "ephemeral routine session directory was not cleaned: {name}"
        );
    }
}

#[tokio::test]
async fn legacy_routine_sessions_are_purged_on_gateway_init() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let main = state
        .create_session_for_agent(
            Some("Normal Chat".to_string()),
            None,
            None,
            None,
            None,
            None,
            Some("usr_alice".to_string()),
            None,
        )
        .await
        .unwrap();
    let mut legacy = main.clone();
    legacy.session_id = "legacy_routine_1".to_string();
    legacy.title = "[Routine] Daily Report".to_string();
    state.session_store.upsert(&legacy).unwrap();
    std::fs::create_dir_all(data.path().join("sessions").join(&legacy.session_id)).unwrap();

    drop(state);
    let restarted = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    let rows = restarted.session_store.list().unwrap();
    assert!(rows.iter().any(|s| s.session_id == main.session_id));
    assert!(!rows.iter().any(|s| s.session_id == legacy.session_id));
    assert!(!data
        .path()
        .join("sessions")
        .join(&legacy.session_id)
        .exists());
}

// Keep unused imports meaningful for future OS-notification E2E tests in this suite.
#[allow(dead_code)]
fn _routine_type_anchor(_: RoutineRecord) {}
