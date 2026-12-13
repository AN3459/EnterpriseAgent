use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk, ToolCallSpec};
use ea_protocol::{
    AgentMode, AgentWorkSnapshot, Event, EventMsg, ProviderConfig, ProviderKind, RoutineRecord,
    RoutineTrigger, SessionMeta, TeamBotQueueSnapshot, TeamBotQueueStatus,
};
use ea_scheduler::RoutineExecutor;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Semaphore, mpsc};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const BOT: &str = "agt_team_sec_fixer";
const ALICE: &str = "usr_alice";
const BOB: &str = "usr_bob";
const CAROL: &str = "usr_carol";
const T1: &str = "T1: 修复 repo-alpha 的鉴权问题";
const T2: &str = "T2: 审计 repo-beta 的依赖许可证";
const T3: &str = "T3: 生成月度安全汇总";

struct QueueLlm {
    gate: Semaphore,
    calls: Mutex<Vec<String>>,
    semantic_requests: Mutex<Vec<Value>>,
}

impl QueueLlm {
    fn new() -> Self {
        Self {
            gate: Semaphore::new(0),
            calls: Mutex::new(Vec::new()),
            semantic_requests: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait::async_trait]
impl LlmClient for QueueLlm {
    async fn complete_streaming(
        &self,
        config: &ProviderConfig,
        messages: &[LlmMessage],
        tools: &[ea_llm::ToolDefinition],
        tx: mpsc::UnboundedSender<StreamChunk>,
        cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let prompt = messages
            .iter()
            .rev()
            .find_map(|message| match message {
                LlmMessage::User { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .unwrap_or_default();
        if tools.is_empty() && prompt.starts_with("{\"candidates\"") {
            assert_eq!(config.temperature, Some(0.0));
            assert_eq!(config.max_output_tokens, 80);
            let payload: Value = serde_json::from_str(prompt).unwrap();
            self.semantic_requests.lock().await.push(payload.clone());
            return Ok(response(
                json!({
                    "same_task": true,
                    "matched_queue_id": payload["candidates"][0][0],
                })
                .to_string(),
                vec![],
            ));
        }

        let tool_result = messages
            .iter()
            .rev()
            .take_while(|m| !matches!(m, LlmMessage::User { .. }))
            .find_map(|m| match m {
                LlmMessage::Tool { content, .. } => Some(content),
                _ => None,
            });
        let call = if prompt.contains("seed workspace file") && tool_result.is_none() {
            Some(tool(
                "seed",
                "apply_patch",
                json!({
                    "patch": "*** Begin Patch\n*** Add File: oss-repo/patched.txt\n+seeded by Alice\n*** End Patch",
                }),
            ))
        } else if prompt.contains("read and extend workspace file") {
            match tool_result {
                None => Some(tool(
                    "read",
                    "read_file",
                    json!({"path": "oss-repo/patched.txt"}),
                )),
                Some(text) if text.contains("seeded by Alice") => Some(tool(
                    "extend",
                    "apply_patch",
                    json!({
                        "patch": "*** Begin Patch\n*** Update File: oss-repo/patched.txt\n@@\n seeded by Alice\n+extended by Bob\n*** End Patch",
                    }),
                )),
                Some(_) => None,
            }
        } else {
            None
        };
        if let Some(call) = call {
            return Ok(response(String::new(), vec![call]));
        }

        let marker = prompt
            .lines()
            .find(|line| {
                line.starts_with("T1:")
                    || line.starts_with("T2:")
                    || line.starts_with("T3:")
                    || line.starts_with("inspect workspace file")
                    || line.starts_with("HOLD ")
                    || line.contains("CVE-")
                    || line.starts_with("routine audit")
                    || line.starts_with("group report")
            })
            .unwrap_or(prompt);
        self.calls.lock().await.push(marker.to_string());
        if marker.starts_with("T1:") || marker.starts_with("HOLD ") {
            tokio::select! {
                permit = self.gate.acquire() => permit.unwrap().forget(),
                _ = cancel.cancelled() => return Err(LlmError::Cancelled),
            }
        }
        let text = "Done.".to_string();
        let _ = tx.send(StreamChunk::Text(text.clone()));
        Ok(response(text, vec![]))
    }
}

fn response(content: String, tool_calls: Vec<ToolCallSpec>) -> LlmResponse {
    LlmResponse {
        content,
        tool_calls,
        reasoning_content: None,
        usage: LlmUsage::default(),
    }
}

fn tool(id: &str, name: &str, arguments: Value) -> ToolCallSpec {
    ToolCallSpec {
        id: id.into(),
        name: name.into(),
        arguments: arguments.to_string(),
    }
}

struct TestServer {
    data: tempfile::TempDir,
    state: Arc<GatewayState>,
    llm: Arc<QueueLlm>,
    client: Client,
    base: String,
}

impl TestServer {
    async fn start() -> Self {
        let data = tempfile::tempdir().unwrap();
        let llm = Arc::new(QueueLlm::new());
        let state = GatewayState::initialize_with_llm(data.path().to_path_buf(), None, llm.clone())
            .unwrap();
        state.config.write().provider = ProviderConfig::mock_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let app = build_router(state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            data,
            state,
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

    async fn submit(&self, session: &SessionMeta, principal: &str, prompt: &str) {
        self.submit_op(
            session,
            principal,
            json!({ "type": "user_turn", "prompt": prompt }),
        )
        .await
        .error_for_status()
        .unwrap();
    }

    async fn submit_op(
        &self,
        session: &SessionMeta,
        principal: &str,
        op: Value,
    ) -> reqwest::Response {
        self.client.post(format!("{}/api/sessions/{}/submit", self.base, session.session_id))
            .header("X-EA-Principal", principal)
            .json(&json!({ "id": Uuid::new_v4().to_string(), "session_id": session.session_id, "op": op }))
            .send().await.unwrap()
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
            .json::<AgentWorkSnapshot>()
            .await
            .unwrap()
            .queue
            .unwrap()
    }

    async fn wait_queue(
        &self,
        predicate: impl Fn(&TeamBotQueueSnapshot) -> bool,
    ) -> TeamBotQueueSnapshot {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let queue = self.work(BOB).await;
                if predicate(&queue) {
                    break queue;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("expected queue state never appeared")
    }

    fn events(&self, sid: &str) -> Vec<Event> {
        ea_core::read_rollout_events_after(
            &self
                .data
                .path()
                .join("sessions")
                .join(sid)
                .join("rollout.jsonl"),
            0,
        )
    }

    async fn wait_turns(&self, sid: &str, count: usize) -> Vec<Event> {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let events = self.events(sid);
                if events
                    .iter()
                    .filter(|event| matches!(event.msg, EventMsg::TurnCompleted { .. }))
                    .count()
                    >= count
                {
                    break events;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("turn did not finish")
    }

    async fn cancel(&self, principal: &str, queue_id: &str) -> StatusCode {
        self.client
            .delete(format!("{}/api/agents/{BOT}/queue/{queue_id}", self.base))
            .header("X-EA-Principal", principal)
            .send()
            .await
            .unwrap()
            .status()
    }
}

#[tokio::test]
async fn team_bot_shares_files_but_keeps_each_employees_transcript_private() {
    let server = TestServer::start().await;
    let alice = server.session(ALICE).await;
    let bob = server.session(BOB).await;
    let workspace = dunce::canonicalize(server.data.path())
        .unwrap()
        .join("workspaces/team_bots")
        .join(BOT);
    assert_ne!(alice.session_id, bob.session_id);
    assert_eq!(alice.cwd, workspace);
    assert_eq!(bob.cwd, workspace);
    assert!(alice.source_repo_cwd.is_none());

    server.submit(&alice, ALICE, "seed workspace file").await;
    server.wait_turns(&alice.session_id, 1).await;
    let file = workspace.join("oss-repo/patched.txt");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "seeded by Alice\n");
    server
        .submit(&bob, BOB, "read and extend workspace file")
        .await;
    server.wait_turns(&bob.session_id, 1).await;
    assert_eq!(
        std::fs::read_to_string(file).unwrap(),
        "seeded by Alice\nextended by Bob\n"
    );

    let sessions: Vec<SessionMeta> = server
        .client
        .get(format!("{}/api/sessions", server.base))
        .header("X-EA-Principal", BOB)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!sessions.iter().any(|s| s.session_id == alice.session_id));
    assert_eq!(
        server
            .submit_op(
                &alice,
                BOB,
                json!({ "type": "user_turn", "prompt": "private" })
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn team_bot_runs_fifo_and_projects_the_same_live_queue_to_every_employee() {
    let server = TestServer::start().await;
    let [alice, bob, carol] = [
        server.session(ALICE).await,
        server.session(BOB).await,
        server.session(CAROL).await,
    ];
    server.submit(&alice, ALICE, T1).await;
    server.wait_queue(|q| q.active.is_some()).await;
    server.submit(&bob, BOB, T2).await;
    server.submit(&carol, CAROL, T3).await;
    server.wait_queue(|q| q.queued.len() == 2).await;
    assert!(
        server
            .llm
            .calls
            .lock()
            .await
            .iter()
            .all(|prompt| prompt == T1)
    );

    for principal in [ALICE, BOB, CAROL] {
        let snapshot = server.work(principal).await;
        let active = snapshot.active.unwrap();
        assert_eq!(active.caller_display_name, "Alice Chen");
        assert_eq!(active.prompt_summary, T1);
        assert_eq!(active.status, TeamBotQueueStatus::Running);
        assert!(!active.can_cancel);
        assert_eq!(
            snapshot
                .queued
                .iter()
                .map(|t| (t.position, t.caller_id.as_str(), t.prompt_summary.as_str()))
                .collect::<Vec<_>>(),
            [(1, BOB, T2), (2, CAROL, T3)]
        );
        if principal == BOB {
            assert!(snapshot.queued[0].can_cancel);
            assert!(!snapshot.queued[1].can_cancel);
        }
    }

    server.llm.gate.add_permits(1);
    for session in [&alice, &bob, &carol] {
        server.wait_turns(&session.session_id, 1).await;
    }
    server
        .wait_queue(|q| q.active.is_none() && q.queued.is_empty())
        .await;
    assert_eq!(*server.llm.calls.lock().await, [T1, T2, T3]);
}

#[tokio::test]
async fn team_bot_replies_to_duplicate_and_notifies_watcher_in_their_own_chat() {
    let server = TestServer::start().await;
    let [alice, bob] = [server.session(ALICE).await, server.session(BOB).await];
    server
        .submit(
            &alice,
            ALICE,
            "HOLD 升级 fast-xml-parser 修复 CVE-2024-41818 漏洞",
        )
        .await;
    server.wait_queue(|q| q.active.is_some()).await;
    server
        .submit(
            &bob,
            BOB,
            "请帮我修复 fast-xml-parser 的 CVE-2024-41818 安全漏洞",
        )
        .await;
    let events = server.wait_turns(&bob.session_id, 1).await;
    assert!(events.iter().any(|event| matches!(&event.msg, EventMsg::TurnStarted {
        duplicate_task: Some(task), ..
    } if task.caller_name == "Alice Chen (E1001)" && task.status == TeamBotQueueStatus::Running && task.subscribed)));
    assert!(events.iter().any(|event| matches!(&event.msg, EventMsg::TextDelta { delta, .. } if delta.contains("Alice Chen"))));
    assert!(server.work(BOB).await.queued.is_empty());

    server
        .submit(
            &alice,
            ALICE,
            "Please patch CVE-2024-41818 in fast-xml-parser",
        )
        .await;
    server.wait_turns(&alice.session_id, 1).await;
    assert!(server.work(BOB).await.active.is_some());
    server
        .submit(&bob, BOB, "升级 lodash 修复 CVE-2021-23337")
        .await;
    let queue = server.wait_queue(|q| q.queued.len() == 1).await;
    assert_eq!(
        queue.queued[0].prompt_summary,
        "升级 lodash 修复 CVE-2021-23337"
    );
    assert!(
        server
            .llm
            .calls
            .lock()
            .await
            .iter()
            .all(|call| call.starts_with("HOLD"))
    );
    server.llm.gate.add_permits(1);
    server.wait_turns(&bob.session_id, 2).await;

    let notifications: Value = server
        .client
        .get(format!("{}/api/notifications", server.base))
        .header("X-EA-Principal", BOB)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let notice = notifications["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "team_bot_task_status")
        .unwrap();
    assert_eq!(notice["title"], "completed");
    assert_eq!(notice["target_session_id"], bob.session_id);
    assert!(notice.get("report_session_id").is_none_or(Value::is_null));
    assert_eq!(server.llm.calls.lock().await.len(), 2);
}

#[tokio::test]
async fn cancelling_a_queued_team_bot_task_reindexes_other_entries_and_preserves_privacy() {
    let server = TestServer::start().await;
    let [alice, bob, carol] = [
        server.session(ALICE).await,
        server.session(BOB).await,
        server.session(CAROL).await,
    ];
    server.submit(&alice, ALICE, T1).await;
    server.wait_queue(|q| q.active.is_some()).await;
    let secret = "plausible-sensitive-password";
    server
        .submit(&bob, BOB, &format!("{T2}\npassword={secret}"))
        .await;
    server.submit(&carol, CAROL, T3).await;
    let queue = server.wait_queue(|q| q.queued.len() == 2).await;
    assert_eq!(queue.queued[0].prompt_summary, "[REDACTED]");
    assert!(!serde_json::to_string(&queue).unwrap().contains(secret));
    assert_eq!(
        server.cancel(BOB, &queue.active.unwrap().queue_id).await,
        StatusCode::CONFLICT
    );
    // Carol has the Team Bot Admin role. Use a staff account without Bot permissions to test ownership.
    assert_eq!(
        server.cancel(BOB, &queue.queued[1].queue_id).await,
        StatusCode::FORBIDDEN
    );
    assert!(
        server
            .cancel(BOB, &queue.queued[0].queue_id)
            .await
            .is_success()
    );
    let queue = server.wait_queue(|q| q.queued.len() == 1).await;
    assert_eq!(queue.queued[0].caller_id, CAROL);
    assert_eq!(queue.queued[0].position, 1);
    assert!(server.events(&bob.session_id).iter().any(
        |event| matches!(&event.msg, EventMsg::TurnDequeued { reason, .. } if reason == "cancelled")
    ));
    assert!(
        server
            .events(&carol.session_id)
            .iter()
            .any(|event| matches!(event.msg, EventMsg::TurnQueued { position: 1, .. }))
    );
    server.llm.gate.add_permits(1);
    server.wait_turns(&carol.session_id, 1).await;
    assert_eq!(*server.llm.calls.lock().await, [T1, T3]);
}

#[tokio::test]
async fn team_bot_workspace_binding_requires_management_and_validates_the_canonical_directory() {
    let server = TestServer::start().await;
    let directory = tempfile::tempdir().unwrap();
    let path = format!("{}/api/agents/{BOT}", server.base);
    for (principal, workspace, expected) in [
        (BOB, directory.path(), StatusCode::FORBIDDEN),
        (ALICE, server.data.path(), StatusCode::BAD_REQUEST),
        (
            ALICE,
            server.data.path().parent().unwrap(),
            StatusCode::BAD_REQUEST,
        ),
        (ALICE, directory.path(), StatusCode::OK),
    ] {
        let result = server
            .client
            .patch(&path)
            .header("X-EA-Principal", principal)
            .json(&json!({"default_workspace_cwd": workspace}))
            .send()
            .await
            .unwrap();
        assert_eq!(
            result.status(),
            expected,
            "{}",
            result.text().await.unwrap()
        );
    }
    let workspace = dunce::canonicalize(directory.path()).unwrap();
    assert_eq!(server.session(BOB).await.cwd, workspace);
    assert_eq!(
        Path::new(&server.work(BOB).await.shared_workspace_cwd),
        workspace
    );
    let result = server
        .client
        .patch(&path)
        .header("X-EA-Principal", ALICE)
        .json(&json!({"default_workspace_cwd": null}))
        .send()
        .await
        .unwrap();
    assert_eq!(result.status(), StatusCode::OK);
    assert!(
        server
            .session(BOB)
            .await
            .cwd
            .ends_with(format!("workspaces/team_bots/{BOT}"))
    );
}

#[tokio::test]
async fn team_bot_semantic_classifier_only_receives_eligible_redacted_projections() {
    let server = TestServer::start().await;
    server.state.config.write().provider.kind = ProviderKind::OpenAiCompat;
    let [alice, bob] = [server.session(ALICE).await, server.session(BOB).await];
    server
        .submit(&alice, ALICE, "HOLD alpha beta gamma delta")
        .await;
    server.wait_queue(|q| q.active.is_some()).await;
    server
        .submit(&bob, BOB, "alpha beta epsilon zeta eta")
        .await;
    server.wait_queue(|q| q.queued.len()==1).await;
    assert!(server.llm.semantic_requests.lock().await.is_empty());
    let second_alice = server.session(ALICE).await;
    server.submit(&second_alice, ALICE, "alpha beta omega lambda password=private-value").await;
    let queued=server.wait_queue(|q|q.queued.len()==2).await.queued;
    assert_eq!(queued[1].prompt_summary,"[REDACTED]");
    assert!(server.llm.semantic_requests.lock().await.is_empty());
    server.llm.gate.add_permits(1);
    server.wait_turns(&bob.session_id, 1).await;
}

#[tokio::test]
async fn team_bot_routine_and_direct_group_mention_compete_for_the_same_queue() {
    let server = TestServer::start().await;
    let alice = server.session(ALICE).await;
    server.submit(&alice, ALICE, T1).await;
    server.wait_queue(|q| q.active.is_some()).await;

    let routine: RoutineRecord = serde_json::from_value(json!({
        "id": "queue-check", "name": "Scheduled audit", "cwd": alice.cwd, "prompt": "routine audit",
        "mode": AgentMode::Execute, "trigger": RoutineTrigger::Webhook, "webhook_secret": "",
        "enabled": true, "created_at_ms": 1, "agent_id": BOT, "created_by": ALICE,
    }))
    .unwrap();
    let routine_id = server
        .state
        .execute_routine(routine, None, "test")
        .await
        .unwrap();
    server.wait_queue(|q| q.queued.len() == 1).await;
    let group: ea_protocol::AgentProfile = server
        .client
        .post(format!("{}/api/groups", server.base))
        .header("X-EA-Principal", ALICE)
        .json(
            &json!({"name":"Queue group","member_agent_ids":[BOT],"human_member_ids":[ALICE, BOB]}),
        )
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let room: SessionMeta = server
        .client
        .post(format!("{}/api/agents/{}/sessions", server.base, group.id))
        .header("X-EA-Principal", ALICE)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    server
        .submit_op(
            &room,
            BOB,
            json!({
                "type":"user_turn", "prompt":"group report", "mentioned_agent_ids":[BOT],
            }),
        )
        .await
        .error_for_status()
        .unwrap();
    let queue = server.wait_queue(|q| q.queued.len() == 2).await;
    assert_eq!(queue.queued[0].session_id, routine_id);
    assert_eq!(queue.queued[0].prompt_summary, "routine audit");
    assert_eq!(queue.queued[1].prompt_summary, "group report");
    assert_eq!(queue.queued[1].caller_id, BOB);
    server.llm.gate.add_permits(1);
    server.wait_turns(&room.session_id, 1).await;
    server
        .wait_queue(|q| q.active.is_none() && q.queued.is_empty())
        .await;
    assert_eq!(
        *server.llm.calls.lock().await,
        [T1, "routine audit", "group report"]
    );
}

#[tokio::test]
async fn approval_keeps_the_shared_slot_and_exposes_its_live_status() {
    let server = TestServer::start().await;
    server
        .client
        .patch(format!("{}/api/agents/{BOT}", server.base))
        .header("X-EA-Principal", ALICE)
        .json(&json!({ "default_security": "strict_ask" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    server.state.config.write().provider.kind = ProviderKind::OpenAiCompat;
    let [alice, bob] = [server.session(ALICE).await, server.session(BOB).await];
    server.submit(&alice, ALICE, "seed workspace file").await;
    let snapshot = server
        .wait_queue(|q| {
            q.active
                .as_ref()
                .is_some_and(|task| task.status == TeamBotQueueStatus::WaitingApproval)
        })
        .await;
    assert_eq!(
        snapshot.active.unwrap().current_step.as_deref(),
        Some("waiting_approval")
    );
    let approval = server
        .events(&alice.session_id)
        .into_iter()
        .find_map(|event| match event.msg {
            EventMsg::ApprovalRequired { approval_id, .. } => Some(approval_id),
            _ => None,
        })
        .unwrap();

    // The shared workspace stays reserved, but the global sampler can classify.
    assert_eq!(server.state.inference_scheduler.snapshot().running, 0);
    server.submit(&bob, BOB, "inspect workspace file").await;
    server.wait_queue(|q| q.queued.len() == 1).await;
    assert_eq!(server.llm.semantic_requests.lock().await.len(),1);
    let read_only: TeamBotQueueSnapshot = server
        .client
        .get(format!("{}/api/agents/{BOT}/queue", server.base))
        .header("X-EA-Principal", BOB)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        read_only.active.unwrap().status,
        TeamBotQueueStatus::WaitingApproval
    );
    assert_eq!(read_only.queued[0].caller_id, BOB);
    assert!(server.llm.calls.lock().await.is_empty());
    server.submit_op(&alice, ALICE, json!({
        "type":"approval_decision", "approval_id":approval, "decision":{"kind":"approve_once"},
    })).await.error_for_status().unwrap();
    server.wait_turns(&bob.session_id, 1).await;
    assert!(bob.cwd.join("oss-repo/patched.txt").is_file());
    assert_eq!(*server.llm.calls.lock().await, ["seed workspace file", "inspect workspace file"]);
}
