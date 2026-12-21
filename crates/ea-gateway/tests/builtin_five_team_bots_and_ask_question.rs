use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use ea_core::read_rollout_events_after;
use ea_gateway::{GatewayState, build_router};
use ea_protocol::{
    AgentKind, AgentProfile, BotTemplateRecipe, EffectiveTools, Event, EventMsg, MessageAuthor,
    ProviderConfig, SessionMeta, TurnEndStatus, UserQuestionItem, UserQuestionOption,
    UserQuestionResponse, now_ms,
};
use futures_util::StreamExt;
use reqwest::{Client, StatusCode};
use rusqlite::Connection;
use serde_json::{Value, json};
use tokio_tungstenite::{connect_async, tungstenite::Message as WsMsg};

const ALICE: (&str, &str) = ("X-EA-Principal", "usr_alice");
const BOB: (&str, &str) = ("X-EA-Principal", "usr_bob");

async fn start_server(state: Arc<GatewayState>) -> (Client, String, std::net::SocketAddr) {
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let client = Client::builder().no_proxy().build().unwrap();
    (client, format!("http://{addr}"), addr)
}

#[tokio::test]
async fn seeds_five_rd_team_bots_with_readonly_ba_tools_and_migrates_legacy_two_bots() {
    // 1. Fresh database seeds the 5 standard R&D Team Bots and never seeds the retired 2 bots.
    let fresh_dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(fresh_dir.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let (client, base, _) = start_server(state.clone()).await;

    let agents: Vec<AgentProfile> = client
        .get(format!("{base}/api/agents"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let team_ids: Vec<&str> = agents
        .iter()
        .filter(|a| a.kind == AgentKind::TeamBot)
        .map(|a| a.id.as_str())
        .collect();
    for expected in [
        "agt_team_req_analyst",
        "agt_team_dev_engineer",
        "agt_team_qa_verifier",
        "agt_team_secops",
        "agt_team_sre_ops",
    ] {
        assert!(
            team_ids.contains(&expected),
            "expected built-in R&D Team Bot `{expected}` in {team_ids:?}"
        );
    }
    assert!(!team_ids.contains(&"agt_team_sec_fixer"));
    assert!(!team_ids.contains(&"agt_team_release_steward"));

    // Verify templates endpoint exposes the 5 standard R&D recipes.
    let templates: Vec<BotTemplateRecipe> = client
        .get(format!("{base}/api/templates"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let template_ids: Vec<&str> = templates.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(
        template_ids,
        vec![
            "req_analyst",
            "dev_engineer",
            "qa_verifier",
            "secops_guardian",
            "sre_ops",
        ]
    );

    // Verify `@req-analyst` starts strictly read-only on source code with `ask_user_question` & `office_*` enabled.
    let alice_signed = state
        .agent_store
        .create_auth_session("usr_alice", false, "session_token")
        .unwrap();
    let ba_sess: SessionMeta = client
        .post(format!("{base}/api/agents/agt_team_req_analyst/sessions"))
        .header("x-ea-session-token", &alice_signed.session_token)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let eff: EffectiveTools = client
        .get(format!(
            "{base}/api/sessions/{}/effective-tools",
            ba_sess.session_id
        ))
        .header("x-ea-session-token", &alice_signed.session_token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(eff.pinned_tools.contains(&"ask_user_question".to_string()));
    assert!(eff.pinned_tools.contains(&"read_file".to_string()));
    assert!(eff.pinned_tools.contains(&"code_graph_search".to_string()));
    assert!(eff.pinned_tools.contains(&"office_inspect".to_string()));
    assert!(
        !eff.pinned_tools.contains(&"edit_file".to_string()),
        "@req-analyst must not expose edit_file by default"
    );
    assert!(
        !eff.pinned_tools.contains(&"apply_patch".to_string()),
        "@req-analyst must not expose apply_patch by default"
    );
    assert!(
        !eff.pinned_tools.contains(&"run_shell".to_string()),
        "@req-analyst must not expose run_shell by default"
    );

    // 2. Legacy database upgrade: pre-existing `agt_team_sec_fixer` & `agt_team_release_steward`
    // are removed once and replaced by the 5 R&D Team Bots; subsequent admin deletions stay deleted.
    let legacy_dir = tempfile::tempdir().unwrap();
    {
        let first = GatewayState::initialize(legacy_dir.path().to_path_buf(), None).unwrap();
        let mut legacy_sec = first
            .agent_store
            .get("agt_team_secops")
            .unwrap()
            .unwrap();
        legacy_sec.id = "agt_team_sec_fixer".into();
        legacy_sec.handle = "sec-fixer".into();
        first.agent_store.upsert(&legacy_sec).unwrap();

        let mut legacy_rel = first
            .agent_store
            .get("agt_team_sre_ops")
            .unwrap()
            .unwrap();
        legacy_rel.id = "agt_team_release_steward".into();
        legacy_rel.handle = "release-steward".into();
        first.agent_store.upsert(&legacy_rel).unwrap();

        for new_id in [
            "agt_team_req_analyst",
            "agt_team_dev_engineer",
            "agt_team_qa_verifier",
            "agt_team_secops",
            "agt_team_sre_ops",
        ] {
            if let Some(prof) = first.agent_store.get(new_id).unwrap() {
                first.agent_store.delete(&prof).unwrap();
            }
        }
        // Clear the migration marker to simulate a real pre-v1 database before upgrade.
        let conn = Connection::open(legacy_dir.path().join("enterprise_agent.db")).unwrap();
        conn.execute(
            "DELETE FROM agent_seed_migrations WHERE migration_key = 'five_builtin_team_bots_v1'",
            [],
        )
        .unwrap();
    }

    let upgraded = GatewayState::initialize(legacy_dir.path().to_path_buf(), None).unwrap();
    assert!(upgraded.agent_store.get("agt_team_sec_fixer").unwrap().is_none());
    assert!(
        upgraded
            .agent_store
            .get("agt_team_release_steward")
            .unwrap()
            .is_none()
    );
    for expected in [
        "agt_team_req_analyst",
        "agt_team_dev_engineer",
        "agt_team_qa_verifier",
        "agt_team_secops",
        "agt_team_sre_ops",
    ] {
        assert!(
            upgraded.agent_store.get(expected).unwrap().is_some(),
            "upgraded DB must seed `{expected}`"
        );
    }

    // Delete `agt_team_qa_verifier` post-migration and verify restart does NOT resurrect it.
    let qa_prof = upgraded
        .agent_store
        .get("agt_team_qa_verifier")
        .unwrap()
        .unwrap();
    upgraded.agent_store.delete(&qa_prof).unwrap();
    drop(upgraded);
    let restarted = GatewayState::initialize(legacy_dir.path().to_path_buf(), None).unwrap();
    assert!(
        restarted
            .agent_store
            .get("agt_team_qa_verifier")
            .unwrap()
            .is_none(),
        "post-migration admin deletion must not be resurrected on restart"
    );
}

#[tokio::test]
async fn ask_user_question_proactive_code_first_clarification_rbac_skip_and_chat_preemption_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let (client, base, addr) = start_server(state.clone()).await;

    // --- Case A: `@req-analyst` inspects workspace first, emits `UserQuestionRequired`,
    // rejects cross-user Bob answer with 403, accepts Alice's option + custom text, and finalizes spec. ---
    let sess: SessionMeta = client
        .post(format!("{base}/api/agents/agt_team_req_analyst/sessions"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let ws_url = format!(
        "ws://{addr}/ws?session_id={}&after_seq=0&principal=usr_alice",
        sess.session_id
    );
    let (mut ws, _) = connect_async(&ws_url).await.unwrap();

    client
        .post(format!("{base}/api/sessions/{}/submit", sess.session_id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "id": "sub_clarify_1",
            "session_id": sess.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "[TEST_ASK_CLARIFICATION] Add batch refund export for orders"
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let mut saw_list_dir_before_question = false;
    let mut pending_req_id = None;
    let mut received_questions: Vec<UserQuestionItem> = Vec::new();

    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(8), ws.next()).await
    {
        let WsMsg::Text(txt) = frame else { continue };
        let ev: Event = serde_json::from_str(&txt).unwrap();
        match ev.msg {
            EventMsg::ToolCallStarted { tool_name, .. } if tool_name == "list_dir" => {
                saw_list_dir_before_question = true;
            }
            EventMsg::UserQuestionRequired {
                request_id,
                questions,
                ..
            } => {
                assert!(
                    saw_list_dir_before_question,
                    "Agent must inspect workspace code (`list_dir`) BEFORE emitting `UserQuestionRequired`"
                );
                pending_req_id = Some(request_id);
                received_questions = questions;
                break;
            }
            _ => {}
        }
    }

    let req_id = pending_req_id.expect("must emit UserQuestionRequired");
    assert_eq!(received_questions.len(), 2);
    assert_eq!(received_questions[0].id, "conflict_policy");
    assert!(!received_questions[0].multi_select);
    assert_eq!(received_questions[1].id, "notify_channels");
    assert!(received_questions[1].multi_select);

    // Cross-user Bob cannot answer Alice's 1:1 clarification card (403 FORBIDDEN).
    let bob_attempt = client
        .post(format!("{base}/api/sessions/{}/submit", sess.session_id))
        .header(BOB.0, BOB.1)
        .json(&json!({
            "id": "sub_bob_intrude",
            "session_id": sess.session_id,
            "op": {
                "type": "answer_user_question",
                "request_id": req_id,
                "response": { "outcome": "skipped" }
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_attempt.status(), StatusCode::FORBIDDEN);

    // Alice submits structured option + custom freeform requirement note.
    client
        .post(format!("{base}/api/sessions/{}/submit", sess.session_id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "id": "sub_alice_answer",
            "session_id": sess.session_id,
            "op": {
                "type": "answer_user_question",
                "request_id": req_id,
                "response": {
                    "outcome": "submitted",
                    "answers": {
                        "conflict_policy": {
                            "selected_labels": ["跳过冲突项并继续处理其余记录"],
                            "custom_text": "Cap retries at 2 attempts with exponential backoff."
                        },
                        "notify_channels": {
                            "selected_labels": ["写入审计日志并通知发起人 (推荐)", "抄送部门负责人邮箱"]
                        }
                    }
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let mut saw_resolved = false;
    let mut final_text = String::new();
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(8), ws.next()).await
    {
        let WsMsg::Text(txt) = frame else { continue };
        let ev: Event = serde_json::from_str(&txt).unwrap();
        match ev.msg {
            EventMsg::UserQuestionResolved {
                request_id,
                response: UserQuestionResponse::Submitted { answers },
                ..
            } => {
                assert_eq!(request_id, req_id);
                assert_eq!(answers.len(), 2);
                saw_resolved = true;
            }
            EventMsg::TextDelta { delta, .. } => {
                final_text.push_str(&delta);
            }
            EventMsg::TurnCompleted { end, .. } => {
                assert_eq!(end, TurnEndStatus::Completed);
                break;
            }
            _ => {}
        }
    }
    assert!(saw_resolved, "must emit UserQuestionResolved");
    assert!(
        final_text.contains("跳过冲突项并继续处理其余记录")
            && final_text.contains("Cap retries at 2 attempts"),
        "final spec must incorporate selected option and custom text, got: {final_text}"
    );

    // --- Case B: `Skipped` resolves cleanly with recommended defaults ---
    client
        .post(format!("{base}/api/sessions/{}/submit", sess.session_id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "id": "sub_clarify_skip",
            "session_id": sess.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "[TEST_ASK_CLARIFICATION] Draft invoice reconciliation spec"
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let mut skip_req_id = None;
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(8), ws.next()).await
    {
        let WsMsg::Text(txt) = frame else { continue };
        let ev: Event = serde_json::from_str(&txt).unwrap();
        if let EventMsg::UserQuestionRequired { request_id, .. } = ev.msg {
            skip_req_id = Some(request_id);
            break;
        }
    }
    let skip_req_id = skip_req_id.expect("must emit second UserQuestionRequired");
    client
        .post(format!("{base}/api/sessions/{}/submit", sess.session_id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "id": "sub_do_skip",
            "session_id": sess.session_id,
            "op": {
                "type": "answer_user_question",
                "request_id": skip_req_id,
                "response": { "outcome": "skipped" }
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let mut saw_skip_resolved = false;
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(8), ws.next()).await
    {
        let WsMsg::Text(txt) = frame else { continue };
        let ev: Event = serde_json::from_str(&txt).unwrap();
        match ev.msg {
            EventMsg::UserQuestionResolved {
                request_id,
                response: UserQuestionResponse::Skipped,
                ..
            } if request_id == skip_req_id => {
                saw_skip_resolved = true;
            }
            EventMsg::TurnCompleted { end, .. } => {
                assert_eq!(end, TurnEndStatus::Completed);
                break;
            }
            _ => {}
        }
    }
    assert!(saw_skip_resolved);

    // --- Case C: Direct chat reply preemption (`SupersededByChat`) when user types directly in composer ---
    client
        .post(format!("{base}/api/sessions/{}/submit", sess.session_id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "id": "sub_clarify_chat_preempt",
            "session_id": sess.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "[TEST_ASK_CLARIFICATION] Export settlement ledger",
                "client_turn_id": "ct_preempt_1",
                "client_stream_id": "stream_alice",
                "client_seq": 1
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let mut preempt_req_id = None;
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(8), ws.next()).await
    {
        let WsMsg::Text(txt) = frame else { continue };
        let ev: Event = serde_json::from_str(&txt).unwrap();
        if let EventMsg::UserQuestionRequired { request_id, .. } = ev.msg {
            preempt_req_id = Some(request_id);
            break;
        }
    }
    let preempt_req_id = preempt_req_id.expect("must emit third UserQuestionRequired");

    // Instead of clicking the card, Alice types a freeform message directly in the chat box!
    client
        .post(format!("{base}/api/sessions/{}/submit", sess.session_id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "id": "sub_direct_chat_reply",
            "session_id": sess.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "Roll back the entire batch on any row error and page finance.",
                "client_turn_id": "ct_preempt_2",
                "client_stream_id": "stream_alice",
                "client_seq": 2
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let mut saw_superseded = false;
    let mut saw_input_consumed = false;
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(8), ws.next()).await
    {
        let WsMsg::Text(txt) = frame else { continue };
        let ev: Event = serde_json::from_str(&txt).unwrap();
        match ev.msg {
            EventMsg::UserQuestionResolved {
                request_id,
                response: UserQuestionResponse::SupersededByChat,
                ..
            } if request_id == preempt_req_id => {
                saw_superseded = true;
            }
            EventMsg::InputConsumed { client_turn_id, .. } if client_turn_id == "ct_preempt_2" => {
                saw_input_consumed = true;
            }
            EventMsg::TurnCompleted { end, .. } => {
                assert_eq!(end, TurnEndStatus::Completed);
                break;
            }
            _ => {}
        }
    }
    assert!(
        saw_superseded,
        "direct chat reply must auto-resolve pending card with SupersededByChat"
    );
    assert!(
        saw_input_consumed,
        "direct chat reply must be consumed seamlessly inside the unblocked turn"
    );
}

#[tokio::test]
async fn ask_user_question_group_room_forwarding_and_post_restart_fallback_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let (client, base, addr) = start_server(state.clone()).await;

    // 1. Group Room containing `@req-analyst` and `@dev-engineer` bubbles `UserQuestionRequired`
    // and routes room member's `AnswerUserQuestion` back to the `@req-analyst` worker!
    let group: AgentProfile = client
        .post(format!("{base}/api/groups"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "name": "Order R&D Squad",
            "description": "Requirements & Dev collaboration room",
            "member_agent_ids": ["agt_team_req_analyst", "agt_team_dev_engineer"],
            "primary_agent_id": "agt_team_req_analyst",
            "human_member_ids": ["usr_alice", "usr_bob"],
            "visibility": "restricted",
            "client_nonce": "grp-ask-clarify-1"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let room: SessionMeta = client
        .post(format!("{base}/api/agents/{}/sessions", group.id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let ws_url = format!(
        "ws://{addr}/ws?session_id={}&after_seq=0&principal=usr_alice",
        room.session_id
    );
    let (mut ws, _) = connect_async(&ws_url).await.unwrap();

    client
        .post(format!("{base}/api/sessions/{}/submit", room.session_id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "id": "grp_sub_1",
            "session_id": room.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "@req-analyst [TEST_ASK_CLARIFICATION] Clarify order refund rules",
                "mentioned_agent_ids": ["agt_team_req_analyst"]
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let mut grp_req_id = None;
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(8), ws.next()).await
    {
        let WsMsg::Text(txt) = frame else { continue };
        let ev: Event = serde_json::from_str(&txt).unwrap();
        if let EventMsg::UserQuestionRequired {
            request_id,
            speaker: Some(MessageAuthor::Agent { handle, .. }),
            ..
        } = ev.msg
        {
            assert_eq!(handle, "req-analyst");
            grp_req_id = Some(request_id);
            break;
        }
    }
    let grp_req_id = grp_req_id.expect("group room must bubble UserQuestionRequired");

    // Room member Bob answers the group clarification card!
    client
        .post(format!("{base}/api/sessions/{}/submit", room.session_id))
        .header(BOB.0, BOB.1)
        .json(&json!({
            "id": "grp_bob_answer",
            "session_id": room.session_id,
            "op": {
                "type": "answer_user_question",
                "request_id": grp_req_id,
                "response": {
                    "outcome": "submitted",
                    "answers": {
                        "conflict_policy": {
                            "selected_labels": ["整批回滚并返回冲突明细 (推荐)"],
                            "custom_text": null
                        }
                    }
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let mut grp_text = String::new();
    let mut grp_resolved = false;
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(8), ws.next()).await
    {
        let WsMsg::Text(txt) = frame else { continue };
        let ev: Event = serde_json::from_str(&txt).unwrap();
        match ev.msg {
            EventMsg::UserQuestionResolved { request_id, .. } if request_id == grp_req_id => {
                grp_resolved = true;
            }
            EventMsg::TextDelta { delta, .. } => grp_text.push_str(&delta),
            EventMsg::TurnCompleted { end, .. } => {
                assert_eq!(end, TurnEndStatus::Completed);
                break;
            }
            _ => {}
        }
    }
    assert!(grp_resolved);
    assert!(grp_text.contains("整批回滚并返回冲突明细"));

    // 2. Post-restart fallback: simulate an unresolved `UserQuestionRequired` persisted in `rollout.jsonl`
    // without an in-memory oneshot channel, then submit `Op::AnswerUserQuestion`.
    let orphan_sess: SessionMeta = client
        .post(format!("{base}/api/agents/agt_team_req_analyst/sessions"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let sess_dir = data
        .path()
        .join("sessions")
        .join(&orphan_sess.session_id);
    std::fs::create_dir_all(&sess_dir).unwrap();
    let orphan_event = Event {
        seq: 900,
        timestamp_ms: now_ms(),
        session_id: orphan_sess.session_id.clone(),
        turn_id: Some("turn_before_restart".into()),
        msg: EventMsg::UserQuestionRequired {
            request_id: "uq_after_restart_1".into(),
            call_id: "call_orphan_1".into(),
            questions: vec![UserQuestionItem {
                id: "compat_mode".into(),
                header: "Compatibility".into(),
                question: "Which API version should stay supported?".into(),
                multi_select: false,
                options: vec![UserQuestionOption {
                    label: "(Recommended) Keep v1 & v2".into(),
                    description: "Zero breaking change for legacy callers.".into(),
                }],
            }],
            speaker: None,
            requested_by: Some("usr_alice".into()),
        },
    };
    {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(sess_dir.join("rollout.jsonl"))
            .unwrap();
        writeln!(f, "{}", serde_json::to_string(&orphan_event).unwrap()).unwrap();
    }

    let fallback_res: Value = client
        .post(format!(
            "{base}/api/sessions/{}/submit",
            orphan_sess.session_id
        ))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "id": "sub_post_restart_answer",
            "session_id": orphan_sess.session_id,
            "op": {
                "type": "answer_user_question",
                "request_id": "uq_after_restart_1",
                "response": {
                    "outcome": "submitted",
                    "answers": {
                        "compat_mode": {
                            "selected_labels": ["(Recommended) Keep v1 & v2"],
                            "custom_text": "Deprecate v1 in Q4"
                        }
                    }
                }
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
    assert_eq!(fallback_res["accepted"], json!(true));
    assert_eq!(fallback_res["client_turn_id"], json!("uqr_uq_after_restart_1"));

    // Wait for the continuation turn to complete in rollout.jsonl.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    let mut saw_fallback_resolved = false;
    let mut saw_continuation_completed = false;
    let rollout_file = sess_dir.join("rollout.jsonl");
    while tokio::time::Instant::now() < deadline {
        let events = read_rollout_events_after(&rollout_file, 0);
        saw_fallback_resolved = events.iter().any(|e| {
            matches!(
                &e.msg,
                EventMsg::UserQuestionResolved { request_id, .. } if request_id == "uq_after_restart_1"
            )
        });
        saw_continuation_completed = events.iter().any(|e| {
            matches!(
                &e.msg,
                EventMsg::TurnCompleted {
                    end: TurnEndStatus::Completed,
                    ..
                }
            )
        });
        if saw_fallback_resolved && saw_continuation_completed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    assert!(
        saw_fallback_resolved,
        "post-restart answer must persist UserQuestionResolved"
    );
    assert!(
        saw_continuation_completed,
        "post-restart answer must trigger and complete a continuation turn"
    );
}
