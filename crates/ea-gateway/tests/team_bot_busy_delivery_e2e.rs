use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use ea_core::read_rollout_events_after;
use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk, ToolCallSpec};
use ea_protocol::{Event, EventMsg, ProviderConfig, SessionMeta, TeamBotQueueSnapshot};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const BOT: &str = "agt_team_sec_fixer";
const ALICE: &str = "usr_alice";
const BOB: &str = "usr_bob";
const CAROL: &str = "usr_carol";

struct BusyDeliveryLlm {
    gate: Semaphore,
    calls: AsyncMutex<Vec<String>>,
    side_calls: AsyncMutex<Vec<String>>,
}

impl BusyDeliveryLlm {
    fn new() -> Self {
        Self {
            gate: Semaphore::new(0),
            calls: AsyncMutex::new(Vec::new()),
            side_calls: AsyncMutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl LlmClient for BusyDeliveryLlm {
    async fn complete_streaming(
        &self,
        _config: &ProviderConfig,
        messages: &[LlmMessage],
        tools: &[ea_llm::ToolDefinition],
        tx: mpsc::UnboundedSender<StreamChunk>,
        cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let prompt = messages
            .iter()
            .rev()
            .find_map(|m| match m {
                LlmMessage::User { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .unwrap_or_default();

        // Duplicate semantic classifier calls run with tools.is_empty() and JSON candidates.
        if tools.is_empty() && prompt.starts_with("{\"candidates\"") {
            return Ok(LlmResponse {
                content: json!({ "same_task": false, "matched_queue_id": null }).to_string(),
                reasoning_content: None,
                tool_calls: Vec::<ToolCallSpec>::new(),
                usage: LlmUsage {
                    prompt_tokens: 4,
                    completion_tokens: 4,
                    cached_tokens: 0,
                },
            });
        }

        // `/btw` side questions run with zero tools and never wait on the active turn gate.
        let is_side_question = tools.is_empty()
            && messages.iter().any(|m| match m {
                LlmMessage::User { content, .. } | LlmMessage::System { content } => {
                    content.contains("This is a side question from the user.")
                }
                _ => false,
            });
        if is_side_question {
            self.side_calls.lock().await.push(prompt.to_string());
            let answer = format!("Side answer for: {prompt}");
            let _ = tx.send(StreamChunk::Text(answer.clone()));
            return Ok(LlmResponse {
                content: answer,
                reasoning_content: None,
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 6,
                    completion_tokens: 6,
                    cached_tokens: 2,
                },
            });
        }

        let clean_prompt = prompt
            .split("\n\n<system-reminder>")
            .next()
            .unwrap_or(prompt)
            .trim()
            .to_string();
        self.calls.lock().await.push(clean_prompt.clone());
        if clean_prompt.starts_with("HOLD:") {
            tokio::select! {
                permit = self.gate.acquire() => permit.unwrap().forget(),
                _ = cancel.cancelled() => return Err(LlmError::Cancelled),
            }
        }
        let reply = format!("Completed: {prompt}");
        let _ = tx.send(StreamChunk::Text(reply.clone()));
        Ok(LlmResponse {
            content: reply,
            reasoning_content: None,
            tool_calls: Vec::new(),
            usage: LlmUsage {
                prompt_tokens: 10,
                completion_tokens: 5,
                cached_tokens: 0,
            },
        })
    }
}

struct TestServer {
    data: tempfile::TempDir,
    llm: Arc<BusyDeliveryLlm>,
    client: Client,
    base: String,
}

impl TestServer {
    async fn start() -> Self {
        let data = tempfile::tempdir().unwrap();
        let llm = Arc::new(BusyDeliveryLlm::new());
        let state =
            GatewayState::initialize_with_llm(data.path().to_path_buf(), None, llm.clone()).unwrap();
        // This fixture expects a side stream while the main stream holds a permit.
        state.inference_scheduler.configure(ea_protocol::InferenceConfig { max_in_flight: 2, ..Default::default() });
        state.config.write().provider = ProviderConfig::mock_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = build_router(state);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            data,
            llm,
            client: Client::new(),
            base: format!("http://{address}"),
        }
    }

    async fn session(&self, principal: &str) -> SessionMeta {
        self.client
            .post(format!("{}/api/agents/{BOT}/sessions", self.base))
            .header("X-EA-Principal", principal)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    async fn submit_op(&self, session: &SessionMeta, principal: &str, op: Value) -> StatusCode {
        self.client
            .post(format!("{}/api/sessions/{}/submit", self.base, session.session_id))
            .header("X-EA-Principal", principal)
            .json(&json!({
                "id": Uuid::new_v4().to_string(),
                "session_id": session.session_id,
                "op": op
            }))
            .send()
            .await
            .unwrap()
            .status()
    }

    async fn work(&self, principal: &str) -> TeamBotQueueSnapshot {
        self.client
            .get(format!("{}/api/agents/{BOT}/work", self.base))
            .header("X-EA-Principal", principal)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()["queue"]
            .clone()
            .pipe_deserialize()
    }

    async fn wait_queue(&self, pred: impl Fn(&TeamBotQueueSnapshot) -> bool) -> TeamBotQueueSnapshot {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let q = self.work(ALICE).await;
                if pred(&q) {
                    return q;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("timed out waiting for queue state")
    }

    fn events(&self, sid: &str) -> Vec<Event> {
        read_rollout_events_after(
            &PathBuf::from(self.data.path()).join("sessions").join(sid).join("rollout.jsonl"),
            0,
        )
    }

    async fn wait_event(&self, sid: &str, pred: impl Fn(&[Event]) -> bool) -> Vec<Event> {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let evs = self.events(sid);
                if pred(&evs) {
                    return evs;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("timed out waiting for rollout event")
    }
}

trait PipeDeserialize {
    fn pipe_deserialize<T: serde::de::DeserializeOwned>(self) -> T;
}
impl PipeDeserialize for Value {
    fn pipe_deserialize<T: serde::de::DeserializeOwned>(self) -> T {
        serde_json::from_value(self).unwrap()
    }
}

#[tokio::test]
async fn btw_side_question_answers_immediately_while_team_bot_is_busy_without_mutating_history() {
    let server = TestServer::start().await;
    let alice = server.session(ALICE).await;
    let bob = server.session(BOB).await;

    assert_eq!(
        server
            .submit_op(&alice, ALICE, json!({ "type": "user_turn", "prompt": "HOLD: long audit" }))
            .await,
        StatusCode::OK
    );
    server.wait_queue(|q| q.active.is_some()).await;

    // Bob asks a /btw side question while Alice's HOLD turn is blocked at the LLM gate.
    assert_eq!(
        server
            .submit_op(
                &bob,
                BOB,
                json!({ "type": "side_question", "question": "What are you working on right now?" }),
            )
            .await,
        StatusCode::OK
    );

    let bob_events = server
        .wait_event(&bob.session_id, |evs| {
            evs.iter()
                .any(|ev| matches!(ev.msg, EventMsg::SideQuestionAnswered { .. }))
        })
        .await;
    let answered = bob_events
        .iter()
        .find_map(|ev| match &ev.msg {
            EventMsg::SideQuestionAnswered { question, answer, .. } => {
                Some((question.clone(), answer.clone()))
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(answered.0, "What are you working on right now?");
    assert!(answered.1.contains("Side answer for:"));
    assert!(answered.1.contains("What are you working on right now?"));
    assert!(answered.1.contains("<team_bot_live_status>"));

    // Active HOLD turn is still running untouched, and nothing was queued into main work queue.
    let q = server.work(BOB).await;
    assert!(q.active.is_some());
    assert!(q.queued.is_empty());

    // Release active HOLD turn cleanly.
    server.llm.gate.add_permits(1);
    let done = server.wait_queue(|q| q.active.is_none() && q.queued.is_empty()).await;
    assert_eq!(done.recent_completed.len(), 1);
    assert_eq!(done.recent_completed[0].status, "completed");
}

#[tokio::test]
async fn steer_promotes_via_delivery_fallback_on_turn_completion_and_enforces_operation_set() {
    let server = TestServer::start().await;
    let alice = server.session(ALICE).await;

    assert_eq!(
        server
            .submit_op(&alice, ALICE, json!({ "type": "user_turn", "prompt": "HOLD: primary task" }))
            .await,
        StatusCode::OK
    );
    server.wait_queue(|q| q.active.is_some()).await;

    // Owner/active caller sees steer + queue + btw; other non-manager user sees queue + btw only.
    let alice_snap = server.work(ALICE).await;
    assert!(alice_snap.allowed_operations.iter().any(|op| op == "steer"));
    assert!(alice_snap.allowed_operations.iter().any(|op| op == "queue"));
    assert!(alice_snap.allowed_operations.iter().any(|op| op == "btw"));

    let bob_snap = server.work(BOB).await;
    assert!(!bob_snap.allowed_operations.iter().any(|op| op == "steer"));
    assert!(bob_snap.allowed_operations.iter().any(|op| op == "queue"));

    // Explicit Steer by Bob during Alice's active turn must be rejected.
    let bob = server.session(BOB).await;
    assert_eq!(
        server
            .submit_op(&bob, BOB, json!({ "type": "steer", "message": "Hijack run" }))
            .await,
        StatusCode::FORBIDDEN
    );

    // Alice admits a Steer follow-up while HOLD is waiting at the LLM boundary (no tool call will drain it mid-turn).
    assert_eq!(
        server
            .submit_op(
                &alice,
                ALICE,
                json!({ "type": "user_turn", "prompt": "Follow-up after HOLD completes", "delivery_mode": "steer" }),
            )
            .await,
        StatusCode::OK
    );

    // Release HOLD; MessageDeliveryLifecycle fallback must promote Alice's unconsumed steer into a real queued turn.
    server.llm.gate.add_permits(1);
    server.wait_queue(|q| q.active.is_none() && q.queued.is_empty()).await;
    server
        .wait_event(&alice.session_id, |events| {
            events
                .iter()
                .filter(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
                .count()
                >= 2
        })
        .await;

    let calls = server.llm.calls.lock().await.clone();
    assert_eq!(calls, vec!["HOLD: primary task", "Follow-up after HOLD completes"]);
}

#[tokio::test]
async fn same_sender_queued_prompts_merge_while_different_senders_stay_isolated_and_recent_completed_caps_at_five() {
    let server = TestServer::start().await;
    let alice = server.session(ALICE).await;
    let carol = server.session(CAROL).await;

    assert_eq!(
        server
            .submit_op(&alice, ALICE, json!({ "type": "user_turn", "prompt": "HOLD: long setup" }))
            .await,
        StatusCode::OK
    );
    server.wait_queue(|q| q.active.is_some()).await;

    // Two consecutive queued plain prompts from Alice -> should merge via xai-prompt-queue CombineGate.
    assert_eq!(
        server
            .submit_op(
                &alice,
                ALICE,
                json!({ "type": "user_turn", "prompt": "Part A check Cargo.toml", "delivery_mode": "queue" }),
            )
            .await,
        StatusCode::OK
    );
    server.wait_queue(|q| q.queued.len() == 1).await;
    assert_eq!(
        server
            .submit_op(
                &alice,
                ALICE,
                json!({ "type": "user_turn", "prompt": "Part B check README.md", "delivery_mode": "queue" }),
            )
            .await,
        StatusCode::OK
    );
    server.wait_queue(|q| q.queued.len() == 2).await;

    // Carol queues an independent prompt -> must NOT merge with Alice.
    assert_eq!(
        server
            .submit_op(
                &carol,
                CAROL,
                json!({ "type": "user_turn", "prompt": "Carol separate task", "delivery_mode": "queue" }),
            )
            .await,
        StatusCode::OK
    );
    server.wait_queue(|q| q.queued.len() == 3).await;

    server.llm.gate.add_permits(1);
    server.wait_queue(|q| q.active.is_none() && q.queued.is_empty()).await;

    let calls = server.llm.calls.lock().await.clone();
    assert_eq!(calls.len(), 3, "Alice Part A+B merged + HOLD + Carol separate = 3 LLM calls, got {calls:?}");
    assert_eq!(calls[0], "HOLD: long setup");
    assert_eq!(calls[1], "Part A check Cargo.toml\n\nPart B check README.md");
    assert_eq!(calls[2], "Carol separate task");

    // Verify recent_completed ring buffer caps cleanly at 5 newest entries.
    for i in 1..=4 {
        assert_eq!(
            server
                .submit_op(&alice, ALICE, json!({ "type": "user_turn", "prompt": format!("Quick task {i}") }))
                .await,
            StatusCode::OK
        );
        server.wait_queue(|q| q.active.is_none() && q.queued.is_empty()).await;
    }
    let snap = server.work(ALICE).await;
    assert_eq!(snap.recent_completed.len(), 5);
    assert_eq!(snap.recent_completed[0].prompt_summary, "Quick task 4");
}

#[tokio::test]
async fn progress_reads_authorized_queue_without_sampling() {
    let server = TestServer::start().await;
    let alice = server.session(ALICE).await;
    assert_eq!(
        server.submit_op(&alice, ALICE, json!({"type":"side_question","question":"进度？"})).await,
        StatusCode::OK
    );
    server.wait_event(&alice.session_id, |events| {
        events.iter().any(|event| matches!(&event.msg, EventMsg::SideQuestionAnswered { answer, .. } if answer.contains("queued_count=0")))
    }).await;
    assert!(server.llm.calls.lock().await.is_empty());
    assert!(server.llm.side_calls.lock().await.is_empty());
}
