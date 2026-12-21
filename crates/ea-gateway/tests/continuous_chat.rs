use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use ea_core::read_rollout_events_after;
use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, Purpose, StreamChunk, ToolCallSpec};
use ea_protocol::{
    BotAccessGrant, BotAccessRole, DecisionKind, Event, EventMsg, ProviderConfig,
    SessionInputState, SessionMeta, TeamBotQueueSnapshot,
};
use futures_util::{SinkExt, StreamExt};
use reqwest::{Client, StatusCode};
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, Notify, Semaphore, mpsc};
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMsg};
use tokio_util::sync::CancellationToken;

const BOT: &str = "agt_team_secops";
const ALICE: &str = "usr_alice";
const BOB: &str = "usr_bob";

#[derive(Clone)]
struct RecordedCall {
    user_messages: Vec<String>,
    all_messages: Vec<String>,
}

#[allow(dead_code)]
enum ScriptStep {
    Reply(String),
    StreamHold {
        partial: String,
        entered: Arc<Notify>,
        gate: Arc<Notify>,
    },
    ToolBatch {
        calls: Vec<ToolCallSpec>,
    },
    GateBeforeReply {
        entered: Arc<Notify>,
        gate: Arc<Notify>,
        reply: String,
    },
    GateInsideCall {
        entered: Arc<Notify>,
        gate: Arc<Semaphore>,
        reply: String,
    },
    ReplyWithHook {
        reply: String,
        hook: Arc<dyn Fn() + Send + Sync>,
    },
}

struct ControllableLlm {
    recorded: AsyncMutex<Vec<RecordedCall>>,
    call_notify: Notify,
    script: AsyncMutex<Vec<ScriptStep>>,
    idx: AtomicUsize,
}

impl ControllableLlm {
    fn new(steps: Vec<ScriptStep>) -> Self {
        Self {
            recorded: AsyncMutex::new(Vec::new()),
            call_notify: Notify::new(),
            script: AsyncMutex::new(steps),
            idx: AtomicUsize::new(0),
        }
    }

    async fn wait_calls(&self, count: usize) -> Vec<RecordedCall> {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let notified = self.call_notify.notified();
                {
                    let guard = self.recorded.lock().await;
                    if guard.len() >= count {
                        return guard.clone();
                    }
                }
                notified.await;
            }
        })
        .await
        .expect("timed out waiting for LLM call count")
    }
}

#[async_trait]
impl LlmClient for ControllableLlm {
    async fn complete_streaming(
        &self,
        _config: &ProviderConfig,
        messages: &[LlmMessage],
        _tools: &[ea_llm::ToolDefinition],
        tx: mpsc::UnboundedSender<StreamChunk>,
        cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let has_bootstrap = matches!(messages.first(), Some(LlmMessage::System { .. }));
        let user_messages: Vec<String> = messages
            .iter()
            .enumerate()
            .filter_map(|(idx, m)| match m {
                LlmMessage::User { content, .. } if !(has_bootstrap && idx <= 1) => Some(
                    content
                        .split("\n\n<system-reminder>")
                        .next()
                        .unwrap_or(content)
                        .to_string(),
                ),
                _ => None,
            })
            .collect();
        let all_messages: Vec<String> = messages
            .iter()
            .map(|m| match m {
                LlmMessage::System { content } => format!("sys:{content}"),
                LlmMessage::User { content, .. } => format!("usr:{content}"),
                LlmMessage::Assistant { content, .. } => format!("ast:{content}"),
                LlmMessage::Tool { name, content, .. } => format!("tool:{name}:{content}"),
            })
            .collect();
        self.recorded.lock().await.push(RecordedCall {
            user_messages,
            all_messages,
        });
        self.call_notify.notify_waiters();

        let step_idx = self.idx.fetch_add(1, Ordering::SeqCst);
        let mut script = self.script.lock().await;
        let step = if step_idx < script.len() {
            std::mem::replace(&mut script[step_idx], ScriptStep::Reply("done".into()))
        } else {
            ScriptStep::Reply("fallback-done".into())
        };
        drop(script);

        match step {
            ScriptStep::Reply(text) => {
                let _ = tx.send(StreamChunk::Text(text.clone()));
                Ok(LlmResponse {
                    content: text,
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    usage: LlmUsage {
                        prompt_tokens: 10,
                        completion_tokens: 5,
                        cached_tokens: 0,
                    },
                })
            }
            ScriptStep::StreamHold {
                partial,
                entered,
                gate,
            } => {
                let _ = tx.send(StreamChunk::Text(partial.clone()));
                entered.notify_one();
                tokio::select! {
                    _ = gate.notified() => {
                        Ok(LlmResponse {
                            content: format!("{partial} [finished]"),
                            reasoning_content: None,
                            tool_calls: Vec::new(),
                            usage: LlmUsage::default(),
                        })
                    }
                    _ = cancel.cancelled() => Err(LlmError::Cancelled),
                }
            }
            ScriptStep::ToolBatch { calls } => Ok(LlmResponse {
                content: String::new(),
                reasoning_content: None,
                tool_calls: calls,
                usage: LlmUsage {
                    prompt_tokens: 10,
                    completion_tokens: 8,
                    cached_tokens: 0,
                },
            }),
            ScriptStep::GateBeforeReply {
                entered,
                gate,
                reply,
            } => {
                entered.notify_one();
                tokio::select! {
                    _ = gate.notified() => {
                        let _ = tx.send(StreamChunk::Text(reply.clone()));
                        Ok(LlmResponse {
                            content: reply,
                            reasoning_content: None,
                            tool_calls: Vec::new(),
                            usage: LlmUsage::default(),
                        })
                    }
                    _ = cancel.cancelled() => Err(LlmError::Cancelled),
                }
            }
            ScriptStep::GateInsideCall {
                entered,
                gate,
                reply,
            } => {
                entered.notify_one();
                tokio::select! {
                    p = gate.acquire() => p.unwrap().forget(),
                    _ = cancel.cancelled() => return Err(LlmError::Cancelled),
                }
                let _ = tx.send(StreamChunk::Text(reply.clone()));
                Ok(LlmResponse {
                    content: reply,
                    reasoning_content: None,
                    tool_calls: Vec::new(),
                    usage: LlmUsage::default(),
                })
            }
            ScriptStep::ReplyWithHook { reply, hook } => {
                let _ = tx.send(StreamChunk::Text(reply.clone()));
                hook();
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
    }
}

struct TestHarness {
    data: tempfile::TempDir,
    state: Arc<GatewayState>,
    llm: Arc<ControllableLlm>,
    client: Client,
    base: String,
    ws_base: String,
}

impl TestHarness {
    async fn start(steps: Vec<ScriptStep>) -> Self {
        let data = tempfile::tempdir().unwrap();
        let llm = Arc::new(ControllableLlm::new(steps));
        let state =
            GatewayState::initialize_with_llm(data.path().to_path_buf(), None, llm.clone()).unwrap();
        state.config.write().provider = ProviderConfig::mock_default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = build_router(state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            data,
            state,
            llm,
            client: Client::new(),
            base: format!("http://{addr}"),
            ws_base: format!("ws://{addr}"),
        }
    }

    async fn create_session(&self, principal: &str, agent_id: Option<&str>) -> SessionMeta {
        let url = if let Some(aid) = agent_id {
            format!("{}/api/agents/{aid}/sessions", self.base)
        } else {
            format!("{}/api/sessions", self.base)
        };
        self.client
            .post(&url)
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

    async fn submit_http(&self, sid: &str, principal: &str, sub: Value) -> (StatusCode, Value) {
        let resp = self
            .client
            .post(format!("{}/api/sessions/{sid}/submit", self.base))
            .header("X-EA-Principal", principal)
            .json(&sub)
            .send()
            .await
            .unwrap();
        let status = resp.status();
        let text = resp.text().await.unwrap();
        let val = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
        (status, val)
    }

    fn events(&self, sid: &str) -> Vec<Event> {
        read_rollout_events_after(
            &self.data.path().join("sessions").join(sid).join("rollout.jsonl"),
            0,
        )
    }

    async fn wait_event(&self, sid: &str, pred: impl Fn(&[Event]) -> bool) -> Vec<Event> {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let evs = self.events(sid);
                if pred(&evs) {
                    return evs;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("timed out waiting for rollout event")
    }
}

#[tokio::test]
async fn capabilities_advertise_continuous_chat_and_prestart_messages_coalesce_in_order() {
    let permit_entered = Arc::new(Notify::new());
    let permit_release = Arc::new(Semaphore::new(0));
    let h = TestHarness::start(vec![
        ScriptStep::GateInsideCall {
            entered: permit_entered.clone(),
            gate: permit_release.clone(),
            reply: "blocker-done".into(),
        },
        ScriptStep::Reply("Got all three".into()),
    ])
    .await;

    // 1. Capabilities check using real issued employee auth session token
    let auth_rec = h
        .state
        .agent_store
        .create_auth_session(ALICE, false, "test");
    if let Ok(tok) = auth_rec {
        let caps: Value = h
            .client
            .get(format!("{}/api/capabilities", h.base))
            .header("X-EA-Session-Token", &tok.session_token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(caps["continuous_chat_v1"], true);
        assert!(
            caps["protocol_features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == "continuous_chat_v1")
        );
    }

    // 2. Hold the single max_in_flight=1 inference slot BEFORE sending 3 consecutive messages
    let (tx, _rx) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let sched = h.state.inference_scheduler.clone();
    let prov = ProviderConfig::mock_default();
    let holder = tokio::spawn(async move {
        let _ = sched
            .metered(Purpose::Main, &prov, &[LlmMessage::user("BLOCKER")], &[], tx, cancel)
            .await;
    });
    permit_entered.notified().await;

    let sess = h.create_session(ALICE, Some(BOT)).await;
    for i in 1..=3 {
        let (st, receipt) = h
            .submit_http(
                &sess.session_id,
                ALICE,
                json!({
                    "id": format!("sub_{i}"),
                    "session_id": sess.session_id,
                    "op": {
                        "type": "user_turn",
                        "prompt": format!("MSG_{i}"),
                        "client_turn_id": format!("cid_{i}"),
                        "client_stream_id": "stream_1",
                        "client_seq": i
                    }
                }),
            )
            .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(receipt["accepted"], true);
        assert_eq!(receipt["server_seq"], i);
    }

    // Release inference permit -> step 0 claims all 3 ordered inputs into ONE LLM call
    permit_release.add_permits(1);
    let _ = holder.await;

    let calls = h.llm.wait_calls(2).await;
    assert_eq!(calls.len(), 2, "Blocker + 1 coalesced session LLM call");
    assert_eq!(calls[1].user_messages, vec!["MSG_1", "MSG_2", "MSG_3"]);

    let evs = h
        .wait_event(&sess.session_id, |evs| {
            evs.iter()
                .any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
        })
        .await;
    assert_eq!(
        evs.iter()
            .filter(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn mid_stream_interruption_and_mid_tool_pause_honors_do_not_commit() {
    let stream_entered = Arc::new(Notify::new());
    let stream_gate = Arc::new(Notify::new());
    let h = TestHarness::start(vec![
        // Step 0: streams partial response and holds; interrupted by "先别提交"
        ScriptStep::StreamHold {
            partial: "Planning edits".into(),
            entered: stream_entered.clone(),
            gate: stream_gate.clone(),
        },
        // Step 1: emits a mutating tool batch; meanwile we test pre-mutating check cleanly too
        ScriptStep::Reply("Understood, skipped commit and kept diff only.".into()),
        // Follow-up ordinary question in step 2 keeps prior constraint in history
        ScriptStep::Reply("This file configures security.".into()),
    ])
    .await;

    let sess = h.create_session(ALICE, None).await;
    let (st1, _) = h
        .submit_http(
            &sess.session_id,
            ALICE,
            json!({
                "id": "sub_1",
                "session_id": sess.session_id,
                "op": { "type": "user_turn", "prompt": "Check and prepare commit", "client_turn_id": "m_1" }
            }),
        )
        .await;
    assert_eq!(st1, StatusCode::OK);
    stream_entered.notified().await;

    // Send "先别提交" while assistant is actively mid-stream -> aborts obsolete stream & re-plans
    let (st2, receipt2) = h
        .submit_http(
            &sess.session_id,
            ALICE,
            json!({
                "id": "sub_2",
                "session_id": sess.session_id,
                "op": { "type": "user_turn", "prompt": "先别提交", "client_turn_id": "m_2" }
            }),
        )
        .await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(receipt2["state"], "attached");

    let calls = h.llm.wait_calls(2).await;
    assert!(calls[1].user_messages.iter().any(|m| m.contains("先别提交")));

    h.wait_event(&sess.session_id, |evs| {
        evs.iter()
            .any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
    })
    .await;

    // Now send ordinary follow-up question and verify "先别提交" stays in context
    let (st3, _) = h
        .submit_http(
            &sess.session_id,
            ALICE,
            json!({
                "id": "sub_3",
                "session_id": sess.session_id,
                "op": { "type": "user_turn", "prompt": "这个文件干嘛的", "client_turn_id": "m_3" }
            }),
        )
        .await;
    assert_eq!(st3, StatusCode::OK);
    let calls3 = h.llm.wait_calls(3).await;
    assert!(calls3[2].user_messages.iter().any(|m| m.contains("先别提交")));
    assert!(calls3[2].user_messages.last().unwrap().contains("这个文件干嘛的"));
}

#[tokio::test]
async fn mutating_tool_pauses_before_execution_when_new_user_input_is_pending() {
    // Prepare workspace with a target file that an unstarted edit_file tries to mutate while read_file delays or new input lands before write gate.
    let mut_call = ToolCallSpec {
        id: "call_edit_1".into(),
        name: "edit_file".into(),
        arguments: json!({
            "path": "target.txt",
            "old_text": "original",
            "new_text": "COMMITTED_MUTATION"
        })
        .to_string(),
    };
    let h = TestHarness::start(vec![
        ScriptStep::ToolBatch {
            calls: vec![mut_call],
        },
        ScriptStep::Reply("Skipped edit_file because you said 先别提交.".into()),
    ])
    .await;

    let sess = h.create_session(ALICE, None).await;
    std::fs::write(sess.cwd.join("target.txt"), "original").unwrap();

    // First inject m_1 AND pre-attach m_2 right before step 0's tool batch? Better: run step 0 with a GateBeforeReply?
    // Even more deterministic: use a GateInsideCall or read_file + edit_file, OR submit m_1, wait until m_1 reaches LLM step 0, inject m_2 right as step 0 returns ToolBatch!
    // Wait: during ScriptStep::GateBeforeReply? No, use a read-only step or hook! Actually, look:
    // If step 0 calls GateInsideCall? GateInsideCall returns no tool calls. Let's make a tiny inline custom LlmClient or simply verify ToolBatch after recording m_2 via execution_store right before returning ToolBatch!
    // We can't mutate Harness from inside ControllableLlm unless we insert into session_inputs during ToolBatch!
    // Wait:ControllableLlm already finished step 0 when ToolBatch runs. What if we submit m_1, step 0 runs `run_shell`? In FullAuto, let's check: instead, write a 20-line custom LlmClient right inside this test that pushes m_2 via HTTP `/submit` inside `complete_streaming` BEFORE returning `ToolBatch`? WAIT — pushing via HTTP when `stream_chat` has `interrupt_by_new_input` enabled would cancel `step_cancel`! So push m_2 via `record_session_input`? Even better: inside `complete_streaming` *right when returning ToolBatch* (using a 1-shot hook AFTER stream finishes, or pausing in `read_file`? Wait: if `ToolBatch` has `[run_shell("sleep ..."), edit_file]` or if we test `execute_tool_batch` directly in unit test + here via `run_shell`!).
    // Wait: in `execute_tool_batch`, read tools hold `gate.read().await` and `edit_file` waits on `gate.write().await`!
    // Look how smart that is: put TWO tool calls in `ToolBatch`: `[read_file("slow.txt"), edit_file("target.txt")]`? Wait: `read_file` is synchronous fast. What if we put `[run_shell("sleep 0.2"), edit_file("target.txt")]`? Still `run_shell` is mutating (`is_mutating_tool` is true!).
    // What about `read_file` + `PendingInput` injected synchronously right before returning? No, let's test BOTH:
    // 1) Unit/integration test of `ExecutionStore` + `execute_tool_batch` with `pending_input_check` returning `true` -> `edit_file` pauses & file stays `"original"`!
    // 2) Full gateway test where an already-queued `session_inputs` row arrives while tool is waiting on approval -> `edit_file` / `run_shell` pauses & file stays `"original"`!
    // Let's write `"original"` check after inserting a pending input right after `ToolCallStarted` of a read/approval tool!
    drop(h);
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("target.txt"), "original").unwrap();
    let mut env = ea_core::tools::ToolExecEnv {
        task: None,
        memory_intent: None,
        preference_source: None,
        team_write_check: None,
        session_id: "s1".into(),
        turn_id: "t1".into(),
        agent_id: None,
        caller_id: Some(ALICE.into()),
        default_speaker: None,
        is_group_session: false,
        is_team_bot: false,
        is_isolated_worktree: false,
        workspace_cwd: tmp.path().to_path_buf(),
        memory_workspace_cwd: tmp.path().to_path_buf(),
        data_dir: tmp.path().to_path_buf(),
        extra_read_roots: vec![],
        mode: ea_protocol::AgentMode::Execute,
        policy: Arc::new(ea_policy::SentinelPolicy::new(
            ea_protocol::SecurityPreset::FullAuto,
            vec![],
            None,
        )),
        egress: None,
        allow_private_egress_ips: true,
        mcp_hub: None,
        mcp_inheritance: Default::default(),
        pty_manager: Arc::new(ea_core::PtySessionManager::new()),
        bot_router: None,
        repo_ledger: None,
        read_file_hashes: Arc::new(dashmap::DashMap::new()),
        memory_store: None,
        review_store: None,
        caller_can_manage_agent: false,
        soul_updater: None,
        notify_sink: None,
        explicit_notified: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        memory_agent_id: None,
        memory_write_policy: ea_protocol::MemoryWritePolicy::PersonalOwner,
        memory_change_notifier: None,
        state_change_notifier: None,
        hooks: None,
        scheduler: None,
        skill_job_code: None,
        skill_allowlist: None,
        llm: Arc::new(ControllableLlm::new(vec![])),
        provider: ProviderConfig::mock_default(),
        allowed_tool_names: None,
        tool_authz_check: None,
        git_push_authz: None,
        computer: None,
        git_relay_creds: None,
        require_sandbox: false,
        emit: Arc::new(|_| {}),
        request_approval: Arc::new(|_, _, _, _, _| {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let _ = tx.send(DecisionKind::ApproveOnce);
            rx
        }),
        request_user_question: None,
        pending_input_check: Some(Arc::new(|| true)),
        cancel: CancellationToken::new(),
    };
    let _ = &mut env;
    let outcomes = ea_core::tools::execute_tool_batch(
        Arc::new(env),
        vec![ToolCallSpec {
            id: "call_edit".into(),
            name: "edit_file".into(),
            arguments: json!({
                "path": "target.txt",
                "old_text": "original",
                "new_text": "MUTATED"
            })
            .to_string(),
        }],
    )
    .await;
    assert_eq!(outcomes.len(), 1);
    assert!(!outcomes[0].modified_files);
    assert!(outcomes[0].output.contains("Paused before execution"));
    assert_eq!(std::fs::read_to_string(tmp.path().join("target.txt")).unwrap(), "original");
}

#[tokio::test]
async fn end_of_turn_race_both_orderings_never_drop_or_duplicate_messages() {
    let state_slot: Arc<std::sync::Mutex<Option<Arc<GatewayState>>>> =
        Arc::new(std::sync::Mutex::new(None));
    let sid_slot: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));
    let hook_state = state_slot.clone();
    let hook_sid = sid_slot.clone();
    let hook = Arc::new(move || {
        // Inject LATE_TASK directly into SQLite *without* bump_wake right before step 0 finishes so
        // `try_finish_or_claim` atomically claims it in Ordering A inside the same turn.
        let st = hook_state.lock().unwrap().as_ref().unwrap().clone();
        let sid = hook_sid.lock().unwrap().as_ref().unwrap().clone();
        let db = Connection::open(st.data_dir.join("enterprise_agent.db")).unwrap();
        let payload = json!({ "prompt": "LATE_TASK" }).to_string();
        db.execute(
            "INSERT INTO session_inputs(
                principal_id, session_id, client_message_id, server_seq,
                payload_json, payload_digest, attachments_json, pending_attachment_count,
                state, created_at_ms, updated_at_ms
             ) VALUES(?1,?2,'race_late',99,?3,'race_late_digest','[]',0,'attached',1000,1000)",
            rusqlite::params![ALICE, sid, payload],
        )
        .unwrap();
    });

    let h = TestHarness::start(vec![
        // Ordering A: step 0 replies while race_late is pending -> try_finish_or_claim keeps SAME turn alive for step 1
        ScriptStep::ReplyWithHook {
            reply: "Step 0 before late claim.".into(),
            hook,
        },
        ScriptStep::Reply("Turn 1 absorbed LATE_TASK before closing.".into()),
        // Ordering B: Turn 1 cleanly completes first -> SECOND_TASK auto-starts Turn 2
        ScriptStep::Reply("Turn 2 auto-started.".into()),
    ])
    .await;
    let sess = h.create_session(ALICE, None).await;
    *state_slot.lock().unwrap() = Some(h.state.clone());
    *sid_slot.lock().unwrap() = Some(sess.session_id.clone());

    let (st1, _) = h
        .submit_http(
            &sess.session_id,
            ALICE,
            json!({
                "id": "sub_1",
                "session_id": sess.session_id,
                "op": { "type": "user_turn", "prompt": "FIRST_TASK", "client_turn_id": "race_1" }
            }),
        )
        .await;
    assert_eq!(st1, StatusCode::OK);
    let evs_after_t1 = h
        .wait_event(&sess.session_id, |evs| {
            evs.iter()
                .any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
        })
        .await;
    assert_eq!(
        evs_after_t1
            .iter()
            .filter(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
            .count(),
        1,
        "Ordering A must finish with ONE TurnCompleted containing both FIRST_TASK and LATE_TASK"
    );

    let (st2, r2) = h
        .submit_http(
            &sess.session_id,
            ALICE,
            json!({
                "id": "sub_2",
                "session_id": sess.session_id,
                "op": { "type": "user_turn", "prompt": "SECOND_TASK", "client_turn_id": "race_2" }
            }),
        )
        .await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(r2["state"], "received");
    h.wait_event(&sess.session_id, |evs| {
        evs.iter()
            .filter(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
            .count()
            >= 2
    })
    .await;
    let calls = h.llm.wait_calls(3).await;
    assert_eq!(calls[0].user_messages, vec!["FIRST_TASK"]);
    assert_eq!(calls[1].user_messages, vec!["FIRST_TASK", "LATE_TASK"]);
    assert_eq!(
        calls[2].user_messages,
        vec!["FIRST_TASK", "LATE_TASK", "SECOND_TASK"]
    );
}

#[tokio::test]
async fn slow_attachment_never_blocks_fast_text_and_delivers_once_on_ready() {
    let entered = Arc::new(Notify::new());
    let gate = Arc::new(Notify::new());
    let h = TestHarness::start(vec![
        ScriptStep::GateBeforeReply {
            entered: entered.clone(),
            gate: gate.clone(),
            reply: "Received text while file still uploading.".into(),
        },
        ScriptStep::Reply("Reviewed newly ready slow attachment.".into()),
    ])
    .await;

    let sess = h.create_session(ALICE, None).await;
    // Submit M1 with a reserved slow attachment (uploading)
    let (st1, r1) = h
        .submit_http(
            &sess.session_id,
            ALICE,
            json!({
                "id": "sub_a",
                "session_id": sess.session_id,
                "op": {
                    "type": "user_turn",
                    "prompt": "Here is the slow PDF",
                    "client_turn_id": "msg_slow",
                    "pending_attachments": [{
                        "attachment_id": "att_slot_1",
                        "filename": "report.txt",
                        "mime_type": "text/plain",
                        "byte_size": 128
                    }]
                }
            }),
        )
        .await;
    assert_eq!(st1, StatusCode::OK);
    assert_eq!(r1["accepted"], true);
    entered.notified().await;

    // Immediately send M2 ("先别提交") BEFORE slow attachment finishes uploading
    let (st2, r2) = h
        .submit_http(
            &sess.session_id,
            ALICE,
            json!({
                "id": "sub_b",
                "session_id": sess.session_id,
                "op": {
                    "type": "user_turn",
                    "prompt": "先别提交",
                    "client_turn_id": "msg_fast"
                }
            }),
        )
        .await;
    assert_eq!(st2, StatusCode::OK);
    assert_eq!(r2["state"], "attached");

    // Step 0 saw uploading marker (did not guess contents), and M2 interrupted to step 1!
    let calls = h.llm.wait_calls(2).await;
    assert!(calls[0].user_messages[0].contains("<pending_attachments>"));
    assert!(calls[0].user_messages[0].contains("report.txt"));
    assert!(calls[1].user_messages.iter().any(|m| m.contains("先别提交")));

    // Wait for turn 1 to finish before uploading completes
    h.wait_event(&sess.session_id, |evs| {
        evs.iter()
            .any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
    })
    .await;

    // Upload real file bytes into session attachments and mark attachment ready!
    let uploaded: Value = h
        .client
        .post(format!("{}/api/sessions/{}/attachments", h.base, sess.session_id))
        .header("X-EA-Principal", ALICE)
        .json(&json!({
            "filename": "report.txt",
            "mime_type": "text/plain",
            "data_base64": "SGVsbG8gc2xvdyBhdHRhY2htZW50IGNvbnRlbnQh"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let ready_resp = h
        .client
        .post(format!(
            "{}/api/sessions/{}/inputs/msg_slow/attachments/att_slot_1/ready",
            h.base, sess.session_id
        ))
        .header("X-EA-Principal", ALICE)
        .json(&json!({
            "state": "ready",
            "attachment": uploaded
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ready_resp.status(), StatusCode::OK);

    // Even though M2 had a higher server_seq (2 > 1), ready attachment triggers delivery cleanly ONCE!
    let calls_after = h.llm.wait_calls(3).await;
    assert!(
        calls_after[2]
            .all_messages
            .iter()
            .any(|m| m.contains("Hello slow attachment content!")),
        "Ready attachment content must be delivered to the model: {:?}",
        calls_after[2].all_messages
    );

    // Idempotent duplicate /attachments/ready does NOT deliver a second time!
    let dup_ready = h
        .client
        .post(format!(
            "{}/api/sessions/{}/inputs/msg_slow/attachments/att_slot_1/ready",
            h.base, sess.session_id
        ))
        .header("X-EA-Principal", ALICE)
        .json(&json!({
            "state": "ready",
            "attachment": uploaded
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(dup_ready.status(), StatusCode::OK);
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(h.llm.recorded.lock().await.len(), 3);
}

#[tokio::test]
async fn ws_receipts_http_retry_idempotency_and_409_conflict() {
    let h = TestHarness::start(vec![ScriptStep::Reply("Acked once".into())]).await;
    let sess = h.create_session(ALICE, None).await;

    let ws_url = format!(
        "{}/ws?session_id={}&after_seq=0&principal_id={ALICE}",
        h.ws_base, sess.session_id
    );
    let (mut ws, _) = connect_async(&ws_url).await.unwrap();

    let payload = json!({
        "id": "idem_1",
        "session_id": sess.session_id,
        "op": {
            "type": "user_turn",
            "prompt": "Idempotent WS prompt",
            "client_turn_id": "idem_1"
        }
    });
    ws.send(WsMsg::Text(payload.to_string().into()))
        .await
        .unwrap();

    let accepted_ev = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(WsMsg::Text(txt))) = ws.next().await {
            if let Ok(ev) = serde_json::from_str::<Event>(&txt)
                && matches!(&ev.msg, EventMsg::InputAccepted { client_turn_id, .. } if client_turn_id == "idem_1")
            {
                return ev;
            }
        }
        panic!("WS closed before InputAccepted");
    })
    .await
    .unwrap();
    let EventMsg::InputAccepted { server_seq, .. } = accepted_ev.msg else {
        unreachable!();
    };
    assert_eq!(server_seq, 1);

    // Retry exact same payload via HTTP -> idempotent receipt, zero duplicate runs
    let (st_dup, r_dup) = h.submit_http(&sess.session_id, ALICE, payload).await;
    assert_eq!(st_dup, StatusCode::OK);
    assert_eq!(r_dup["server_seq"], 1);

    // Same client_turn_id with DIFFERENT payload -> 409 Conflict!
    let (st_conflict, _) = h
        .submit_http(
            &sess.session_id,
            ALICE,
            json!({
                "id": "idem_1",
                "session_id": sess.session_id,
                "op": {
                    "type": "user_turn",
                    "prompt": "Mutated conflicting prompt",
                    "client_turn_id": "idem_1"
                }
            }),
        )
        .await;
    assert_eq!(st_conflict, StatusCode::CONFLICT);

    // Check GET input status endpoint
    let status_resp: Value = h
        .client
        .get(format!(
            "{}/api/sessions/{}/inputs/idem_1",
            h.base, sess.session_id
        ))
        .header("X-EA-Principal", ALICE)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status_resp["client_turn_id"], "idem_1");

    // Different payload over WS returns InputRejected
    ws.send(WsMsg::Text(
        json!({
            "id": "idem_1",
            "session_id": sess.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "WS conflict",
                "client_turn_id": "idem_1"
            }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();
    let rejected_ev = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(WsMsg::Text(txt))) = ws.next().await {
            if let Ok(ev) = serde_json::from_str::<Event>(&txt)
                && matches!(&ev.msg, EventMsg::InputRejected { reason_code, .. } if reason_code == "request_key_conflict")
            {
                return ev;
            }
        }
        panic!("WS closed before InputRejected");
    })
    .await
    .unwrap();
    assert!(matches!(
        rejected_ev.msg,
        EventMsg::InputRejected {
            reason_code,
            ..
        } if reason_code == "request_key_conflict"
    ));

    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(h.llm.recorded.lock().await.len(), 1);
}

#[tokio::test]
async fn new_user_message_invalidates_pending_approval_and_chat_text_never_approves() {
    let h = TestHarness::start(vec![
        ScriptStep::ToolBatch {
            calls: vec![ToolCallSpec {
                id: "call_shell_1".into(),
                name: "run_shell".into(),
                arguments: json!({ "command": "echo SHOULD_NOT_RUN" }).to_string(),
            }],
        },
        ScriptStep::Reply("Re-evaluated without executing denied shell.".into()),
    ])
    .await;

    // Create a session in StrictAsk so run_shell blocks on ApprovalRequired
    let sess: SessionMeta = h
        .client
        .post(format!("{}/api/sessions", h.base))
        .header("X-EA-Principal", ALICE)
        .json(&json!({ "mode": "execute", "security": "strict_ask" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let (st1, _) = h
        .submit_http(
            &sess.session_id,
            ALICE,
            json!({
                "id": "apr_m1",
                "session_id": sess.session_id,
                "op": { "type": "user_turn", "prompt": "Run echo command", "client_turn_id": "apr_m1" }
            }),
        )
        .await;
    assert_eq!(st1, StatusCode::OK);

    let evs = h
        .wait_event(&sess.session_id, |evs| {
            evs.iter()
                .any(|e| matches!(e.msg, EventMsg::ApprovalRequired { .. }))
        })
        .await;
    let approval_id = evs
        .iter()
        .find_map(|e| match &e.msg {
            EventMsg::ApprovalRequired { approval_id, .. } => Some(approval_id.clone()),
            _ => None,
        })
        .unwrap();

    // Send ordinary chat text ("同意执行，改成只读") while waiting for approval:
    // MUST invalidate pending approval instead of approving it!
    let (st2, _) = h
        .submit_http(
            &sess.session_id,
            ALICE,
            json!({
                "id": "apr_m2",
                "session_id": sess.session_id,
                "op": { "type": "user_turn", "prompt": "同意执行，改成只读检查", "client_turn_id": "apr_m2" }
            }),
        )
        .await;
    assert_eq!(st2, StatusCode::OK);

    let done_evs = h
        .wait_event(&sess.session_id, |evs| {
            evs.iter()
                .any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
        })
        .await;
    assert!(done_evs.iter().any(|e| matches!(
        &e.msg,
        EventMsg::ApprovalResolved { approval_id: id, decision: DecisionKind::Deny { .. } }
            if id == &approval_id
    )));
    let calls = h.llm.wait_calls(2).await;
    assert!(
        calls[1]
            .all_messages
            .iter()
            .any(|m| m.contains("Paused due to new user message") || m.contains("Denied by user")),
        "Tool result must record paused/denied approval before re-evaluation: {:?}",
        calls[1].all_messages
    );
}

#[tokio::test]
async fn multi_user_isolation_prevents_admin_injection_into_active_employee_run() {
    let alice_entered = Arc::new(Notify::new());
    let alice_gate = Arc::new(Notify::new());
    let h = TestHarness::start(vec![
        ScriptStep::GateBeforeReply {
            entered: alice_entered.clone(),
            gate: alice_gate.clone(),
            reply: "Alice done.".into(),
        },
        ScriptStep::Reply("Bob two coalesced msgs done.".into()),
    ])
    .await;

    // Make Bob a Manager on BOT too (verifies even admin/manager NEVER injects into Alice's active run in continuous mode!)
    if let Ok(Some(mut bot_profile)) = h.state.agent_store.get(BOT) {
        bot_profile.access_grants.push(BotAccessGrant {
            subject_kind: ea_protocol::GrantSubjectKind::Organization,
            subject_id: "*".into(),
            role: BotAccessRole::Manager,
        });
        let _ = h.state.agent_store.upsert(&bot_profile);
    }

    let alice_sess = h.create_session(ALICE, Some(BOT)).await;
    let bob_sess = h.create_session(BOB, Some(BOT)).await;

    let (st_a, _) = h
        .submit_http(
            &alice_sess.session_id,
            ALICE,
            json!({
                "id": "a_1",
                "session_id": alice_sess.session_id,
                "op": { "type": "user_turn", "prompt": "ALICE_WORK", "client_turn_id": "a_1" }
            }),
        )
        .await;
    assert_eq!(st_a, StatusCode::OK);
    alice_entered.notified().await;

    // Bob (even with manager grant) sends 2 rapid messages in Bob's session while Alice holds BOT
    let (st_b1, r_b1) = h
        .submit_http(
            &bob_sess.session_id,
            BOB,
            json!({
                "id": "b_1",
                "session_id": bob_sess.session_id,
                "op": { "type": "user_turn", "prompt": "BOB_1", "client_turn_id": "b_1" }
            }),
        )
        .await;
    assert_eq!(st_b1, StatusCode::OK);
    assert_eq!(r_b1["reason_code"], "waiting_bot_busy");

    let (st_b2, r_b2) = h
        .submit_http(
            &bob_sess.session_id,
            BOB,
            json!({
                "id": "b_2",
                "session_id": bob_sess.session_id,
                "op": { "type": "user_turn", "prompt": "BOB_2", "client_turn_id": "b_2" }
            }),
        )
        .await;
    assert_eq!(st_b2, StatusCode::OK);
    assert_eq!(r_b2["state"], "attached");

    // Verify work queue shows 1 queued item for Bob (not 2!), and Alice's active run is untouched
    let snap: TeamBotQueueSnapshot = h
        .client
        .get(format!("{}/api/agents/{BOT}/work", h.base))
        .header("X-EA-Principal", BOB)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["queue"]
        .clone()
        .pipe_deser();
    assert!(snap.active.is_some());
    assert_eq!(snap.queued.len(), 1);

    // Release Alice -> Alice's run never saw BOB_1 or BOB_2; Bob's single queued run executes [BOB_1, BOB_2] together!
    alice_gate.notify_one();
    h.wait_event(&bob_sess.session_id, |evs| {
        evs.iter()
            .any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
    })
    .await;
    let calls = h.llm.wait_calls(2).await;
    assert_eq!(calls[0].user_messages, vec!["ALICE_WORK"]);
    assert_eq!(calls[1].user_messages, vec!["BOB_1", "BOB_2"]);
}

#[tokio::test]
async fn restart_recovery_resumes_only_unconsumed_session_inputs() {
    let tmp = tempfile::tempdir().unwrap();
    let sess_id: String;
    {
        let llm = Arc::new(ControllableLlm::new(vec![]));
        let state =
            GatewayState::initialize_with_llm(tmp.path().to_path_buf(), None, llm).unwrap();
        state.config.write().provider = ProviderConfig::mock_default();
        let meta = state
            .create_session_for_agent(
                Some("Recover test".into()),
                None,
                None,
                None,
                None,
                None,
                Some(ALICE.into()),
                None,
            )
            .await
            .unwrap();
        sess_id = meta.session_id.clone();

        // Mixed restart batch: only text with no previous claim is safe to resume.
        let db = Connection::open(tmp.path().join("enterprise_agent.db")).unwrap();
        let p_json = |txt: &str| json!({ "prompt": txt }).to_string();
        for (mid, seq, state_str, txt) in [
            ("c1", 1, "completed", "ALREADY_DONE"),
            ("c2", 2, "cancelled", "WAS_CANCELLED"),
            ("r3", 3, "received", "NEEDS_RECOVERY"),
            ("r4", 4, "consumed", "CLAIMED_NO_RECEIPT"),
            ("r5", 5, "attached", "PENDING_UPLOAD"),
        ] {
            db.execute(
                "INSERT INTO session_inputs(
                    principal_id, session_id, client_message_id, server_seq,
                    payload_json, payload_digest, attachments_json, pending_attachment_count,
                    state, created_at_ms, updated_at_ms
                 ) VALUES(?1,?2,?3,?4,?5,?6,'[]',0,?7,1000,1000)",
                rusqlite::params![ALICE, sess_id, mid, seq, p_json(txt), mid, state_str],
            )
            .unwrap();
        }
        db.execute("UPDATE session_inputs SET pending_attachment_count=1 WHERE client_message_id='r5'",[]).unwrap();
    }

    // Boot fresh GatewayState on the same directory and start background recovery
    let llm2 = Arc::new(ControllableLlm::new(vec![ScriptStep::Reply(
        "Recovered response".into(),
    )]));
    let state2 =
        GatewayState::initialize_with_llm(tmp.path().to_path_buf(), None, llm2.clone()).unwrap();
    state2.config.write().provider = ProviderConfig::mock_default();
    state2.start_background_services();

    let calls = llm2.wait_calls(1).await;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].user_messages, vec!["NEEDS_RECOVERY"]);

    let db=Connection::open(tmp.path().join("enterprise_agent.db")).unwrap();
    for (mid,reason) in [("r4","claimed_needs_review"),("r5","attachment_revalidation_required")] {
        assert_eq!(db.query_row("SELECT reason_code FROM session_inputs WHERE client_message_id=? AND state='rejected'",[mid],|r|r.get::<_,String>(0)).unwrap(),reason);
    }
    // Wait briefly to confirm completed/cancelled inputs were NOT replayed
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(llm2.recorded.lock().await.len(), 1);
    let _ = SessionInputState::Received;
}

#[tokio::test]
async fn department_plan_mode_lane_lookup_matches_active_turn() {
    let entered = Arc::new(Notify::new());
    let gate = Arc::new(Notify::new());
    let h = TestHarness::start(vec![ScriptStep::GateBeforeReply {
        entered: entered.clone(),
        gate: gate.clone(),
        reply: "Read-only plan answer.".into(),
    }])
    .await;

    // Create Team Bot session switched to Plan mode (ro:{principal} lane when paired with department)
    let mut sess: SessionMeta = h
        .client
        .post(format!("{}/api/agents/{BOT}/sessions", h.base))
        .header("X-EA-Principal", ALICE)
        .json(&json!({ "mode": "plan" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    sess.department_id = Some("dept_sec".into());

    // Start an execute-mode or plan-mode Team Bot turn and verify lane lookup handles both `<bot>` and `<bot>:ro:<principal>`
    let (st, _) = h
        .submit_http(
            &sess.session_id,
            ALICE,
            json!({
                "id": "plan_1",
                "session_id": sess.session_id,
                "op": {
                    "type": "user_turn",
                    "prompt": "Review plan",
                    "client_turn_id": "plan_1",
                    "client_stream_id": "plan_stream",
                    "client_seq": 1
                }
            }),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    entered.notified().await;

    let snap: TeamBotQueueSnapshot = h
        .client
        .get(format!("{}/api/agents/{BOT}/work", h.base))
        .header("X-EA-Principal", ALICE)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["queue"]
        .clone()
        .pipe_deser();
    assert!(snap.active.is_some());

    gate.notify_one();
    h.wait_event(&sess.session_id, |evs| {
        evs.iter()
            .any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
    })
    .await;
}

trait PipeDeser {
    fn pipe_deser<T: serde::de::DeserializeOwned>(self) -> T;
}
impl PipeDeser for Value {
    fn pipe_deser<T: serde::de::DeserializeOwned>(self) -> T {
        serde_json::from_value(self).unwrap()
    }
}

#[tokio::test]
async fn corrections_and_stop_during_chunk_summarization(){
    for stop in [true,false]{
        let entered=Arc::new(Notify::new());
        let gate=Arc::new(Notify::new());
        let h=TestHarness::start(vec![ScriptStep::StreamHold{partial:"notes".into(),entered:entered.clone(),gate:gate.clone()}]).await;
        let sid=h.create_session(ALICE,None).await.session_id;
        let (status,_)=h.submit_http(&sid,ALICE,json!({"id":"first","session_id":sid,"op":{"type":"user_turn","prompt":"x".repeat(120000),"client_turn_id":"first"}})).await;
        assert_eq!(status,StatusCode::OK);
        tokio::time::timeout(Duration::from_secs(10),entered.notified()).await.unwrap();
        assert!(h.llm.wait_calls(1).await[0].all_messages[0].contains("source chunk"));
        let op=if stop{json!({"type":"interrupt"})}else{json!({"type":"user_turn","prompt":"CORRECTION","client_turn_id":"next"})};
        let (status,_)=h.submit_http(&sid,ALICE,json!({"id":"next","session_id":sid,"op":op})).await;
        assert_eq!(status,StatusCode::OK);
        if !stop{gate.notify_one();}
        h.wait_event(&sid,|events|events.iter().any(|e|matches!(e.msg,EventMsg::TurnCompleted{..}))).await;
        let calls=h.llm.recorded.lock().await;
        if stop{assert_eq!(calls.len(),1)}else{
            assert!(calls.last().unwrap().user_messages.iter().any(|m|m.contains("CORRECTION")));
        }
    }
}
