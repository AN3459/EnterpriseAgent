//! Phase 7 Team Bot completion acceptance tests.

use std::sync::Arc;
use std::time::Duration;

use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk};
use ea_protocol::{
    AgentTaskView, AgentWorkSnapshot, ChannelInstallation, Event, EventMsg, MessageAuthor,
    ProviderConfig, RoutineRecord, SessionMeta, TeamReviewItem,
};
use reqwest::Client;
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify, mpsc};
use tokio_util::sync::CancellationToken;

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

const ALICE: (&str, &str) = ("X-EA-Principal", "usr_alice");
const BOB: (&str, &str) = ("X-EA-Principal", "usr_bob");
const CAROL: (&str, &str) = ("X-EA-Principal", "usr_carol");

async fn session_for(client: &Client, base: &str, agent: &str, who: (&str, &str)) -> SessionMeta {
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

async fn submit(client: &Client, base: &str, sid: &str, who: (&str, &str), op: Value) {
    let resp = client
        .post(format!("{base}/api/sessions/{sid}/submit"))
        .header(who.0, who.1)
        .json(&json!({ "id": format!("sub-{sid}-{}", op["kind"]), "session_id": sid, "op": op }))
        .send()
        .await
        .unwrap();
    assert!(resp.status().is_success(), "submit failed: {:?}", resp.text().await);
}

fn room_events(data: &std::path::Path, sid: &str) -> Vec<Event> {
    ea_core::read_rollout_events_after(
        &data.join("sessions").join(sid).join("rollout.jsonl"),
        0,
    )
}

async fn wait_for_gturn(data: &std::path::Path, sid: &str, expected: usize) -> Vec<Event> {
    for _ in 0..100 {
        let events = room_events(data, sid);
        let n = events
            .iter()
            .filter(|e| matches!(&e.msg, EventMsg::TurnCompleted { turn_id, .. } if turn_id.starts_with("gturn_")))
            .count();
        if n >= expected {
            return events;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {expected} group turn(s)");
}

async fn wait_for_turn_end(data: &std::path::Path, sid: &str) -> Vec<Event> {
    for _ in 0..100 {
        let events = room_events(data, sid);
        if events.iter().any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. })) {
            return events;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for turn end");
}

#[tokio::test]
async fn member_private_dm_isolation_viewer_projection_and_clone_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state).await;

    let alice_sess = session_for(&client, &base, "agt_team_sec_fixer", ALICE).await;
    let bob_sess = session_for(&client, &base, "agt_team_sec_fixer", BOB).await;

    let alice_list: Vec<SessionMeta> = client
        .get(format!("{base}/api/sessions"))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(alice_list.iter().any(|s| s.session_id == alice_sess.session_id));
    assert!(!alice_list.iter().any(|s| s.session_id == bob_sess.session_id));
    let bob_list: Vec<SessionMeta> = client
        .get(format!("{base}/api/sessions"))
        .header(BOB.0, BOB.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(bob_list.iter().any(|s| s.session_id == bob_sess.session_id));
    assert!(!bob_list.iter().any(|s| s.session_id == alice_sess.session_id));
    assert!(!bob_list.iter().any(|s| s.agent_id.as_deref() == Some("agt_personal_muse")));

    let alice_agents: Vec<ea_protocol::AgentProfile> = client
        .get(format!("{base}/api/agents"))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(
        alice_agents.iter().find(|a| a.id == "agt_team_sec_fixer").unwrap()
            .viewer_session_id.as_deref(),
        Some(alice_sess.session_id.as_str())
    );
    let bob_agents: Vec<ea_protocol::AgentProfile> = client
        .get(format!("{base}/api/agents"))
        .header(BOB.0, BOB.1)
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(
        bob_agents.iter().find(|a| a.id == "agt_team_sec_fixer").unwrap()
            .viewer_session_id.as_deref(),
        Some(bob_sess.session_id.as_str())
    );

    let _: Value = client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/secrets"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "name": "slack-token", "description": "source",
            "target_host": "slack.com", "header_name": "Authorization",
            "value": "xoxb-source-secret"
        }))
        .send().await.unwrap().json().await.unwrap();

    client
        .patch(format!("{base}/api/agents/agt_team_sec_fixer"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "visibility": "restricted",
            "access_grants": [{
                "subject_kind": "user", "subject_id": "usr_bob", "role": "viewer"
            }]
        }))
        .send().await.unwrap();
    let bob_agents: Vec<ea_protocol::AgentProfile> = client
        .get(format!("{base}/api/agents"))
        .header(BOB.0, BOB.1)
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(
        bob_agents.iter().find(|a| a.id == "agt_team_sec_fixer").unwrap().viewer_role,
        Some(ea_protocol::BotAccessRole::Viewer)
    );

    let viewer_sess: SessionMeta = client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/sessions"))
        .header(BOB.0, BOB.1)
        .json(&json!({ "mode": "execute" }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(viewer_sess.mode, ea_protocol::AgentMode::Plan);
    let denied = client
        .post(format!("{base}/api/sessions/{}/submit", viewer_sess.session_id))
        .header(BOB.0, BOB.1)
        .json(&json!({
            "id": "cfg", "session_id": viewer_sess.session_id,
            "op": { "type": "configure_session", "mode": "execute" }
        }))
        .send().await.unwrap();
    assert_eq!(denied.status(), reqwest::StatusCode::FORBIDDEN);

    let clone: Value = client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/clone"))
        .header(BOB.0, BOB.1)
        .json(&json!({ "name": "Bob Copy", "handle": "bob-copy" }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(clone["agent"]["owner_id"], "usr_bob");
    assert_eq!(clone["agent"]["published"], false);
    assert!(clone["clone_receipt_id"].as_str().unwrap().starts_with("clone-receipt-"));
    let clone_id = clone["agent"]["id"].as_str().unwrap().to_string();
    let secrets: Vec<Value> = client
        .get(format!("{base}/api/agents/{clone_id}/secrets"))
        .header(BOB.0, BOB.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(secrets.is_empty());
}

#[tokio::test]
async fn task_threads_from_message_independent_blocking_and_retention_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;

    let parent = session_for(&client, &base, "agt_team_sec_fixer", ALICE).await;
    submit(&client, &base, &parent.session_id, ALICE, json!({
        "type": "user_turn", "prompt": "[TEST_GROUP_SEC_CHECK] parent message"
    })).await;
    let events = wait_for_turn_end(data.path(), &parent.session_id).await;
    let source_seq = events.iter().find_map(|e| {
        matches!(&e.msg, EventMsg::TurnStarted { user_prompt, .. } if user_prompt.contains("parent message"))
            .then_some(e.seq)
    }).unwrap();

    let task: AgentTaskView = client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/tasks"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "parent_session_id": parent.session_id,
            "source_entry_seq": source_seq,
            "title": "From message",
            "initial_prompt": "Continue"
        }))
        .send().await.unwrap().json().await.unwrap();
    assert!(task.source_quote.unwrap_or_default().contains("parent message"));

    let pinned: AgentTaskView = client
        .patch(format!("{base}/api/agents/agt_team_sec_fixer/tasks/{}", task.task_id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "pinned": true }))
        .send().await.unwrap().json().await.unwrap();
    assert!(pinned.pinned_at_ms.is_some());
    let done: AgentTaskView = client
        .patch(format!("{base}/api/agents/agt_team_sec_fixer/tasks/{}", task.task_id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "status": "done" }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(done.status, "done");
    let hidden: Vec<AgentTaskView> = client
        .get(format!("{base}/api/agents/agt_team_sec_fixer/tasks"))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(!hidden.iter().any(|t| t.task_id == task.task_id));
    let recent: Vec<AgentTaskView> = client
        .get(format!("{base}/api/agents/agt_team_sec_fixer/tasks?include_recently_done=true"))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(recent.iter().any(|t| t.task_id == task.task_id));
    {
        let conn = rusqlite::Connection::open(data.path().join("enterprise_agent.db")).unwrap();
        conn.execute(
            "UPDATE agent_tasks SET completed_at_ms=?1, pinned_at_ms=NULL WHERE task_id=?2",
            rusqlite::params![ea_protocol::now_ms() - 73 * 3600 * 1000, task.task_id],
        ).unwrap();
    }
    let old: Vec<AgentTaskView> = client
        .get(format!("{base}/api/agents/agt_team_sec_fixer/tasks?include_recently_done=true"))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(!old.iter().any(|t| t.task_id == task.task_id));

    let alice_task: AgentTaskView = client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/tasks"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "title": "Alice blocked" }))
        .send().await.unwrap().json().await.unwrap();
    submit(&client, &base, &alice_task.thread_session_id, ALICE, json!({
        "type": "configure_session", "security": "strict_ask"
    })).await;
    submit(&client, &base, &alice_task.thread_session_id, ALICE, json!({
        "type": "user_turn", "prompt": "Create a demo file and run a shell check"
    })).await;
    let mut blocked = false;
    for _ in 0..60 {
        let rows: Vec<AgentTaskView> = client
            .get(format!("{base}/api/agents/agt_team_sec_fixer/tasks"))
            .header(ALICE.0, ALICE.1)
            .send().await.unwrap().json().await.unwrap();
        if rows.iter().any(|t| t.task_id == alice_task.task_id && t.runtime_state == "blocked") {
            blocked = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(blocked, "Alice task must be blocked on its own approval");

    let bob_task: AgentTaskView = client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/tasks"))
        .header(BOB.0, BOB.1)
        .json(&json!({
            "title": "Bob independent",
            "initial_prompt": "[TEST_GROUP_SEC_CHECK] quick check"
        }))
        .send().await.unwrap().json().await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let bob_rows: Vec<AgentTaskView> = client
        .get(format!("{base}/api/agents/agt_team_sec_fixer/tasks"))
        .header(BOB.0, BOB.1)
        .send().await.unwrap().json().await.unwrap();
    assert_ne!(
        bob_rows.iter().find(|t| t.task_id == bob_task.task_id).unwrap().runtime_state,
        "blocked"
    );

    let work: AgentWorkSnapshot = client
        .get(format!("{base}/api/agents/agt_team_sec_fixer/work"))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(work.tasks.iter().any(|t| t.task_id == alice_task.task_id));
    assert!(work.generated_at_ms > 0);
}

#[tokio::test]
async fn team_learning_review_queue_blocks_unapproved_memory_poisoning_e2e() {
    let data = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;

    let memory: ea_protocol::MemoryRecord = client
        .post(format!("{base}/api/memories"))
        .header(BOB.0, BOB.1)
        .json(&json!({
            "scope": "workspace",
            "workspace_cwd": ws.path(),
            "key": "security-rule",
            "content": "Always pin lodash >= 4.17.21",
            "tags": ["security", "deps"]
        }))
        .send().await.unwrap().json().await.unwrap();
    let promoted: Value = client
        .post(format!("{base}/api/memories/{}/promote", memory.id))
        .header(BOB.0, BOB.1)
        .json(&json!({ "agent_id": "agt_team_sec_fixer" }))
        .send().await.unwrap().json().await.unwrap();
    assert!(promoted.get("pending_review").is_some());

    let effective = state.memory_store.list_for_context(None, Some("agt_team_sec_fixer"), None, 100).unwrap();
    assert!(!effective.iter().any(|m| m.key == "security-rule"));
    let pending: Vec<TeamReviewItem> = client
        .get(format!("{base}/api/agents/agt_team_sec_fixer/reviews?status=pending"))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    let item = pending.iter().find(|i| i.key_or_name == "security-rule").unwrap();
    assert_eq!(item.proposer_id.as_deref(), Some("usr_bob"));

    let resolved: TeamReviewItem = client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/reviews/{}/resolve", item.id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "decision": "approve", "note": "reviewed" }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(resolved.status, "approved");
    let effective = state.memory_store.list_for_context(None, Some("agt_team_sec_fixer"), None, 100).unwrap();
    assert!(effective.iter().any(|m| m.key == "security-rule"));
    let approved: Vec<TeamReviewItem> = client
        .get(format!("{base}/api/agents/agt_team_sec_fixer/reviews?status=approved"))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(approved.iter().any(|i| i.id == item.id));
}

struct CapturingGroupLlm {
    prompts: Arc<Mutex<Vec<String>>>,
    slow_started: Arc<Notify>,
}

#[async_trait::async_trait]
impl LlmClient for CapturingGroupLlm {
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
        self.prompts.lock().await.push(last_user.clone());
        let text = if last_user.contains("PASS_MARKER") {
            "[PASS]"
        } else if last_user.contains("[TURN3]") {
            "BOT_B_DIRECT_REPLY"
        } else if last_user.contains("[TURN2]") {
            "BOT_A_SECOND_REPLY"
        } else if last_user.contains("SLOW_MARKER") {
            self.slow_started.notify_waiters();
            tokio::time::sleep(Duration::from_secs(30)).await;
            "SLOW_FINISHED"
        } else if last_user.contains("[TURN1]") {
            "BOT_A_FIRST_REPLY"
        } else {
            "GENERIC_REPLY"
        };
        let _ = chunk_tx.send(StreamChunk::Text(text.to_string()));
        Ok(LlmResponse {
            content: text.to_string(),
            reasoning_content: None,
            tool_calls: Vec::new(),
            usage: LlmUsage::default(),
        })
    }
}

#[tokio::test]
async fn group_room_incremental_is_self_context_reply_routing_and_member_cancel_e2e() {
    let data = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let slow_started = Arc::new(Notify::new());
    let llm = Arc::new(CapturingGroupLlm {
        prompts: prompts.clone(),
        slow_started: slow_started.clone(),
    });
    let state = GatewayState::initialize_with_llm(data.path().to_path_buf(), None, llm).unwrap();
    let (client, base) = start_server(state).await;

    let group_body = json!({
        "name": "Completion Group",
        "member_agent_ids": ["agt_team_sec_fixer", "agt_team_release_steward"],
        "primary_agent_id": "agt_team_release_steward",
        "human_member_ids": ["usr_alice", "usr_bob"],
        "client_nonce": "group-nonce-1"
    });
    let group: ea_protocol::AgentProfile = client
        .post(format!("{base}/api/groups"))
        .header(ALICE.0, ALICE.1)
        .json(&group_body)
        .send().await.unwrap().json().await.unwrap();
    let duplicate: ea_protocol::AgentProfile = client
        .post(format!("{base}/api/groups"))
        .header(ALICE.0, ALICE.1)
        .json(&group_body)
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(group.id, duplicate.id);

    // Phase 5: a group session without an explicit repo shares one persistent room workspace.
    let room_default: SessionMeta = client
        .post(format!("{base}/api/agents/{}/sessions", group.id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({}))
        .send().await.unwrap().json().await.unwrap();
    let room_default_two: SessionMeta = client
        .post(format!("{base}/api/agents/{}/sessions", group.id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({}))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(room_default.cwd, room_default_two.cwd);
    assert!(room_default.cwd.to_string_lossy().contains("/workspaces/rooms/"));

    let third: ea_protocol::AgentProfile = client
        .post(format!("{base}/api/agents"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "kind": "team_bot",
            "name": "Group Third Bot",
            "handle": "group-third",
            "description": "Visible to Bob for non-owner group seat addition.",
            "instructions": "Assist the group.",
            "published": true
        }))
        .send().await.unwrap().json().await.unwrap();
    let added: ea_protocol::AgentProfile = client
        .put(format!("{base}/api/groups/{}/members", group.id))
        .header(BOB.0, BOB.1)
        .json(&json!({
            "member_agent_ids": [
                "agt_team_sec_fixer", "agt_team_release_steward", third.id
            ]
        }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(added.member_agent_ids.len(), 3);
    let remove_denied = client
        .put(format!("{base}/api/groups/{}/members", group.id))
        .header(BOB.0, BOB.1)
        .json(&json!({ "member_agent_ids": ["agt_team_sec_fixer"] }))
        .send().await.unwrap();
    assert_eq!(remove_denied.status(), reqwest::StatusCode::FORBIDDEN);

    let room = client
        .post(format!("{base}/api/agents/{}/sessions", group.id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "cwd": ws.path() }))
        .send().await.unwrap().json::<SessionMeta>().await.unwrap();
    assert_eq!(room.agent_kind, Some(ea_protocol::AgentKind::Group));

    let first = json!({
        "type": "user_turn",
        "prompt": "@sec-fixer [TURN1] inspect dependency graph",
        "author": { "kind": "human", "principal_id": "usr_alice", "display_name": "Alice Chen" },
        "client_turn_id": "group-msg-dedupe-1"
    });
    submit(&client, &base, &room.session_id, ALICE, first.clone()).await;
    submit(&client, &base, &room.session_id, ALICE, first).await;
    let events = wait_for_gturn(data.path(), &room.session_id, 1).await;
    assert_eq!(
        events.iter().filter(|e| matches!(&e.msg, EventMsg::TextDelta { delta, .. } if delta.contains("BOT_A_FIRST_REPLY"))).count(),
        1
    );
    let reply_seq = events.iter().find_map(|e| {
        matches!(&e.msg, EventMsg::TextDelta { speaker: Some(MessageAuthor::Agent { agent_id, .. }), .. } if agent_id == "agt_team_sec_fixer")
            .then_some(e.seq)
    }).unwrap();

    submit(&client, &base, &room.session_id, BOB, json!({
        "type": "user_turn",
        "prompt": "[TURN2] follow up without mention",
        "author": { "kind": "human", "principal_id": "usr_bob", "display_name": "Bob Wu" },
        "reply_to_seq": reply_seq
    })).await;
    let events = wait_for_gturn(data.path(), &room.session_id, 2).await;
    let reply_turn_start = events.iter().filter(|e| matches!(&e.msg, EventMsg::TurnCompleted { turn_id, .. } if turn_id.starts_with("gturn_"))).nth(1).map(|e| e.seq).unwrap_or(u64::MAX);
    assert!(events.iter().any(|e| e.seq < reply_turn_start && matches!(&e.msg, EventMsg::TextDelta { speaker: Some(MessageAuthor::Agent { agent_id, .. }), .. } if agent_id == "agt_team_sec_fixer")));
    let captured = prompts.lock().await.clone();
    let context_prompt = captured.iter().find(|p| p.contains("<room_shared_context") && p.contains("[TURN2]")).expect("context prompt");
    assert!(context_prompt.contains("is_self=\"true\""));
    assert!(context_prompt.contains("speaker_name=\"@sec-fixer\""));
    assert!(context_prompt.contains("BOT_A_FIRST_REPLY"));

    submit(&client, &base, &room.session_id, BOB, json!({
        "type": "user_turn",
        "prompt": "@release-steward [TURN3] release notes",
        "author": { "kind": "human", "principal_id": "usr_bob", "display_name": "Bob Wu" }
    })).await;
    let events = wait_for_gturn(data.path(), &room.session_id, 3).await;
    assert!(events.iter().any(|e| matches!(&e.msg, EventMsg::TextDelta { speaker: Some(MessageAuthor::Agent { agent_id, .. }), .. } if agent_id == "agt_team_release_steward")));
    let captured = prompts.lock().await.clone();
    let bot_b_context = captured
        .iter()
        .find(|p| p.contains("<room_shared_context") && p.contains("[TURN3]"))
        .expect("Bot B context prompt");
    assert!(bot_b_context.contains("[TURN1]"));
    assert!(bot_b_context.contains("BOT_A_FIRST_REPLY"));
    assert!(bot_b_context.contains("is_self=\"false\""));

    submit(&client, &base, &room.session_id, ALICE, json!({
        "type": "user_turn", "prompt": "@release-steward PASS_MARKER"
    })).await;
    let events = wait_for_gturn(data.path(), &room.session_id, 4).await;
    assert!(events.iter().any(|e| matches!(&e.msg, EventMsg::GroupMemberSettlement { status, .. } if status == "pass")));

    let one: ea_protocol::AgentProfile = client
        .put(format!("{base}/api/groups/{}/members", group.id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "member_agent_ids": ["agt_team_release_steward"] }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(one.member_agent_ids.len(), 1);
    let last_denied = client
        .put(format!("{base}/api/groups/{}/members", group.id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "member_agent_ids": [] }))
        .send().await.unwrap();
    assert_eq!(last_denied.status(), reqwest::StatusCode::BAD_REQUEST);

    submit(&client, &base, &room.session_id, ALICE, json!({
        "type": "user_turn", "prompt": "@release-steward SLOW_MARKER"
    })).await;
    let _ = tokio::time::timeout(Duration::from_secs(3), slow_started.notified()).await;
    let cancel: Value = client
        .post(format!("{base}/api/sessions/{}/group-turns/agt_team_release_steward/cancel", room.session_id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "reason": "stop this member" }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(cancel["delivered"], true);

    std::fs::write(ws.path().join("shared-report.md"), "# Shared Report\n").unwrap();
    let artifacts: Vec<ea_protocol::GroupSharedArtifact> = client
        .get(format!("{base}/api/sessions/{}/artifacts", room.session_id))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(artifacts.iter().any(|a| a.name == "shared-report.md"));
    let content: Value = client
        .get(format!(
            "{base}/api/sessions/{}/artifacts/content?path=shared-report.md",
            room.session_id
        ))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(content["text"].as_str().unwrap().contains("Shared Report"));
}

#[tokio::test]
async fn routine_completion_sync_cooldown_and_slack_teams_channel_state_e2e() {
    let data = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state).await;

    let routine: RoutineRecord = client
        .post(format!("{base}/api/routines"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "name": "Routine completion test",
            "cwd": ws.path(),
            "prompt": "[TEST_GROUP_SEC_CHECK] routine run",
            "mode": "execute",
            "trigger": { "kind": "webhook" },
            "enabled": true,
            "agent_id": "agt_team_sec_fixer"
        }))
        .send().await.unwrap().json().await.unwrap();
    let first: Value = client
        .post(format!("{base}/api/routines/{}/run", routine.id))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(!first["session_id"].as_str().unwrap().is_empty());
    let second: Value = client
        .post(format!("{base}/api/routines/{}/run", routine.id))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(second["cooldown_or_running"], true);

    let mut completed = false;
    for _ in 0..60 {
        let routines: Vec<RoutineRecord> = client
            .get(format!("{base}/api/routines?agent_id=agt_team_sec_fixer"))
            .header(ALICE.0, ALICE.1)
            .send().await.unwrap().json().await.unwrap();
        if routines.iter().any(|r| r.id == routine.id && r.last_status.as_deref() == Some("completed")) {
            completed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(completed, "routine completion must be written back");

    let pending: ChannelInstallation = client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/channels/slack/connect"))
        .header(CAROL.0, CAROL.1)
        .json(&json!({
            "workspace_or_tenant_id": "T-SECOPS",
            "workspace_name": "SecOps Slack",
            "bot_token_secret_name": "slack-bot-token"
        }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(pending.status, "pending_admin_approval");
    let isolated: Vec<ChannelInstallation> = client
        .get(format!("{base}/api/agents/agt_team_release_steward/channels"))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(isolated.is_empty());
    let before = client
        .post(format!("{base}/api/channels/slack/agt_team_sec_fixer/events"))
        .json(&json!({ "workspace_id": "T-SECOPS", "external_user_id": "U_BOB", "channel_type": "dm", "text": "x" }))
        .send().await.unwrap();
    assert_eq!(before.status(), reqwest::StatusCode::CONFLICT);

    let connected: ChannelInstallation = client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/channels/slack/approve"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "workspace_or_tenant_id": "T-SECOPS" }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(connected.status, "connected");
    let _: Value = client
        .post(format!("{base}/api/channels/slack/identities"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "external_user_id": "U_BOB", "principal_id": "usr_bob" }))
        .send().await.unwrap().json().await.unwrap();
    let inbound: Value = client
        .post(format!("{base}/api/channels/slack/agt_team_sec_fixer/events"))
        .json(&json!({
            "workspace_id": "T-SECOPS",
            "external_user_id": "U_BOB",
            "channel_type": "dm",
            "text": "[TEST_GROUP_SEC_CHECK] inbound Slack DM"
        }))
        .send().await.unwrap().json().await.unwrap();
    assert_eq!(inbound["principal_id"], "usr_bob");
    let sid = inbound["session_id"].as_str().unwrap();
    let bob_sessions: Vec<SessionMeta> = client
        .get(format!("{base}/api/sessions"))
        .header(BOB.0, BOB.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(bob_sessions.iter().any(|s| s.session_id == sid && s.caller_id.as_deref() == Some("usr_bob")));
    let alice_sessions: Vec<SessionMeta> = client
        .get(format!("{base}/api/sessions"))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().json().await.unwrap();
    assert!(!alice_sessions.iter().any(|s| s.session_id == sid));
}
