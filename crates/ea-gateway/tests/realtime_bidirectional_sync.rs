//! Bidirectional realtime state synchronization acceptance tests.

use std::sync::Arc;
use std::time::Duration;

use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk};
use ea_protocol::{Event, EventMsg, Op, ProviderConfig, UserPushEvent};
use reqwest::Client;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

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

fn events(data: &std::path::Path, sid: &str) -> Vec<Event> {
    ea_core::read_rollout_events_after(&data.join("sessions").join(sid).join("rollout.jsonl"), 0)
}

async fn wait_completed(data: &std::path::Path, sid: &str, minimum: usize) {
    for _ in 0..200 {
        if events(data, sid)
            .iter()
            .filter(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
            .count()
            >= minimum
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("turn did not complete sid={sid} min={minimum} events={:?}", events(data, sid).iter().map(|e| &e.msg).collect::<Vec<_>>());
}

async fn personal_boro(client: &Client, base: &str) -> String {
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
        .expect("personal Boro")
        .id
}

async fn new_session(client: &Client, base: &str, agent: &str) -> ea_protocol::SessionMeta {
    client
        .post(format!("{base}/api/agents/{agent}/sessions"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "mode": "execute" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn submit(client: &Client, base: &str, sid: &str, prompt: &str) {
    let op = Op::UserTurn {
        prompt: prompt.to_string(),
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
    };
    let resp = client
        .post(format!("{base}/api/sessions/{sid}/submit"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "id": format!("sub-{sid}-{}", uuid::Uuid::new_v4()),
            "session_id": sid,
            "op": op,
        }))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success(), "submit failed: {}", resp.text().await.unwrap_or_default());
}

#[derive(Default)]
struct RoutineToolLlm {
    calls: Mutex<usize>,
}

#[async_trait::async_trait]
impl LlmClient for RoutineToolLlm {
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
        if !last_is_tool {
            let args = if last_user.contains("SCHEDULE") {
                Some(json!({
                    "name": "Realtime Reminder",
                    "prompt": "Remind the user in the room",
                    "trigger_kind": "interval",
                    "interval_seconds": 600
                }))
            } else if last_user.contains("PAUSE") {
                Some(json!({ "action": "pause", "routine_id": "Realtime Reminder" }))
            } else if last_user.contains("DELETE") {
                Some(json!({ "action": "delete", "routine_id": "Realtime Reminder" }))
            } else {
                None
            };
            if let Some(args) = args {
                *self.calls.lock().await += 1;
                return Ok(LlmResponse {
                    content: String::new(),
                    reasoning_content: None,
                    tool_calls: vec![ea_llm::ToolCallSpec {
                        id: "call_routine".to_string(),
                        name: if last_user.contains("SCHEDULE") {
                            "schedule_routine".to_string()
                        } else {
                            "manage_routine".to_string()
                        },
                        arguments: args.to_string(),
                    }],
                    usage: LlmUsage::default(),
                });
            }
        }
        let text = "DONE".to_string();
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
async fn chat_scheduled_routine_and_manage_routine_push_realtime_state_events_e2e() {
    let data = tempfile::tempdir().unwrap();
    let llm = Arc::new(RoutineToolLlm::default());
    let state = GatewayState::initialize_with_llm(data.path().to_path_buf(), None, llm).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let (client, base) = start_server(state.clone()).await;
    let boro = personal_boro(&client, &base).await;
    let session = new_session(&client, &base, &boro).await;
    let mut rx = state.user_push_tx.subscribe();

    submit(&client, &base, &session.session_id, "SCHEDULE a reminder").await;
    wait_completed(data.path(), &session.session_id, 1).await;
    let routine = state
        .scheduler
        .list_for_agent(Some(&boro))
        .unwrap()
        .into_iter()
        .find(|r| r.name == "Realtime Reminder")
        .expect("schedule_routine persisted");
    let event = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Ok((target, event)) = rx.recv().await {
                if let UserPushEvent::AgentStateChanged {
                    agent_id,
                    families,
                    ..
                } = event
                    && (target == boro || target == "*")
                    && agent_id == boro
                    && families.iter().any(|f| f == "routines")
                {
                    return true;
                }
            }
        }
    })
    .await
    .unwrap();
    assert!(event);
    assert!(routine.enabled);

    submit(&client, &base, &session.session_id, "PAUSE it").await;
    wait_completed(data.path(), &session.session_id, 2).await;
    assert!(!state.scheduler.get(&routine.id).unwrap().unwrap().enabled);
    submit(&client, &base, &session.session_id, "DELETE it").await;
    wait_completed(data.path(), &session.session_id, 3).await;
    assert!(state.scheduler.get(&routine.id).unwrap().is_none());
}

#[derive(Default)]
struct CaptureLlm {
    snapshots: Mutex<Vec<Vec<LlmMessage>>>,
}

#[async_trait::async_trait]
impl LlmClient for CaptureLlm {
    async fn complete_streaming(
        &self,
        _config: &ProviderConfig,
        messages: &[LlmMessage],
        _tools: &[ea_llm::ToolDefinition],
        chunk_tx: mpsc::UnboundedSender<StreamChunk>,
        _cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        self.snapshots.lock().await.push(messages.to_vec());
        let text = "ack".to_string();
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
async fn manual_ui_memory_and_soul_edits_take_effect_in_existing_session_e2e() {
    let data = tempfile::tempdir().unwrap();
    let llm = Arc::new(CaptureLlm::default());
    let state = GatewayState::initialize_with_llm(data.path().to_path_buf(), None, llm.clone()).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let (client, base) = start_server(state.clone()).await;
    let boro = personal_boro(&client, &base).await;
    let session = new_session(&client, &base, &boro).await;
    submit(&client, &base, &session.session_id, "hello").await;
    wait_completed(data.path(), &session.session_id, 1).await;
    let first_system = llm.snapshots.lock().await[0]
        .iter()
        .find_map(|m| match m {
            LlmMessage::System { content } => Some(content.clone()),
            _ => None,
        })
        .unwrap();

    let memory: Value = client
        .post(format!("{base}/api/memories"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "scope": "agent",
            "agent_id": boro,
            "key": "office_location",
            "content": "工位地址：深圳湾科技生态园 10 栋",
            "tier": "profile"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let soul: Value = client
        .put(format!("{base}/api/agents/{boro}/soul-doc"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "markdown": "# SOUL.md\n\n## Identity\n- **Name**: Boro\n- **Title**: Personal Assistant\n- **Role**: assistant\n- **Description**: synced persona\n\n## Instructions\n每次回答开头必须带上【已同步新规范】\n"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(soul["can_edit"], true);

    submit(&client, &base, &session.session_id, "我的工位在哪？").await;
    wait_completed(data.path(), &session.session_id, 2).await;
    let snapshots = llm.snapshots.lock().await;
    let second = snapshots.last().unwrap();
    let second_system = second
        .iter()
        .find_map(|m| match m {
            LlmMessage::System { content } => Some(content.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(first_system, second_system, "Block 0 must stay byte-identical");
    let tail = second
        .iter()
        .filter_map(|m| match m {
            LlmMessage::User { content, .. } => Some(content.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(tail.contains("<live_memory_synced>"));
    assert!(tail.contains("深圳湾科技生态园 10 栋"));
    assert!(tail.contains("<live_soul_updated>"));
    assert!(tail.contains("【已同步新规范】"));
    drop(snapshots);

    let memory_id = memory["id"].as_str().unwrap().to_string();
    client
        .delete(format!("{base}/api/memories/{memory_id}"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap();
    submit(&client, &base, &session.session_id, "工位还在吗？").await;
    wait_completed(data.path(), &session.session_id, 3).await;
    let snapshots = llm.snapshots.lock().await;
    let third_tail = snapshots
        .last()
        .unwrap()
        .iter()
        .filter_map(|m| match m {
            LlmMessage::User { content, .. } => Some(content.clone()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!third_tail.contains("深圳湾科技生态园 10 栋"));
}

#[tokio::test]
async fn http_memory_skill_and_secret_writes_broadcast_families_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let mut rx = state.user_push_tx.subscribe();
    let boro = personal_boro(&client, &base).await;

    client
        .post(format!("{base}/api/memories"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "scope": "agent", "agent_id": boro, "key": "rt_mem",
            "content": "realtime memory", "tier": "log"
        }))
        .send()
        .await
        .unwrap();
    let auth: ea_protocol::AuthSessionInfo = client
        .post(format!("{base}/api/auth/login"))
        .json(&json!({ "employee_id": "E1001", "password": "123456" }))
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    client
        .post(format!("{base}/api/skills"))
        .header("X-EA-Session-Token", &auth.session_token)
        .json(&json!({
            "name": "realtime-skill", "description": "sync", "instructions": "do it"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/secrets"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "name": "rt_secret", "description": "sync", "target_host": "example.com",
            "header_name": "Authorization", "value": "Bearer test"
        }))
        .send()
        .await
        .unwrap();

    let mut families_all: Vec<String> = Vec::new();
    let _ = tokio::time::timeout(Duration::from_millis(1500), async {
        while let Ok((_target, event)) = rx.recv().await {
            if let UserPushEvent::AgentStateChanged { families, .. } = event {
                families_all.extend(families);
            }
        }
    })
    .await;
    for expected in ["memoryFacts", "memoryDoc", "skills", "secrets"] {
        assert!(
            families_all.iter().any(|f| f == expected),
            "missing family {expected}: {families_all:?}"
        );
    }
}
