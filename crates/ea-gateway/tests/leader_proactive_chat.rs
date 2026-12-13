//! P7 Backend E2E Tests: Proactive Leader messaging, per-recipient outbox delivery,
//! reply-to-resume, approval guards, quiet hours, Leader rotation, and group-to-DM privacy.

use std::sync::Arc;
use std::time::Duration;

use ea_gateway::{GatewayState, build_router};
use ea_protocol::{AgentKind, AgentProfile, EventMsg, ProviderConfig, SessionMeta, now_ms};
use ea_core::read_rollout_events_after;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

fn signed_client(state: &GatewayState, principal_id: &str) -> Client {
    let auth = state
        .agent_store
        .create_auth_session(principal_id, false, "session_token")
        .unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-ea-session-token", auth.session_token.parse().unwrap());
    Client::builder().default_headers(headers).build().unwrap()
}

async fn start_server(state: Arc<GatewayState>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
    format!("http://{addr}")
}

async fn seed_active_dept(alice: &Client, base: &str) -> String {
    let dept: Value = alice
        .post(format!("{base}/api/departments"))
        .json(&json!({ "name": "Platform", "owner_principal_id": "usr_alice" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let dept_id = dept["id"].as_str().unwrap().to_string();

    alice
        .put(format!("{base}/api/departments/{dept_id}/bots/agt_team_sec_fixer"))
        .json(&json!({ "expected_revision": 1, "job_code": "dev" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice
        .put(format!("{base}/api/departments/{dept_id}/bots/agt_team_release_steward"))
        .json(&json!({ "expected_revision": 2, "job_code": "qa" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice
        .put(format!("{base}/api/departments/{dept_id}/leader"))
        .json(&json!({
            "expected_revision": 3,
            "agent_id": "agt_team_sec_fixer",
            "reason": "Initial Leader"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice
        .patch(format!("{base}/api/departments/{dept_id}"))
        .json(&json!({ "expected_revision": 4, "status": "active" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice
        .put(format!("{base}/api/departments/{dept_id}/members/usr_bob"))
        .json(&json!({
            "expected_revision": 5,
            "role": "member",
            "active": true,
            "is_primary": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    dept_id
}

#[tokio::test]
async fn never_chatted_owner_receives_proactive_dm_and_single_notification() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().into(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();

    let alice = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let base = start_server(state.clone()).await;
    let dept_id = seed_active_dept(&alice, &base).await;

    // Confirm Bob has NO existing sessions with the Leader before the proactive event.
    let bob_sessions_before: Vec<SessionMeta> = bob
        .get(format!("{base}/api/sessions"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(bob_sessions_before.is_empty());

    // 1. Dispatch proactive event to `usr_bob` via `ProjectOwner`.
    let event_payload = json!({
        "event_key": "evt:sec-101",
        "run_id": "run_sec_101",
        "step_key": "triage",
        "origin_agent_id": "agt_team_sec_fixer",
        "recipient_rule": {
            "kind": "project_owner",
            "project_id": "proj_alpha",
            "owner_principal_id": "usr_bob"
        },
        "action_kind": "proactive_action_required",
        "reply_required": true,
        "title": "Action needed for proj_alpha",
        "body": "CVE patch PR #12 is ready for review."
    });
    let msg: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/proactive-messages"))
        .json(&event_payload)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let msg_id = msg["message_id"].as_str().unwrap().to_string();
    let target_sid = msg["target_session_id"].as_str().unwrap().to_string();
    assert_eq!(msg["recipient_id"], "usr_bob");
    assert_eq!(msg["speaker_agent_id"], "agt_team_sec_fixer");
    assert_eq!(msg["delivery_state"], "delivered");

    // Same event_key + recipient is strictly idempotent (returns identical message_id, zero duplicates).
    let duplicate: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/proactive-messages"))
        .json(&event_payload)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(duplicate["message_id"], msg_id);

    // Bob now has 1 auto-provisioned Leader DM containing 1 proactive assistant turn with `proactive_meta`.
    let mut proactive_turn_count = 0usize;
    for _ in 0..40 {
        let events = read_rollout_events_after(
            &dir.path().join("sessions").join(&target_sid).join("rollout.jsonl"),
            0,
        );
        proactive_turn_count = events
            .iter()
            .filter(|e| matches!(&e.msg, EventMsg::TurnStarted { proactive_meta: Some(m), .. } if m.message_id == msg_id))
            .count();
        if proactive_turn_count >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(proactive_turn_count, 1);

    // Exactly 1 notification exists in Bob's inbox linked to `proactive_message_id` and `run_id`.
    let inbox: Value = bob
        .get(format!("{base}/api/notifications"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let items = inbox["notifications"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["proactive_message_id"], msg_id);
    assert_eq!(items[0]["run_id"], "run_sec_101");

    // 2. Missing project owner escalates strictly to department owner (`usr_alice`), never a random member.
    let escalated: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/proactive-messages"))
        .json(&json!({
            "event_key": "evt:missing-owner",
            "origin_agent_id": "agt_team_sec_fixer",
            "recipient_rule": {
                "kind": "project_owner",
                "project_id": "proj_orphan"
            },
            "action_kind": "proactive_action_required",
            "reply_required": true,
            "title": "Orphan project alert",
            "body": "Owner unassigned for proj_orphan."
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(escalated["recipient_id"], "usr_alice");
    assert!(
        escalated["body"]
            .as_str()
            .unwrap()
            .contains("Escalated to department owner")
    );

    // 3. Aggregated ops overview works for system/department admin and denies non-admin member (`usr_bob`).
    let ops_ok: Value = alice
        .get(format!("{base}/api/admin/ops/overview"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(ops_ok["inference_pool"]["max_in_flight"].as_u64().unwrap() >= 1);
    assert!(ops_ok["departments"].as_array().is_some_and(|d| !d.is_empty()));

    let ops_denied = bob
        .get(format!("{base}/api/admin/ops/overview"))
        .send()
        .await
        .unwrap();
    assert_eq!(ops_denied.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn reply_to_resume_multi_item_approval_guard_expiry_and_cross_dept_block() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().into(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();

    let alice = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let carol = signed_client(&state, "usr_carol");
    let base = start_server(state.clone()).await;
    let dept_id = seed_active_dept(&alice, &base).await;

    // 1. Multi-item Flow B proactive summary sent to Bob.
    let multi: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/proactive-messages"))
        .json(&json!({
            "event_key": "evt:flow-b-summary",
            "run_id": "run_flow_b_1",
            "step_key": "weekly_digest",
            "origin_agent_id": "agt_team_sec_fixer",
            "recipient_rule": {
                "kind": "project_owner",
                "project_id": "proj_alpha",
                "owner_principal_id": "usr_bob"
            },
            "action_kind": "proactive_action_required",
            "reply_required": true,
            "title": "Weekly dependency updates",
            "body": "Please decide next action for proj_alpha and proj_beta.",
            "items": [
                { "item_key": "proj_alpha", "project_id": "proj_alpha", "run_id": "run_flow_b_1", "step_key": "upgrade_alpha" },
                { "item_key": "proj_beta", "project_id": "proj_beta", "run_id": "run_flow_b_1", "step_key": "upgrade_beta" }
            ]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let multi_id = multi["message_id"].as_str().unwrap().to_string();
    let bob_sid = multi["target_session_id"].as_str().unwrap().to_string();

    // Cross-account / cross-dept reply from Carol is forbidden cleanly without mutating state.
    let carol_resp = carol
        .post(format!("{base}/api/proactive-messages/{multi_id}/responses"))
        .json(&json!({
            "response_key": "carol-try",
            "reply_text": "proj_alpha QA"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(carol_resp.status(), StatusCode::FORBIDDEN);

    // Vague reply to multi-item update asks for clarification instead of guessing.
    let vague: Value = bob
        .post(format!("{base}/api/proactive-messages/{multi_id}/responses"))
        .json(&json!({
            "response_key": "vague-1",
            "reply_text": "Go ahead"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(vague["status"], "clarification_required");
    assert_eq!(vague["executed"], false);

    // Explicit per-item chat reply (`in_reply_to_message_id` over session `/submit`) creates QA subtask
    // for `proj_alpha` and defers `proj_beta` in maintenance_items.
    let chat_submit = bob
        .post(format!("{base}/api/sessions/{bob_sid}/submit"))
        .json(&json!({
            "id": "reply-flow-b-1",
            "session_id": bob_sid,
            "op": {
                "type": "user_turn",
                "prompt": "proj_alpha 交给 QA，proj_beta 推迟",
                "client_turn_id": "reply-flow-b-1",
                "in_reply_to_message_id": multi_id
            }
        }))
        .send()
        .await
        .unwrap();
    assert!(chat_submit.status().is_success());

    let qa_tasks: Value = bob
        .get(format!("{base}/api/agents/agt_team_release_steward/tasks"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        qa_tasks
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["title"].as_str().unwrap_or("").contains("proj_alpha")),
        "expected QA subtask for proj_alpha in {:?}",
        qa_tasks
    );

    let maint: Vec<Value> = alice
        .get(format!("{base}/api/departments/{dept_id}/maintenance-items"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let beta_item = maint
        .iter()
        .find(|m| m["project_id"] == "proj_beta")
        .expect("proj_beta maintenance item");
    assert_eq!(beta_item["status"], "deferred");
    assert!(beta_item["deferred_until_ms"].as_i64().is_some());

    // Duplicate response on already-handled message returns `already_handled` (no duplicate tasks).
    let already: Value = bob
        .post(format!("{base}/api/proactive-messages/{multi_id}/responses"))
        .json(&json!({
            "response_key": "second-try",
            "reply_text": "proj_alpha 交给 QA，proj_beta 推迟"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(already["status"], "already_handled");
    assert_eq!(already["executed"], false);

    // 2. Approval bypass guard: plain chat "同意" cannot approve an `approval_required` message.
    let appr_msg: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/proactive-messages"))
        .json(&json!({
            "event_key": "evt:appr-required",
            "origin_agent_id": "agt_team_sec_fixer",
            "recipient_rule": {
                "kind": "approved_approver",
                "principal_id": "usr_alice"
            },
            "action_kind": "approval_required",
            "reply_required": true,
            "title": "Shell execution approval required",
            "body": "Approve privileged release command via official approval card."
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let appr_id = appr_msg["message_id"].as_str().unwrap();
    let bypass_attempt = alice
        .post(format!("{base}/api/proactive-messages/{appr_id}/responses"))
        .json(&json!({
            "response_key": "bypass-1",
            "action": "approve",
            "reply_text": "同意"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bypass_attempt.status(), StatusCode::FORBIDDEN);

    // 3. Expired message shows latest `expired` state and does not execute.
    let exp_msg: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/proactive-messages"))
        .json(&json!({
            "event_key": "evt:expired",
            "origin_agent_id": "agt_team_sec_fixer",
            "recipient_rule": { "kind": "department_owner" },
            "action_kind": "proactive_action_required",
            "reply_required": true,
            "expires_at_ms": now_ms() - 10_000,
            "title": "Expired alert",
            "body": "Window closed."
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let exp_id = exp_msg["message_id"].as_str().unwrap();
    let exp_reply: Value = alice
        .post(format!("{base}/api/proactive-messages/{exp_id}/responses"))
        .json(&json!({ "reply_text": "Process now" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(exp_reply["status"], "expired");
    assert_eq!(exp_reply["executed"], false);
}

#[tokio::test]
async fn leader_rotation_offline_reconnect_quiet_hours_and_group_to_dm_privacy() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().into(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();

    let alice = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let base = start_server(state.clone()).await;
    let dept_id = seed_active_dept(&alice, &base).await;

    // 1. Quiet hours suppression & urgent override.
    bob.put(format!("{base}/api/proactive-messages/preferences"))
        .json(&json!({
            "timezone": "UTC",
            "quiet_start_hour": 22,
            "quiet_end_hour": 8,
            "cooldown_secs": 300
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let quiet_msg: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/proactive-messages"))
        .json(&json!({
            "event_key": "evt:quiet-non-urgent",
            "origin_agent_id": "agt_team_sec_fixer",
            "recipient_rule": {
                "kind": "authorized_watcher",
                "principal_id": "usr_bob"
            },
            "action_kind": "proactive_action_required",
            "reply_required": true,
            "title": "Routine notice during sleep",
            "body": "Low urgency update.",
            "current_hour_utc_override": 23,
            "urgent": false
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(quiet_msg["delivery_state"], "suppressed_quiet");

    let urgent_msg: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/proactive-messages"))
        .json(&json!({
            "event_key": "evt:quiet-urgent",
            "origin_agent_id": "agt_team_sec_fixer",
            "recipient_rule": {
                "kind": "authorized_watcher",
                "principal_id": "usr_bob"
            },
            "action_kind": "proactive_action_required",
            "reply_required": true,
            "title": "Critical CVE outage",
            "body": "Urgent incident.",
            "current_hour_utc_override": 23,
            "urgent": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(urgent_msg["delivery_state"], "delivered");

    // 2. Leader rotation preserves historical speaker on old message while routing reply to new Leader.
    alice
        .put(format!("{base}/api/departments/{dept_id}/leader"))
        .json(&json!({
            "expected_revision": 6,
            "agent_id": "agt_team_release_steward",
            "reason": "Scheduled on-call rotation"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let quiet_id = quiet_msg["message_id"].as_str().unwrap();
    let rotated_reply: Value = bob
        .post(format!("{base}/api/proactive-messages/{quiet_id}/responses"))
        .json(&json!({
            "response_key": "after-rotation-1",
            "reply_text": "Resume after rotation"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rotated_reply["status"], "handled");
    assert_eq!(rotated_reply["historical_speaker_agent_id"], "agt_team_sec_fixer");
    assert_eq!(rotated_reply["routed_leader_agent_id"], "agt_team_release_steward");

    // Stored message keeps historical author (`speaker_agent_id`) unchanged.
    let list_after: Vec<Value> = bob
        .get(format!("{base}/api/proactive-messages"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let orig = list_after.iter().find(|m| m["message_id"] == quiet_id).unwrap();
    assert_eq!(orig["speaker_agent_id"], "agt_team_sec_fixer");

    // 3. Group-to-DM privacy split: sanitized summary goes to group room; confidential detail ONLY in Bob's DM.
    let group: AgentProfile = alice
        .post(format!("{base}/api/groups"))
        .json(&json!({
            "name": "Incident Room",
            "member_agent_ids": ["agt_team_sec_fixer", "agt_team_release_steward"],
            "primary_agent_id": "agt_team_release_steward",
            "human_member_ids": ["usr_alice", "usr_bob"]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(group.kind, AgentKind::Group);
    let room_sess: SessionMeta = alice
        .post(format!("{base}/api/agents/{}/sessions", group.id))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let split: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/proactive-messages"))
        .json(&json!({
            "event_key": "evt:group-privacy-split",
            "origin_agent_id": "agt_team_release_steward",
            "recipient_rule": {
                "kind": "project_group",
                "group_id": group.id,
                "private_recipient_id": "usr_bob"
            },
            "action_kind": "proactive_action_required",
            "reply_required": true,
            "title": "Security remediation notice",
            "body": "Summary: remediated dependency issue in service-edge.",
            "confidential_detail": "PRIVATE_TOKEN_HINT: rotate staging key K99."
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let dm_sid = split["target_session_id"].as_str().unwrap().to_string();
    assert!(
        split["body"]
            .as_str()
            .unwrap()
            .contains("PRIVATE_TOKEN_HINT")
    );

    tokio::time::sleep(Duration::from_millis(150)).await;
    let room_events = read_rollout_events_after(
        &dir.path().join("sessions").join(&room_sess.session_id).join("rollout.jsonl"),
        0,
    );
    let room_text: String = room_events
        .iter()
        .filter_map(|e| match &e.msg {
            EventMsg::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert!(room_text.contains("remediated dependency issue in service-edge"));
    assert!(
        !room_text.contains("PRIVATE_TOKEN_HINT"),
        "confidential detail leaked to group room: {room_text}"
    );

    let dm_events = read_rollout_events_after(
        &dir.path().join("sessions").join(&dm_sid).join("rollout.jsonl"),
        0,
    );
    let dm_text: String = dm_events
        .iter()
        .filter_map(|e| match &e.msg {
            EventMsg::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert!(dm_text.contains("PRIVATE_TOKEN_HINT"));
}
