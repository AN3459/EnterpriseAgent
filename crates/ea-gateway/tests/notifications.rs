//! Notification system acceptance tests.

use std::sync::Arc;
use std::time::Duration;

use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk};
use ea_protocol::{
    AgentMode, Event, EventMsg, NotificationPriority, Op, ProviderConfig, RoutineTrigger,
    SecurityPreset, Submission,
};
use ea_scheduler::RoutineExecutor;
use futures_util::StreamExt;
use reqwest::Client;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

const ALICE: (&str, &str) = ("X-EA-Principal", "usr_alice");
const BOB: (&str, &str) = ("X-EA-Principal", "usr_bob");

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

async fn session_for(client: &Client, base: &str, agent: &str, who: (&str, &str)) -> ea_protocol::SessionMeta {
    client
        .post(format!("{base}/api/agents/{agent}/sessions"))
        .header(who.0, who.1)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

fn rollout(data: &std::path::Path, sid: &str) -> Vec<Event> {
    ea_core::read_rollout_events_after(&data.join("sessions").join(sid).join("rollout.jsonl"), 0)
}

async fn wait_for<T>(mut f: impl FnMut() -> Option<T>) -> T {
    for _ in 0..120 {
        if let Some(value) = f() {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for condition");
}

async fn user_socket(
    base: &str,
    principal: &str,
) -> tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
> {
    let url = format!(
        "ws://{}/ws/user?principal_id={principal}",
        base.trim_start_matches("http://")
    );
    let (socket, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    socket
}

#[tokio::test]
async fn scheduled_interval_reminder_dual_channel_delivery_e2e() {
    let data = tempfile::tempdir().unwrap();
    let ws_dir = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let main = session_for(&client, &base, "agt_personal_muse", ALICE).await;
    let routine = state
        .scheduler
        .create_full(
            "Ten minute check-in".to_string(),
            ws_dir.path().to_path_buf(),
            "Summarize current status briefly.".to_string(),
            AgentMode::Execute,
            RoutineTrigger::Interval { seconds: 1 },
            true,
            Some("agt_personal_muse".to_string()),
            Some("usr_alice".to_string()),
            Some(main.session_id.clone()),
            true,
        )
        .unwrap();

    let mut alice_socket = user_socket(&base, "usr_alice").await;
    let mut bob_socket = user_socket(&base, BOB.1).await;
    let connected = tokio::time::timeout(Duration::from_secs(3), alice_socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(connected.to_text().unwrap().contains("\"connected\""));

    let executor: Arc<dyn RoutineExecutor> = state.clone();
    state
        .scheduler
        .trigger_now(&routine.id, &executor, "test", None)
        .await
        .unwrap();

    let mut notification: Option<NotificationRecordLite> = None;
    for _ in 0..20 {
        let frame = tokio::time::timeout(Duration::from_secs(2), alice_socket.next())
            .await
            .ok()
            .flatten()
            .and_then(|msg| msg.ok());
        let Some(tokio_tungstenite::tungstenite::Message::Text(text)) = frame else {
            continue;
        };
        let value: Value = serde_json::from_str(&text).unwrap();
        if value["type"] == "notification_created" {
            notification = Some(NotificationRecordLite {
                id: value["notification"]["id"].as_str().unwrap().to_string(),
                recipient: value["notification"]["recipient_principal_id"]
                    .as_str()
                    .unwrap()
                    .to_string(),
                target: value["notification"]["target_session_id"]
                    .as_str()
                    .map(str::to_string),
                unread: value["unread_count"].as_u64().unwrap_or(0) as usize,
                kind: value["notification"]["kind"].as_str().unwrap().to_string(),
            });
            break;
        }
    }
    let notification = notification.expect("Alice should receive a notification frame");
    assert_eq!(notification.recipient, "usr_alice");
    assert_eq!(notification.target.as_deref(), Some(main.session_id.as_str()));
    assert!(notification.unread >= 1);
    assert_eq!(notification.kind, "reminder");

    let bob_frame = tokio::time::timeout(Duration::from_millis(500), bob_socket.next()).await;
    if let Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text)))) = bob_frame {
        assert!(!text.contains("notification_created"));
    }

    let events = wait_for(|| {
        let events = rollout(data.path(), &main.session_id);
        events
            .iter()
            .any(|e| matches!(&e.msg, EventMsg::TurnStarted { initiator: Some(i), .. } if i == "proactive_routine"))
            .then_some(events)
    })
    .await;
    let proactive = events
        .iter()
        .find_map(|e| match &e.msg {
            EventMsg::TurnStarted {
                display_text,
                initiator,
                ..
            } if initiator.as_deref() == Some("proactive_routine") => display_text.clone(),
            _ => None,
        })
        .unwrap();
    assert!(proactive.contains("Ten minute check-in"));
    let history = std::fs::read_to_string(
        data.path()
            .join("sessions")
            .join(&main.session_id)
            .join("history.json"),
    )
    .unwrap();
    assert!(history.contains("Scheduled Routine Delivery"));
    assert!(history.contains("Ten minute check-in"));

    let after: Value = client
        .post(format!("{base}/api/notifications/{}/read", notification.id))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after["unread_count"], 0);
}

struct NotificationRecordLite {
    id: String,
    recipient: String,
    target: Option<String>,
    unread: usize,
    kind: String,
}

#[derive(Default)]
struct NotificationToolLlm;

#[async_trait::async_trait]
impl LlmClient for NotificationToolLlm {
    async fn complete_streaming(
        &self,
        _config: &ProviderConfig,
        messages: &[LlmMessage],
        _tools: &[ea_llm::ToolDefinition],
        chunk_tx: mpsc::UnboundedSender<StreamChunk>,
        _cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let last_user = messages
            .iter()
            .rev()
            .find_map(|m| match m {
                LlmMessage::User { content, .. } => Some(content.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let last_is_tool = matches!(messages.last(), Some(LlmMessage::Tool { .. }));
        if !last_is_tool && last_user.contains("APPROVAL_TEST") {
            return Ok(LlmResponse {
                content: String::new(),
                reasoning_content: None,
                tool_calls: vec![ea_llm::ToolCallSpec {
                    id: "call_approval".to_string(),
                    name: "run_shell".to_string(),
                    arguments: json!({"command": "echo approval-notification-test"}).to_string(),
                }],
                usage: LlmUsage::default(),
            });
        }
        if !last_is_tool {
            return Ok(LlmResponse {
                content: String::new(),
                reasoning_content: None,
                tool_calls: vec![ea_llm::ToolCallSpec {
                    id: "call_notify".to_string(),
                    name: "notify_user".to_string(),
                    arguments: json!({
                        "title": "Routine report ready",
                        "body": "The scheduled report has finished.",
                        "priority": "warning"
                    })
                    .to_string(),
                }],
                usage: LlmUsage::default(),
            });
        }
        let text = "Notification tool completed.".to_string();
        let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
        Ok(LlmResponse {
            content: text,
            reasoning_content: None,
            tool_calls: vec![],
            usage: LlmUsage::default(),
        })
    }
}

#[tokio::test]
async fn notify_user_tool_and_approval_urgent_notification_e2e() {
    let data = tempfile::tempdir().unwrap();
    let ws_dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize_with_llm(
        data.path().to_path_buf(),
        None,
        Arc::new(NotificationToolLlm),
    )
    .unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let (client, base) = start_server(state.clone()).await;
    let main = session_for(&client, &base, "agt_personal_muse", ALICE).await;
    let routine = state
        .scheduler
        .create_full(
            "Manual notify routine".to_string(),
            ws_dir.path().to_path_buf(),
            "Generate routine report".to_string(),
            AgentMode::Execute,
            RoutineTrigger::Webhook,
            true,
            Some("agt_personal_muse".to_string()),
            Some("usr_alice".to_string()),
            Some(main.session_id.clone()),
            true,
        )
        .unwrap();
    let executor: Arc<dyn RoutineExecutor> = state.clone();
    let execution_sid = state
        .scheduler
        .trigger_now(&routine.id, &executor, "test", None)
        .await
        .unwrap();

    let notifications = wait_for(|| {
        let rows = state
            .notifications
            .list_for_principal("usr_alice", false, 50)
            .unwrap_or_default();
        (!rows.is_empty()).then_some(rows)
    })
    .await;
    assert_eq!(notifications.len(), 1, "notify_user must not be duplicated by routine completion");
    assert_eq!(notifications[0].title, "Routine report ready");
    assert_eq!(notifications[0].priority, NotificationPriority::Warning);
    assert!(!execution_sid.is_empty());

    // StrictAsk forces an approval card; the approval hook must persist an urgent notification.
    let approval_meta = state
        .create_session_for_agent(
            Some("Approval notification test".to_string()),
            Some(ws_dir.path().to_path_buf()),
            Some(AgentMode::Execute),
            None,
            Some(SecurityPreset::StrictAsk),
            Some("agt_personal_muse".to_string()),
            Some("usr_alice".to_string()),
            Some(false),
        )
        .await
        .unwrap();
    let handle = state
        .ensure_session_loaded(&approval_meta.session_id)
        .await
        .unwrap();
    handle
        .submit(Submission {
            id: "approval-test-sub".to_string(),
            session_id: approval_meta.session_id.clone(),
            op: Op::UserTurn {
                prompt: "APPROVAL_TEST".to_string(),
                author: None,
                mentioned_agent_ids: vec![],
                reply_to_seq: None,
                attachments: vec![],
                client_turn_id: None,
                display_text: None,
                initiator: None,
                delivery_mode: None,
                in_reply_to_message_id: None,
                client_stream_id: None,
                client_seq: None,
                pending_attachments: Vec::new(),
            },
        })
        .unwrap();
    let approval_id = wait_for(|| {
        rollout(data.path(), &approval_meta.session_id).into_iter().find_map(|ev| {
            if let EventMsg::ApprovalRequired { approval_id, .. } = ev.msg {
                Some(approval_id)
            } else {
                None
            }
        })
    })
    .await;
    let urgent = wait_for(|| {
        state
            .notifications
            .list_for_principal("usr_alice", false, 50)
            .unwrap_or_default()
            .into_iter()
            .find(|n| n.kind == "approval_required")
    })
    .await;
    assert_eq!(urgent.priority, NotificationPriority::Urgent);
    assert_eq!(
        urgent.target_session_id.as_deref(),
        Some(approval_meta.session_id.as_str())
    );

    let resp = client
        .post(format!(
            "{base}/api/sessions/{}/submit",
            approval_meta.session_id
        ))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "id": "approval-decision",
            "session_id": approval_meta.session_id,
            "op": {
                "type": "approval_decision",
                "approval_id": approval_id,
                "decision": {"kind": "approve_once"}
            }
        }))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success());
    wait_for(|| {
        rollout(data.path(), &approval_meta.session_id)
            .into_iter()
            .any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
            .then_some(())
    })
    .await;
}

#[tokio::test]
async fn test_notification_payload_is_localized_by_request_locale() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state).await;
    for (locale, title) in [
        ("zh-CN", "EnterpriseAgent 通知已可用"),
        ("ja-JP", "EnterpriseAgent の通知が利用できます"),
        ("en-US", "EnterpriseAgent notifications are working"),
    ] {
        let value: Value = client
            .post(format!("{base}/api/notifications/test"))
            .header(ALICE.0, ALICE.1)
            .json(&json!({ "locale": locale }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(value["notification"]["title"], title);
    }
}
