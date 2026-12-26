//! Stage E (§7) Integration Tests:
//! Cross-Bot conversations, durable passive inbox delivery, restart recovery,
//! collaboration policy matrix & budget governance, headless service triggers,
//! and versioned `shared/` deliverables with optimistic locking, secret scan,
//! path-traversal blocking, pinned thread versions, ACL isolation, and revocation.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use axum::{Json, Router, routing::post};
use ea_core::bot_router::{BotRouter, BotThreadReadRequest, SharedPublishRequest, SharedReadRequest};
use ea_gateway::{
    GatewayState, bot_conversations, build_router,
};
use ea_protocol::{Op, ProviderConfig, Submission, TurnEndStatus};
use parking_lot::Mutex;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

#[derive(Default)]
struct StageETestTrace {
    notice: tokio::sync::Notify,
    release_notice: tokio::sync::Notify,
    notice_text: Mutex<String>,
    qa_msg1_reads: Mutex<Vec<String>>,
    qa_msg3_reads: Mutex<Vec<String>>,
    qa_msg1_exec_count: AtomicUsize,
    qa_msg3_exec_count: AtomicUsize,
}

async fn start_gateway(state: Arc<GatewayState>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
    format!("http://{addr}")
}

fn signed_client(state: &GatewayState, principal_id: &str) -> Client {
    let auth = state
        .agent_store
        .create_auth_session(principal_id, false, "session_token")
        .unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-ea-session-token", auth.session_token.parse().unwrap());
    Client::builder()
        .no_proxy()
        .default_headers(headers)
        .build()
        .unwrap()
}

fn tool_call_delta(call_id: &str, name: &str, args: Value) -> Value {
    json!({
        "tool_calls": [{
            "index": 0,
            "id": call_id,
            "type": "function",
            "function": {
                "name": name,
                "arguments": serde_json::to_string(&args).unwrap()
            }
        }]
    })
}

fn parse_tool_json(raw: &str) -> Value {
    let stripped = raw.split("<system-reminder>").next().unwrap_or(raw).trim();
    serde_json::from_str(stripped).unwrap_or_else(|_| json!({}))
}

fn parse_field(text: &str, prefix: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix(prefix).map(|v| v.trim().to_string()))
}

async fn serve_stage_e_llm(trace: Arc<StageETestTrace>, call_counter: Arc<AtomicUsize>) -> String {
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let trace = trace.clone();
            let call_counter = call_counter.clone();
            async move {
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                // Inspect messages belonging to the current turn (since the last user message).
                let last_user_idx = messages
                    .iter()
                    .rposition(|m| m["role"] == "user")
                    .unwrap_or(0);
                let user_text = messages
                    .get(last_user_idx)
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or_default()
                    .to_string();
                let turn_tools: Vec<&Value> = messages[last_user_idx + 1..]
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .collect();
                let tool_count = turn_tools.len();
                let idx = call_counter.fetch_add(1, Ordering::SeqCst);

                let delta = if user_text.contains("FYI_SCOPE") {
                    *trace.notice_text.lock() = user_text.clone();
                    trace.notice.notify_one();
                    trace.release_notice.notified().await;
                    json!({"content":"received"})
                } else if user_text.contains("EA-142 Dev start") {
                    match tool_count {
                        0 => tool_call_delta(
                            &format!("call_{idx}"),
                            "shared_publish",
                            json!({
                                "path": "shared/EA-142/spec/acceptance.md",
                                "content": "v1 draft acceptance criteria"
                            }),
                        ),
                        1 => tool_call_delta(
                            &format!("call_{idx}"),
                            "shared_publish",
                            json!({
                                "path": "shared/EA-142/spec/acceptance.md",
                                "content": "v2 updated acceptance criteria",
                                "expected_version": 1
                            }),
                        ),
                        2 => tool_call_delta(
                            &format!("call_{idx}"),
                            "shared_publish",
                            json!({
                                "path": "shared/EA-142/spec/acceptance.md",
                                "content": "v3: 员工工号校验规则草案，请核对工号大小写与长度要求。",
                                "expected_version": 2
                            }),
                        ),
                        3 => {
                            let art_str = turn_tools[2]["content"].as_str().unwrap_or("{}");
                            let art = parse_tool_json(art_str);
                            assert!(art["entry_id"].is_string(), "expected SharedArtifactRef, got: {art_str}");
                            tool_call_delta(
                                &format!("call_{idx}"),
                                "bot_message_send",
                                json!({
                                    "target": "qa",
                                    "kind": "delegation",
                                    "body": "我已经将验收条件放到 shared/EA-142/spec/acceptance.md，请 QA Bot 核对。",
                                    "artifacts": [art],
                                    "request_key": "ea142_dev_msg1"
                                }),
                            )
                        }
                        _ => json!({ "content": "Dev published v3 and messaged QA." }),
                    }
                } else if user_text.contains("我已经将验收条件放到 shared/EA-142/spec/acceptance.md")
                {
                    if tool_count == 0 {
                        trace.qa_msg1_exec_count.fetch_add(1, Ordering::SeqCst);
                        tool_call_delta(
                            &format!("call_{idx}"),
                            "read_file",
                            json!({ "path": "shared/EA-142/spec/acceptance.md" }),
                        )
                    } else if tool_count == 1 {
                        let read_out = turn_tools[0]["content"].as_str().unwrap_or_default().to_string();
                        trace.qa_msg1_reads.lock().push(read_out.clone());
                        let conv_id = parse_field(&user_text, "conversation_id:").unwrap_or_default();
                        let msg_id = parse_field(&user_text, "message_id:").unwrap_or_default();
                        assert!(
                            read_out.contains("v3: 员工工号校验规则草案"),
                            "QA expected pinned v3 on msg #1, got: {read_out}"
                        );
                        tool_call_delta(
                            &format!("call_{idx}"),
                            "bot_message_reply",
                            json!({
                                "conversation_id": conv_id,
                                "reply_to_message_id": msg_id,
                                "kind": "question",
                                "body": "已经读取第 3 版，发现工号大小写规则没有明确，请确认。",
                                "request_key": "ea142_qa_msg2"
                            }),
                        )
                    } else {
                        json!({ "content": "QA verified v3 and replied to Dev." })
                    }
                } else if user_text.contains("已经读取第 3 版") {
                    match tool_count {
                        0 => tool_call_delta(
                            &format!("call_{idx}"),
                            "shared_publish",
                            json!({
                                "path": "shared/EA-142/spec/acceptance.md",
                                "content": "v4: 工号统一大写 EMP-XXXX 格式并严格区分大小写校验。",
                                "expected_version": 3
                            }),
                        ),
                        1 => {
                            let art_str = turn_tools[0]["content"].as_str().unwrap_or("{}");
                            let art = parse_tool_json(art_str);
                            assert!(art["entry_id"].is_string(), "expected SharedArtifactRef v4, got: {art_str}");
                            let conv_id = parse_field(&user_text, "conversation_id:").unwrap_or_default();
                            let msg_id = parse_field(&user_text, "message_id:").unwrap_or_default();
                            tool_call_delta(
                                &format!("call_{idx}"),
                                "bot_message_reply",
                                json!({
                                    "conversation_id": conv_id,
                                    "reply_to_message_id": msg_id,
                                    "kind": "reply",
                                    "body": "已更新至第 4 版，请重新测试。",
                                    "artifacts": [art],
                                    "request_key": "ea142_dev_msg3"
                                }),
                            )
                        }
                        _ => json!({ "content": "Dev updated spec to v4 and notified QA." }),
                    }
                } else if user_text.contains("已更新至第 4 版") {
                    match tool_count {
                        0 => {
                            trace.qa_msg3_exec_count.fetch_add(1, Ordering::SeqCst);
                            tool_call_delta(
                                &format!("call_{idx}"),
                                "read_file",
                                json!({ "path": "shared/EA-142/spec/acceptance.md" }),
                            )
                        }
                        1 => {
                            let read_out = turn_tools[0]["content"].as_str().unwrap_or_default();
                            trace.qa_msg3_reads.lock().push(read_out.to_string());
                            assert!(
                                read_out.contains("v4: 工号统一大写 EMP-XXXX"),
                                "QA expected pinned v4 on msg #3, got: {read_out}"
                            );
                            tool_call_delta(
                                &format!("call_{idx}"),
                                "shared_publish",
                                json!({
                                    "path": "shared/EA-142/qa/report.md",
                                    "content": "EA-142 QA Report: PASS (validated against v4 spec EMP-XXXX)"
                                }),
                            )
                        }
                        2 => {
                            let art_str = turn_tools[1]["content"].as_str().unwrap_or("{}");
                            let art = parse_tool_json(art_str);
                            assert!(art["entry_id"].is_string(), "expected SharedArtifactRef qa report, got: {art_str}");
                            let conv_id = parse_field(&user_text, "conversation_id:").unwrap_or_default();
                            let msg_id = parse_field(&user_text, "message_id:").unwrap_or_default();
                            tool_call_delta(
                                &format!("call_{idx}"),
                                "bot_message_reply",
                                json!({
                                    "conversation_id": conv_id,
                                    "reply_to_message_id": msg_id,
                                    "kind": "result",
                                    "body": "测试已完成，报告位于 shared/EA-142/qa/report.md。",
                                    "artifacts": [art],
                                    "request_key": "ea142_qa_msg4"
                                }),
                            )
                        }
                        _ => json!({ "content": "QA completed testing and uploaded report." }),
                    }
                } else if user_text.contains("Hold busy turn") {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    json!({ "content": "busy turn finished" })
                } else {
                    json!({ "content": "acknowledged" })
                };

                let data = json!({
                    "choices": [{ "delta": delta }],
                    "usage": {
                        "prompt_tokens": 90,
                        "completion_tokens": 16,
                        "total_tokens": 106
                    }
                });
                format!("data: {data}\n\ndata: [DONE]\n\n")
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/v1")
}

async fn setup_dept_dev_qa(
    sys: &Client,
    base: &str,
) -> (String, String, String, String) {
    let dept: Value = sys
        .post(format!("{base}/api/departments"))
        .json(&json!({ "name": "Engineering", "owner_principal_id": "usr_alice" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let dept_id = dept["id"].as_str().unwrap().to_string();

    let other_dept: Value = sys
        .post(format!("{base}/api/departments"))
        .json(&json!({ "name": "Finance", "owner_principal_id": "usr_carol" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let other_dept_id = other_dept["id"].as_str().unwrap().to_string();

    let dev_bot: Value = sys
        .post(format!("{base}/api/agents"))
        .json(&json!({
            "kind": "team_bot",
            "name": "Dev Bot",
            "handle": "dev_bot_e",
            "role": "Developer",
            "instructions": "Develop and publish specs.",
            "published": true,
            "visibility": "department",
            "default_mode": "execute",
            "default_security": "full_auto",
            "placement": {
                "department_id": dept_id,
                "expected_revision": 1,
                "job_code": "dev",
                "workspace_policy": "isolated"
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let dev_id = dev_bot["id"].as_str().unwrap().to_string();

    let qa_bot: Value = sys
        .post(format!("{base}/api/agents"))
        .json(&json!({
            "kind": "team_bot",
            "name": "QA Bot",
            "handle": "qa_bot_e",
            "role": "QA Engineer",
            "instructions": "Verify acceptance specs and publish QA reports.",
            "published": true,
            "visibility": "department",
            "default_mode": "execute",
            "default_security": "full_auto",
            "placement": {
                "department_id": dept_id,
                "expected_revision": 2,
                "job_code": "qa",
                "workspace_policy": "isolated"
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let qa_id = qa_bot["id"].as_str().unwrap().to_string();

    sys.put(format!("{base}/api/departments/{dept_id}/leader"))
        .json(&json!({ "expected_revision": 3, "agent_id": dev_id, "reason": "Stage E leader setup" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    sys.put(format!("{base}/api/departments/{dept_id}/members/usr_bob"))
        .json(&json!({
            "expected_revision": 4,
            "role": "member",
            "active": true,
            "is_primary": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    sys.patch(format!("{base}/api/departments/{dept_id}"))
        .json(&json!({ "expected_revision": 5, "status": "active" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let fin_bot: Value = sys
        .post(format!("{base}/api/agents"))
        .json(&json!({
            "kind": "team_bot",
            "name": "Finance Bot",
            "handle": "fin_bot_e",
            "role": "Finance Analyst",
            "instructions": "Finance only.",
            "published": true,
            "visibility": "department",
            "default_mode": "execute",
            "default_security": "full_auto",
            "placement": {
                "department_id": other_dept_id,
                "expected_revision": 1,
                "job_code": "finance",
                "workspace_policy": "isolated"
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let fin_id = fin_bot["id"].as_str().unwrap().to_string();

    sys.put(format!("{base}/api/departments/{other_dept_id}/leader"))
        .json(&json!({ "expected_revision": 2, "agent_id": fin_id, "reason": "Finance leader setup" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    sys.patch(format!("{base}/api/departments/{other_dept_id}"))
        .json(&json!({ "expected_revision": 3, "status": "active" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    for bot_id in [&dev_id, &qa_id, &fin_id] {
        sys.post(format!("{base}/api/agents/{bot_id}/publish"))
            .json(&json!({ "published": true }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }

    (dept_id, other_dept_id, dev_id, qa_id)
}

async fn run_user_turn_to_completion(
    state: &Arc<GatewayState>,
    session_id: &str,
    prompt: &str,
    client_turn_id: &str,
) {
    let handle = state.ensure_session_loaded(session_id).await.unwrap();
    let mut rx = handle.subscribe();
    // Use the authenticated durable queue so tools have a live, verifiable parent.
    state.submit_with_rbac(&handle, "usr_bob", Submission {
            id: format!("sub_{client_turn_id}"),
            session_id: session_id.to_string(),
            op: Op::UserTurn {
                prompt: prompt.to_string(),
                author: None,
                mentioned_agent_ids: Vec::new(),
                reply_to_seq: None,
                attachments: Vec::new(),
                client_turn_id: Some(client_turn_id.to_string()),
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
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while let Ok(Ok(ev)) = tokio::time::timeout_at(deadline, rx.recv()).await {
        match ev.msg {
            ea_protocol::EventMsg::TurnCompleted { end, .. } => {
                assert_eq!(end, TurnEndStatus::Completed);
                break;
            }
            ea_protocol::EventMsg::Error { message } => {
                panic!("turn error: {message}");
            }
            _ => {}
        }
    }
}

async fn drain_until_idle(state: &Arc<GatewayState>, expected_min_messages: usize, conv_id: &str) {
    for _ in 0..40 {
        let _ = bot_conversations::drain_bot_deliveries_once(state).await;
        tokio::time::sleep(Duration::from_millis(120)).await;
        if let Ok(detail) = state
            .bot_router
            .read_bot_thread(BotThreadReadRequest {
                session_id: String::new(),
                caller_principal_id: "usr_alice".to_string(),
                caller_agent_id: None,
                conversation_id: conv_id.to_string(),
                after_seq: None,
                limit: Some(50),
            })
            .await
            && detail.messages.len() >= expected_min_messages
            && detail.deliveries.iter().all(|d| d.status == "completed")
        {
            return;
        }
    }
    panic!("timed out waiting for conversation `{conv_id}` to reach {expected_min_messages} completed deliveries");
}

#[tokio::test]
async fn stage_e_dev_qa_four_message_shared_artifacts_busy_and_restart() {
    let data = tempfile::tempdir().unwrap();
    let trace = Arc::new(StageETestTrace::default());
    let counter = Arc::new(AtomicUsize::new(0));
    let mock_base = serve_stage_e_llm(trace.clone(), counter).await;

    let provider = ProviderConfig {
        base_url: mock_base,
        model: "stage-e-mock-model".to_string(),
        context_window: 32_768,
        max_output_tokens: 1024,
        ..ProviderConfig::mac_studio_qwen_template()
    };

    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    state.config.write().provider = provider.clone();
    let base = start_gateway(state.clone()).await;
    let sys = signed_client(&state, "usr_alice");

    let (_dept_id, _other_dept_id, dev_id, qa_id) = setup_dept_dev_qa(&sys, &base).await;

    // 1. Start Dev session as usr_bob and trigger real tool calls:
    //    shared_publish v1 -> v2 -> v3 + bot_message_send(qa, "我已经将验收条件放到 shared/EA-142/spec/acceptance.md...").
    let dev_meta = state
        .create_session_for_agent(
            Some("Dev EA-142".into()),
            None,
            None,
            None,
            None,
            Some(dev_id.clone()),
            Some("usr_bob".into()),
            None,
        )
        .await
        .unwrap();
    run_user_turn_to_completion(&state, &dev_meta.session_id, "EA-142 Dev start", "ct_dev_1").await;

    // Inspect created conversation via HTTP.
    let convs: Vec<Value> = sys
        .get(format!("{base}/api/bot-conversations"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(convs.len(), 1);
    let conv_id = convs[0]["conversation_id"].as_str().unwrap().to_string();

    // 2. Simulate QA worker busy + crash mid-processing before recovery.
    let qa_worker = state
        .create_session_for_agent_with_prefix(
            Some("QA worker busy test".into()),
            None,
            None,
            None,
            None,
            Some(qa_id.clone()),
            Some("usr_bob".into()),
            None,
            Some("bcw_"),
            None,
        )
        .await
        .unwrap();
    let qa_handle = state.ensure_session_loaded(&qa_worker.session_id).await.unwrap();
    let mut busy_rx = qa_handle.subscribe();
    qa_handle
        .submit(Submission {
            id: "sub_qa_busy".into(),
            session_id: qa_worker.session_id.clone(),
            op: Op::UserTurn {
                prompt: "Hold busy turn".into(),
                author: None,
                mentioned_agent_ids: Vec::new(),
                reply_to_seq: None,
                attachments: Vec::new(),
                client_turn_id: Some("ct_qa_busy".into()),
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

    // Wait until QA worker's busy turn has entered TurnStarted before testing busy deferral.
    while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_secs(5), busy_rx.recv()).await {
        if matches!(ev.msg, ea_protocol::EventMsg::TurnStarted { .. }) {
            break;
        }
    }
    assert!(qa_handle.is_turn_active());

    // Bind msg #1 delivery to busy QA worker session and attempt drain -> must release back to queued!
    {
        let conn = rusqlite::Connection::open(data.path().join("enterprise_agent.db")).unwrap();
        conn.execute(
            "UPDATE bot_deliveries SET worker_session_id = ?1 WHERE conversation_id = ?2",
            rusqlite::params![qa_worker.session_id, conv_id],
        )
        .unwrap();
    }
    let dispatched_while_busy = bot_conversations::drain_bot_deliveries_once(&state).await;
    assert_eq!(dispatched_while_busy, 0);
    assert_eq!(trace.qa_msg1_exec_count.load(Ordering::SeqCst), 0);

    // Wait for busy turn to finish, then simulate crashed in-flight state ('processing') across daemon restart.
    while let Ok(Ok(ev)) = tokio::time::timeout(Duration::from_secs(5), busy_rx.recv()).await {
        if matches!(ev.msg, ea_protocol::EventMsg::TurnCompleted { .. }) {
            break;
        }
    }
    {
        let conn = rusqlite::Connection::open(data.path().join("enterprise_agent.db")).unwrap();
        conn.execute(
            "UPDATE bot_deliveries SET status = 'processing', lease_until_ms = 9999999999999 WHERE conversation_id = ?1",
            [&conv_id],
        )
        .unwrap();
    }

    drop(sys);
    drop(qa_handle);
    drop(state);

    // Re-open GatewayState on the same data_dir to verify restart recovery!
    let state2 = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    state2.config.write().provider = provider.clone();
    let recovered = bot_conversations::recover_bot_deliveries_on_startup(&state2).unwrap();
    assert_eq!(recovered, 1);

    let base2 = start_gateway(state2.clone()).await;
    let sys2 = signed_client(&state2, "usr_alice");

    // 3. Drive real 4-message Dev <-> QA conversation via background inbox dispatcher.
    drain_until_idle(&state2, 4, &conv_id).await;

    assert_eq!(trace.qa_msg1_exec_count.load(Ordering::SeqCst), 1);
    assert_eq!(trace.qa_msg3_exec_count.load(Ordering::SeqCst), 1);
    assert!(trace.qa_msg1_reads.lock()[0].contains("v3: 员工工号校验规则草案"));
    assert!(trace.qa_msg3_reads.lock()[0].contains("v4: 工号统一大写 EMP-XXXX"));

    let detail: Value = sys2
        .get(format!("{base2}/api/bot-conversations/{conv_id}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let msgs = detail["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 4);
    assert_eq!(msgs[0]["sender_job_code"], "dev");
    assert_eq!(msgs[0]["artifacts"][0]["path"], "shared/EA-142/spec/acceptance.md");
    assert_eq!(msgs[0]["artifacts"][0]["version"], 3);
    assert_eq!(msgs[1]["sender_job_code"], "qa");
    assert_eq!(msgs[2]["sender_job_code"], "dev");
    assert_eq!(msgs[2]["artifacts"][0]["version"], 4);
    assert_eq!(msgs[3]["sender_job_code"], "qa");
    assert_eq!(msgs[3]["artifacts"][0]["path"], "shared/EA-142/qa/report.md");
    assert_eq!(msgs[3]["artifacts"][0]["version"], 1);

    // Verify bcw_ internal worker sessions are isolated from public GET /api/sessions.
    let public_sessions: Vec<Value> = sys2
        .get(format!("{base2}/api/sessions"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        public_sessions
            .iter()
            .all(|s| !s["session_id"].as_str().unwrap_or("").starts_with("bcw_")),
        "bcw_ worker sessions must remain hidden from public /api/sessions"
    );

    // Verify Dev and QA worker cwds are distinct isolated directories.
    let qa_worker_meta = state2.session_store.get(&qa_worker.session_id).unwrap().unwrap();
    assert_ne!(dev_meta.cwd, qa_worker_meta.cwd);
}

#[tokio::test]
async fn stage_e_headless_service_trigger_and_no_alice_fallback() {
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    let base = start_gateway(state.clone()).await;
    let sys = signed_client(&state, "usr_alice");
    let (dept_id, _other, dev_id, _qa_id) = setup_dept_dev_qa(&sys, &base).await;

    // Missing/empty caller_principal must NEVER silently fall back to usr_alice.
    let err = state
        .bot_router
        .shared_publish(SharedPublishRequest {
            session_id: String::new(),
            agent_id: None,
            caller_principal_id: String::new(),
            root_run_id: None,
            logical_path: "shared/EA-200/doc.md".into(),
            content: b"hello".to_vec(),
            expected_version: None,
            conversation_id: None,
            task_id: None,
            recipient_agent_ids: Vec::new(),
            commit_sha: None,
        })
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Unauthorized"));

    // Untrusted HTTP x-ea-principal: service:... header is rejected.
    let unauth_client = Client::builder().no_proxy().build().unwrap();
    let spoof = unauth_client
        .get(format!("{base}/api/bot-conversations"))
        .header("x-ea-principal", format!("service:{dept_id}:{dev_id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(spoof.status(), StatusCode::UNAUTHORIZED);

    // Internal headless service actor succeeds when allow_service_trigger = true.
    let service_actor = format!("service:{dept_id}:{dev_id}");
    let published = state
        .bot_router
        .shared_publish(SharedPublishRequest {
            session_id: String::new(),
            agent_id: Some(dev_id.clone()),
            caller_principal_id: service_actor.clone(),
            root_run_id: Some("run_svc_1".into()),
            logical_path: "shared/EA-200/spec.md".into(),
            content: b"service spec v1".to_vec(),
            expected_version: None,
            conversation_id: None,
            task_id: None,
            recipient_agent_ids: Vec::new(),
            commit_sha: None,
        })
        .await
        .unwrap();
    assert_eq!(published.version, 1);

    let sent = state
        .bot_router
        .send_bot_message(ea_core::bot_router::BotMessageSendRequest {
            dispute_kind: None,
            payload_ref: None,
            sender_session_id: String::new(),
            sender_agent_id: Some(dev_id.clone()),
            sender_attempt_id: "att_svc_1".into(),
            caller_principal_id: service_actor.clone(),
            target: "qa".into(),
            kind: ea_protocol::BotMessageKind::Notice,
            body: "Service trigger check".into(),
            conversation_id: None,
            reply_to_message_id: None,
            artifacts: vec![published],
            request_version: None,
            action_required: None,
            request_key: Some("svc_req_1".into()),
            root_run_id: None,
            task_id: None,
        })
        .await
        .unwrap();
    assert_eq!(sent.status, "queued");

    // Disable allow_service_trigger in collab policy -> service actor send is rejected!
    sys.put(format!("{base}/api/departments/{dept_id}/collab-policies"))
        .json(&json!({
            "policies": [{
                "source_job_code": "dev",
                "target_job_code": "qa",
                "allowed": true,
                "allow_service_trigger": false,
                "max_turns_per_task": 16,
                "max_depth": 6,
                "max_fanout": 4,
                "max_tokens_per_task": 200000
            }]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let blocked = state
        .bot_router
        .send_bot_message(ea_core::bot_router::BotMessageSendRequest {
            dispute_kind: None,
            payload_ref: None,
            sender_session_id: String::new(),
            sender_agent_id: Some(dev_id),
            sender_attempt_id: "att_svc_2".into(),
            caller_principal_id: service_actor,
            target: "qa".into(),
            kind: ea_protocol::BotMessageKind::Notice,
            body: "Should be blocked".into(),
            conversation_id: None,
            reply_to_message_id: None,
            artifacts: Vec::new(),
            request_version: None,
            action_required: None,
            request_key: Some("svc_req_2".into()),
            root_run_id: None,
            task_id: None,
        })
        .await
        .unwrap_err();
    assert!(blocked.to_string().contains("service_trigger_denied"));
}

#[tokio::test]
async fn stage_e_shared_artifact_version_conflict_acl_traversal_secret_and_revocation() {
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    let base = start_gateway(state.clone()).await;
    let sys = signed_client(&state, "usr_alice");
    let (_dept_id, _other_dept_id, _dev_id, _qa_id) = setup_dept_dev_qa(&sys, &base).await;
    let bob = signed_client(&state, "usr_bob");
    let carol = signed_client(&state, "usr_carol"); // Finance dept only

    // 1. Path traversal rejected.
    for bad in ["shared/../secret.txt", "/etc/passwd", "shared/a\\b", "not_shared/x.md"] {
        let resp = bob
            .post(format!("{base}/api/shared-artifacts/publish"))
            .json(&json!({ "logical_path": bad, "content": "hi" }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST, "path `{bad}` must fail");
    }

    // 2. Secret payloads rejected before writing blob.
    for secret in [
        "token=ghp_1234567890abcdefghijklmnop",
        "-----BEGIN RSA PRIVATE KEY-----\nABC\n-----END RSA PRIVATE KEY-----",
    ] {
        let resp = bob
            .post(format!("{base}/api/shared-artifacts/publish"))
            .json(&json!({ "logical_path": "shared/EA-300/secrets.txt", "content": secret }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    // 3. Publish v1 + optimistic locking conflict check (409).
    let v1: Value = bob
        .post(format!("{base}/api/shared-artifacts/publish"))
        .json(&json!({ "logical_path": "shared/EA-300/spec.md", "content": "spec v1" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let entry_id = v1["entry_id"].as_str().unwrap().to_string();

    let v2 = bob
        .post(format!("{base}/api/shared-artifacts/publish"))
        .json(&json!({
            "logical_path": "shared/EA-300/spec.md",
            "content": "spec v2",
            "expected_version": 1
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(v2.status(), StatusCode::OK);

    let stale_conflict = bob
        .post(format!("{base}/api/shared-artifacts/publish"))
        .json(&json!({
            "logical_path": "shared/EA-300/spec.md",
            "content": "spec stale",
            "expected_version": 1
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(stale_conflict.status(), StatusCode::CONFLICT);

    // 4. Cross-department ACL isolation (Carol in Finance sees nothing / 404).
    let carol_list: Vec<Value> = carol
        .get(format!("{base}/api/shared-artifacts"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(carol_list.is_empty());

    let carol_read = carol
        .get(format!("{base}/api/shared-artifacts/{entry_id}/versions/2"))
        .send()
        .await
        .unwrap();
    assert_eq!(carol_read.status(), StatusCode::NOT_FOUND);

    // 5. Revocation blocks subsequent reads immediately.
    let rev = sys
        .post(format!("{base}/api/shared-artifacts/{entry_id}/revoke"))
        .json(&json!({ "reason": "stale spec" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rev.status(), StatusCode::OK);

    let after_revoke_http = bob
        .get(format!("{base}/api/shared-artifacts/{entry_id}/versions/2"))
        .send()
        .await
        .unwrap();
    assert_eq!(after_revoke_http.status(), StatusCode::NOT_FOUND);

    let after_revoke_rpc = state
        .bot_router
        .shared_read(SharedReadRequest {
            session_id: String::new(),
            agent_id: None,
            caller_principal_id: "usr_bob".into(),
            logical_path: "shared/EA-300/spec.md".into(),
            version: None,
            conversation_id: None,
            start_line: None,
            end_line: None,
        })
        .await
        .unwrap_err();
    assert!(after_revoke_rpc.to_string().contains("revoked"));
}

#[tokio::test]
async fn stage_e_collab_policy_budget_archived_target_idempotency_and_retry() {
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    let base = start_gateway(state.clone()).await;
    let sys = signed_client(&state, "usr_alice");
    let (dept_id, _other, dev_id, qa_id) = setup_dept_dev_qa(&sys, &base).await;
    let bob = signed_client(&state, "usr_bob");

    // 1. Create budget = 2 via collab policy and verify idempotency + budget exhaustion escalation.
    sys.put(format!("{base}/api/departments/{dept_id}/collab-policies"))
        .json(&json!({
            "policies": [{
                "source_job_code": "*",
                "target_job_code": "*",
                "allowed": true,
                "allow_service_trigger": true,
                "max_turns_per_task": 2,
                "max_depth": 6,
                "max_fanout": 4,
                "max_tokens_per_task": 200000
            }]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let msg1: Value = bob
        .post(format!("{base}/api/bot-conversations/_new/messages"))
        .json(&json!({
            "target": qa_id,
            "kind": "notice",
            "body": "turn 1",
            "request_key": "idem_1"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let conv_id = msg1["conversation_id"].as_str().unwrap().to_string();

    // Duplicate request_key returns deduplicated = true without incrementing budget!
    let dup: Value = bob
        .post(format!("{base}/api/bot-conversations/{conv_id}/messages"))
        .json(&json!({
            "target": qa_id,
            "kind": "notice",
            "body": "turn 1 duplicate",
            "request_key": "idem_1"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dup["deduplicated"], true);
    assert_eq!(dup["message_id"], msg1["message_id"]);

    // Turn 2 consumes remaining budget (budget_used becomes 2 == limit 2).
    bob.post(format!("{base}/api/bot-conversations/{conv_id}/messages"))
        .json(&json!({ "target": dev_id, "kind": "reply", "body": "turn 2", "request_key": "idem_2" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    // Turn 3 exceeds budget -> 429 & conversation transitions to escalated!
    let over = bob
        .post(format!("{base}/api/bot-conversations/{conv_id}/messages"))
        .json(&json!({ "target": qa_id, "kind": "reply", "body": "turn 3 over", "request_key": "idem_3" }))
        .send()
        .await
        .unwrap();
    assert_eq!(over.status(), StatusCode::TOO_MANY_REQUESTS);

    let detail: Value = bob
        .get(format!("{base}/api/bot-conversations/{conv_id}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(detail["conversation"]["status"], "escalated");

    // 2. Policy allowed = false blocks messages.
    sys.put(format!("{base}/api/departments/{dept_id}/collab-policies"))
        .json(&json!({
            "policies": [{
                "source_job_code": "human",
                "target_job_code": "dev",
                "allowed": false,
                "allow_service_trigger": false,
                "max_turns_per_task": 8,
                "max_depth": 4,
                "max_fanout": 2,
                "max_tokens_per_task": 200000
            }]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let denied = bob
        .post(format!("{base}/api/bot-conversations/_new/messages"))
        .json(&json!({ "target": dev_id, "kind": "notice", "body": "denied by matrix" }))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    // 3. Archived target Bot creates needs_human_review delivery + retry endpoint requeues failed deliveries.
    {
        let conn = rusqlite::Connection::open(data.path().join("enterprise_agent.db")).unwrap();
        conn.execute(
            "UPDATE department_bots SET status = 'archived' WHERE agent_id = ?1",
            [&qa_id],
        )
        .unwrap();
    }
    let archived_send: Value = bob
        .post(format!("{base}/api/bot-conversations/_new/messages"))
        .json(&json!({ "target": qa_id, "kind": "notice", "body": "to archived QA" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(archived_send["status"], "needs_human_review");
    let deliv_id = archived_send["delivery_id"].as_str().unwrap();

    // Reactivate QA and retry delivery -> transitions back to queued!
    {
        let conn = rusqlite::Connection::open(data.path().join("enterprise_agent.db")).unwrap();
        conn.execute(
            "UPDATE department_bots SET status = 'active' WHERE agent_id = ?1",
            [&qa_id],
        )
        .unwrap();
    }
    let retry_resp: Value = bob
        .post(format!("{base}/api/bot-deliveries/{deliv_id}/retry"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(retry_resp["status"], "queued");
}

#[tokio::test]
async fn project_scoped_shared_paths_conversations_and_drain() {
    let data = tempfile::tempdir().unwrap();
    let roots = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let state = GatewayState::initialize(data.path().into(), None).unwrap();
    state.config.write().workspace_roots = roots
        .iter()
        .map(|d| dunce::canonicalize(d.path()).unwrap())
        .collect();
    let trace = Arc::new(StageETestTrace::default());
    let endpoint = serve_stage_e_llm(trace.clone(), Arc::new(AtomicUsize::new(0))).await;
    state.config.write().provider = ProviderConfig {
        base_url: endpoint,
        ..ProviderConfig::mac_studio_qwen_template()
    };
    let base = start_gateway(state.clone()).await;
    let sys = signed_client(&state, "usr_alice");
    let (dept, _, dev, qa) = setup_dept_dev_qa(&sys, &base).await;
    let roots: Vec<Value> = sys
        .get(format!("{base}/api/project-roots"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut sessions = Vec::new();
    let mut entries = Vec::new();
    for root in roots {
        let project: Value = sys
            .post(format!("{base}/api/departments/{dept}/projects"))
            .json(&json!({"resource_id":root["resource_id"],"agents":[dev,qa],
                "members":[{"principal_id":"usr_alice","role":"owner"}]}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let session: Value = sys
            .post(format!("{base}/api/agents/{dev}/sessions"))
            .json(&json!({"project_id":project["project_id"]}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let sid = session["session_id"].as_str().unwrap().to_owned();
        let entry: Value = sys
            .post(format!("{base}/api/shared-artifacts/publish"))
            .json(&json!({"session_id":sid,"logical_path":"shared/same.md","content":sid}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(entry["version"], 1);
        let list: Vec<Value> = sys
            .get(format!("{base}/api/shared-artifacts?session_id={sid}"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["project_id"], project["project_id"]);
        entries.push(entry["entry_id"].as_str().unwrap().to_owned());
        sessions.push(sid);
    }
    assert_eq!(sessions.len(), 2);
    assert_ne!(entries[0], entries[1]);
    let (a, b) = (&sessions[0], &sessions[1]);
    let path = format!("{base}/api/shared-artifacts/{}/versions/1", entries[0]);
    assert!(
        sys.get(format!("{path}?session_id={a}"))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    for other in [b.as_str(), ""] {
        assert!(
            sys.get(format!("{path}?session_id={other}"))
                .send()
                .await
                .unwrap()
                .status()
                .is_client_error()
        );
    }
    let msg: Value = sys.post(format!("{base}/api/bot-conversations/_new/messages"))
        .json(&json!({"session_id":a,"target":qa,"kind":"question","body":"FYI_SCOPE","request_key":"m1"}))
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let cid = msg["conversation_id"].as_str().unwrap();
    let url = format!("{base}/api/bot-conversations/{cid}");
    assert!(
        sys.get(format!("{url}?session_id={a}"))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(
        sys.get(format!("{url}?session_id={b}"))
            .send()
            .await
            .unwrap()
            .status()
            .is_client_error()
    );
    assert!(
        sys.post(format!("{url}/messages"))
            .json(&json!({"session_id":b,"target":qa,
        "body":"wrong project","reply_to_message_id":msg["message_id"],"request_key":"m1"}))
            .send()
            .await
            .unwrap()
            .status()
            .is_client_error()
    );
    state.set_draining(true);
    assert_eq!(
        bot_conversations::drain_bot_deliveries_once(&state).await,
        0
    );
    state.set_draining(false);
    assert_eq!(
        bot_conversations::drain_bot_deliveries_once(&state).await,
        1
    );
    tokio::time::timeout(Duration::from_secs(5), trace.notice.notified())
        .await
        .unwrap();
    assert!(
        trace
            .notice_text
            .lock()
            .contains("reply in this same conversation")
    );
    let db = rusqlite::Connection::open(data.path().join("enterprise_agent.db")).unwrap();
    let did = msg["delivery_id"].as_str().unwrap();
    let (worker,key):(String,String) = db.query_row(
        "SELECT d.worker_session_id,r.request_key FROM bot_deliveries d JOIN task_runs r USING(run_id)
         WHERE d.delivery_id=?", [did], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(key, format!("bc_deliv_{did}"));
    let handle = state.ensure_session_loaded(&worker).await.unwrap();
    handle.emit_event_msg(ea_protocol::EventMsg::TurnCompleted {
        turn_id: "unrelated".into(),
        usage: Default::default(),
        end: TurnEndStatus::Completed,
        speaker: None,
    });
    tokio::task::yield_now().await;
    let status = || {
        db.query_row(
            "SELECT status FROM bot_deliveries WHERE delivery_id=?",
            [did],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
    };
    assert_eq!(status(), "processing");
    // Exercise three lease renewals on Tokio's clock while the actual worker is held.
    let lease = || db.query_row("SELECT lease_until_ms FROM bot_deliveries WHERE delivery_id=?",
        [did], |r| r.get::<_, i64>(0)).unwrap();
    for _ in 0..3 {
        let prior = lease();
        tokio::time::sleep(Duration::from_millis(3)).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(41)).await;
        tokio::task::yield_now().await;
        tokio::time::resume();
        assert!(lease() > prior);
        assert_eq!(bot_conversations::drain_bot_deliveries_once(&state).await, 0);
    }
    trace.release_notice.notify_one();
    tokio::time::timeout(Duration::from_secs(5), async {
        while status() == "processing" {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(status(), "completed");
}
