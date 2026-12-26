//! P6 Gate 1: Leader dispatch, deterministic `/status`, group routing,
//! independent QA enforcement, and enterprise skill governance tests.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use ea_core::read_rollout_events_after;
use ea_extensions::SkillRegistry;
use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk, ToolCallSpec};
use ea_protocol::{AgentProfile, Event, EventMsg, ProviderConfig, SessionMeta};
use parking_lot::Mutex;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct ProbeLlm {
    calls: AtomicUsize,
    prompts_by_system: Mutex<Vec<(String, String)>>,
    skill_sequence: Mutex<Vec<String>>,
}

#[async_trait]
impl LlmClient for ProbeLlm {
    async fn complete_streaming(
        &self,
        _: &ProviderConfig,
        messages: &[LlmMessage],
        _: &[ea_llm::ToolDefinition],
        tx: mpsc::UnboundedSender<StreamChunk>,
        _: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);

        let system = messages
            .iter()
            .find_map(|m| match m {
                LlmMessage::System { content } => Some(content.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let last_user = messages
            .iter()
            .rev()
            .find_map(|m| match m {
                LlmMessage::User { content, .. } => Some(content.clone()),
                _ => None,
            })
            .unwrap_or_default();
        self.prompts_by_system
            .lock()
            .push((system.clone(), last_user.clone()));

        if last_user.contains("DELEGATE:")
            && !matches!(messages.last(), Some(LlmMessage::Tool { .. }))
        {
            let spec = last_user
                .lines()
                .find_map(|l| l.strip_prefix("DELEGATE:"))
                .unwrap_or("")
                .trim();
            let parts: Vec<&str> = spec.split('|').collect();
            let agent_id = parts.first().copied().unwrap_or("");
            let mode = parts.get(1).copied().unwrap_or("async");
            let expected_job_code = parts.get(2).copied().unwrap_or("");
            let step_key = parts.get(3).copied().unwrap_or("");
            return Ok(LlmResponse {
                content: String::new(),
                reasoning_content: None,
                tool_calls: vec![ToolCallSpec {
                    id: format!("call_delegate_{agent_id}"),
                    name: "bot_send_prompt".to_string(),
                    arguments: json!({
                        "agent_id": agent_id,
                        "prompt": "Execute delegated verification",
                        "mode": mode,
                        "expected_job_code": expected_job_code,
                        "step_key": step_key,
                    })
                    .to_string(),
                }],
                usage: LlmUsage {
                    prompt_tokens: 14,
                    completion_tokens: 7,
                    cached_tokens: 0,
                },
            });
        }

        if last_user.contains("ACTIVATE_SKILL:")
            && !matches!(messages.last(), Some(LlmMessage::Tool { .. }))
        {
            let mut seq = self.skill_sequence.lock();
            let skill = if !seq.is_empty() {
                seq.remove(0)
            } else {
                last_user
                    .lines()
                    .find_map(|l| l.strip_prefix("ACTIVATE_SKILL:"))
                    .unwrap_or("sec-audit")
                    .trim()
                    .to_string()
            };
            return Ok(LlmResponse {
                content: String::new(),
                reasoning_content: None,
                tool_calls: vec![ToolCallSpec {
                    id: format!("call_skill_{skill}"),
                    name: "activate_skill".to_string(),
                    arguments: json!({ "name": skill }).to_string(),
                }],
                usage: LlmUsage {
                    prompt_tokens: 12,
                    completion_tokens: 6,
                    cached_tokens: 0,
                },
            });
        }

        if let Some(LlmMessage::Tool { content, .. }) = messages.last() {
            let reply = format!("TOOL_RESULT::{content}");
            let _ = tx.send(StreamChunk::Text(reply.clone()));
            return Ok(LlmResponse {
                content: reply,
                reasoning_content: None,
                tool_calls: Vec::new(),
                usage: LlmUsage {
                    prompt_tokens: 10,
                    completion_tokens: 8,
                    cached_tokens: 0,
                },
            });
        }

        let all_prompts = messages
            .iter()
            .filter_map(|m| match m {
                LlmMessage::System { content } | LlmMessage::User { content, .. } => {
                    Some(content.as_str())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
            .to_ascii_lowercase();
        let tag = if all_prompts.contains("you are `@secops`") {
            "SEC_FIXER_REPLY"
        } else if all_prompts.contains("you are `@sre-ops`") {
            "RELEASE_STEWARD_REPLY"
        } else if system.to_ascii_lowercase().contains("secops") {
            "SEC_FIXER_REPLY"
        } else if system.to_ascii_lowercase().contains("sre-ops") {
            "RELEASE_STEWARD_REPLY"
        } else {
            "BOT_REPLY"
        };
        let _ = tx.send(StreamChunk::Text(tag.to_string()));
        Ok(LlmResponse {
            content: tag.to_string(),
            reasoning_content: None,
            tool_calls: Vec::new(),
            usage: LlmUsage {
                prompt_tokens: 15,
                completion_tokens: 5,
                cached_tokens: 0,
            },
        })
    }
}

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

async fn wait_for_gturn(data: &std::path::Path, sid: &str, expected: usize) -> Vec<Event> {
    let rollout = data.join("sessions").join(sid).join("rollout.jsonl");
    for _ in 0..100 {
        let events = read_rollout_events_after(&rollout, 0);
        let completed = events
            .iter()
            .filter(|e| {
                matches!(&e.msg, EventMsg::TurnCompleted { turn_id, .. } if turn_id.starts_with("gturn_"))
            })
            .count();
        if completed >= expected {
            return events;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {expected} group turn(s)");
}

#[tokio::test]
async fn explicit_specialist_and_group_routing_zero_leader_calls() {
    let dir = tempfile::tempdir().unwrap();
    let llm = Arc::new(ProbeLlm::default());
    let state = GatewayState::initialize_with_llm(dir.path().into(), None, llm.clone()).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();

    let alice_signed = signed_client(&state, "usr_alice");
    let base = start_server(state.clone()).await;

    // Create active Engineering department with Sec Fixer as Leader + Release Steward as QA specialist.
    let dept: Value = alice_signed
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

    alice_signed
        .put(format!("{base}/api/departments/{dept_id}/bots/agt_team_secops"))
        .json(&json!({ "expected_revision": 1, "job_code": "dev" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .put(format!(
            "{base}/api/departments/{dept_id}/bots/agt_team_sre_ops"
        ))
        .json(&json!({ "expected_revision": 2, "job_code": "qa" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .put(format!("{base}/api/departments/{dept_id}/leader"))
        .json(&json!({
            "expected_revision": 3,
            "agent_id": "agt_team_secops",
            "reason": "Leader triage owner"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .patch(format!("{base}/api/departments/{dept_id}"))
        .json(&json!({ "expected_revision": 4, "status": "active" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let calls_before_direct = llm.calls.load(Ordering::SeqCst);
    // 1. Direct specialist dispatch bypasses Leader completely (`leader_calls == 0`, 0 LLM calls).
    let direct: Value = alice_signed
        .post(format!("{base}/api/departments/{dept_id}/dispatch"))
        .json(&json!({
            "prompt": "Check release checklist",
            "target_agent_id": "agt_team_sre_ops"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(direct["route"], "direct_specialist");
    assert_eq!(direct["leader_calls"], 0);
    assert_eq!(direct["agent_id"], "agt_team_sre_ops");
    assert_eq!(llm.calls.load(Ordering::SeqCst), calls_before_direct);

    // 2. Invalid explicit recipient is rejected cleanly without silent reroute.
    let bad_target = alice_signed
        .post(format!("{base}/api/departments/{dept_id}/dispatch"))
        .json(&json!({
            "prompt": "Check release checklist",
            "target_agent_id": "agt_nonexistent"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_target.status(), StatusCode::BAD_REQUEST);

    // 3. Ambiguous dispatch routes to Leader (`leader_calls == 1`).
    let triage: Value = alice_signed
        .post(format!("{base}/api/departments/{dept_id}/dispatch"))
        .json(&json!({ "prompt": "Help investigate flaky import pipeline" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(triage["route"], "leader_triage");
    assert_eq!(triage["leader_calls"], 1);
    assert_eq!(triage["leader_agent_id"], "agt_team_secops");

    // 4. Deterministic `/status` query answers from `task_runs` with 0 LLM calls.
    let spec_sess: SessionMeta = alice_signed
        .post(format!("{base}/api/agents/agt_team_sre_ops/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let calls_before_status = llm.calls.load(Ordering::SeqCst);
    let empty_status: Value = alice_signed
        .post(format!("{base}/api/departments/{dept_id}/dispatch"))
        .json(&json!({
            "prompt": "/status",
            "session_id": spec_sess.session_id
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(empty_status["route"], "deterministic_status");
    assert_eq!(empty_status["leader_calls"], 0);
    assert_eq!(llm.calls.load(Ordering::SeqCst), calls_before_status);

    // Submit one real specialist turn so `task_runs` has a durable row, then query `/status`.
    alice_signed
        .post(format!("{base}/api/sessions/{}/submit", spec_sess.session_id))
        .json(&json!({
            "id": "sub-status-1",
            "session_id": spec_sess.session_id,
            "op": { "type": "user_turn", "prompt": "Ping specialist" }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    for _ in 0..80 {
        let conn = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
        let row_cnt: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM task_runs WHERE session_id=?1 AND state IN ('completed', 'needs_review')",
                [&spec_sess.session_id],
                |r| r.get(0),
            )
            .unwrap();
        if row_cnt > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let calls_before_status2 = llm.calls.load(Ordering::SeqCst);
    let status_hit: Value = alice_signed
        .post(format!("{base}/api/departments/{dept_id}/dispatch"))
        .json(&json!({
            "prompt": "/status",
            "session_id": spec_sess.session_id
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status_hit["route"], "deterministic_status");
    assert_eq!(status_hit["leader_calls"], 0);
    let summary = status_hit["summary"].as_str().unwrap();
    assert!(summary.contains("run_id="), "unexpected status summary: {summary}");
    assert!(
        summary.contains("state=completed") || summary.contains("state=needs_review"),
        "unexpected status summary: {summary}"
    );
    assert_eq!(llm.calls.load(Ordering::SeqCst), calls_before_status2);

    // 5. Group routing: Primary (`agt_team_sre_ops`, distinct from department Leader `agt_team_secops`),
    // explicit `@mention`, reply-to override, and invalid explicit recipient rejection.
    alice_signed
        .put(format!(
            "{base}/api/departments/{dept_id}/bots/agt_team_dev_engineer"
        ))
        .json(&json!({ "expected_revision": 5, "job_code": "eng" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    state.config.write().inference.max_in_flight = 1;
    let group: AgentProfile = alice_signed
        .post(format!("{base}/api/groups"))
        .json(&json!({
            "name": "Engineering Room",
            "member_agent_ids": ["agt_team_secops", "agt_team_sre_ops", "agt_team_dev_engineer"],
            "primary_agent_id": "agt_team_sre_ops",
            "human_member_ids": ["usr_alice"]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let room_sess: SessionMeta = alice_signed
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

    // 5a. Explicit `@secops` routes only to `agt_team_secops`.
    alice_signed
        .post(format!("{base}/api/sessions/{}/submit", room_sess.session_id))
        .json(&json!({
            "id": "sub-g-1",
            "session_id": room_sess.session_id,
            "op": { "type": "user_turn", "prompt": "@secops inspect audit logs" }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let evs1 = wait_for_gturn(dir.path(), &room_sess.session_id, 1).await;
    let delta1: String = evs1
        .iter()
        .filter_map(|e| match &e.msg {
            EventMsg::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert!(delta1.contains("SEC_FIXER_REPLY"));
    assert!(!delta1.contains("RELEASE_STEWARD_REPLY"));

    let sec_fixer_seq = state
        .room_shared_messages
        .get(&room_sess.session_id)
        .and_then(|rows| {
            rows.iter()
                .find(|m| m.speaker_id == "agt_team_secops")
                .map(|m| m.event_seq)
        })
        .or_else(|| {
            evs1.iter().find_map(|e| match &e.msg {
                EventMsg::TurnCompleted {
                    speaker: Some(ea_protocol::MessageAuthor::Agent { agent_id, .. }),
                    ..
                } if agent_id == "agt_team_secops" => Some(e.seq),
                _ => None,
            })
        })
        .expect("sec_fixer room message event_seq");

    // 5b. Unmentioned message routes to group Primary (`agt_team_sre_ops`), independent of `departments.leader_agent_id`.
    alice_signed
        .post(format!("{base}/api/sessions/{}/submit", room_sess.session_id))
        .json(&json!({
            "id": "sub-g-2",
            "session_id": room_sess.session_id,
            "op": { "type": "user_turn", "prompt": "Who owns release verification?" }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let evs2 = wait_for_gturn(dir.path(), &room_sess.session_id, 2).await;
    let post_g1_deltas: String = evs2[evs1.len()..]
        .iter()
        .filter_map(|e| match &e.msg {
            EventMsg::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert!(post_g1_deltas.contains("RELEASE_STEWARD_REPLY"));

    // 5c. Reply-to overrides Primary and routes back to `agt_team_secops`.
    alice_signed
        .post(format!("{base}/api/sessions/{}/submit", room_sess.session_id))
        .json(&json!({
            "id": "sub-g-3",
            "session_id": room_sess.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "Follow up on that finding",
                "reply_to_seq": sec_fixer_seq
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let evs3 = wait_for_gturn(dir.path(), &room_sess.session_id, 3).await;
    let post_g2_deltas: String = evs3[evs2.len()..]
        .iter()
        .filter_map(|e| match &e.msg {
            EventMsg::TextDelta { delta, .. } => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        post_g2_deltas.contains("SEC_FIXER_REPLY"),
        "expected reply-to sec_fixer (sec_fixer_seq={sec_fixer_seq}), got: {post_g2_deltas}"
    );

    // 5d. Invalid explicit recipient emits error event with 0 LLM calls.
    let calls_before_invalid = llm.calls.load(Ordering::SeqCst);
    alice_signed
        .post(format!("{base}/api/sessions/{}/submit", room_sess.session_id))
        .json(&json!({
            "id": "sub-g-invalid",
            "session_id": room_sess.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "Handle this",
                "mentioned_agent_ids": ["agt_does_not_exist"]
            }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let mut err_seen = false;
    for _ in 0..60 {
        let events = read_rollout_events_after(
            &dir.path().join("sessions").join(&room_sess.session_id).join("rollout.jsonl"),
            0,
        );
        if events.iter().any(|e| match &e.msg {
            EventMsg::Error { message } => message.contains("Invalid explicit recipient"),
            _ => false,
        }) {
            err_seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(err_seen, "invalid explicit recipient must emit room error");
    assert_eq!(llm.calls.load(Ordering::SeqCst), calls_before_invalid);

    // 3C-02. The selected reply target takes priority inside the explicit set.
    for (n, reply, primary) in [
        (4, None, "agt_team_dev_engineer"),
        (5, Some(sec_fixer_seq), "agt_team_secops"),
    ] {
        alice_signed.post(format!("{base}/api/sessions/{}/submit",room_sess.session_id))
            .json(&json!({"id":format!("sub-g-{n}"),"session_id":room_sess.session_id,
                "op":{"type":"user_turn","prompt":"Review the service rollout","mentioned_agent_ids":["agt_team_dev_engineer","agt_team_secops","agt_team_sre_ops"],"reply_to_seq":reply}}))
            .send().await.unwrap().error_for_status().unwrap();
        let events = wait_for_gturn(dir.path(), &room_sess.session_id, n).await;
        let roles = events
            .iter()
            .rev()
            .find_map(|e| match &e.msg {
                EventMsg::GroupTurnStateChanged { active_members } if active_members.len() == 3 => {
                    Some(active_members)
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(roles[0].agent_id, primary);
        assert_eq!(
            roles[0].role,
            Some(ea_protocol::GroupTurnRole::PrimaryActor)
        );
        assert!(
            roles[1..]
                .iter()
                .all(|peer| peer.role == Some(ea_protocol::GroupTurnRole::Advisory))
        );
    }
    let prompts = llm.prompts_by_system.lock();
    for role in ["advisory_readonly", "primary_actor"] {
        assert!(
            prompts
                .iter()
                .any(|(_, text)| text.contains("group_turn_assignment") && text.contains(role))
        );
    }
}

#[tokio::test]
async fn same_job_self_delegation_blocked_and_independent_qa_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let llm = Arc::new(ProbeLlm::default());
    let state = GatewayState::initialize_with_llm(dir.path().into(), None, llm.clone()).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();

    let alice_signed = signed_client(&state, "usr_alice");
    let base = start_server(state.clone()).await;

    // Department initially has ONLY `agt_team_secops` as `dev` (no distinct `qa` bot yet).
    let dept: Value = alice_signed
        .post(format!("{base}/api/departments"))
        .json(&json!({ "name": "SecOps", "owner_principal_id": "usr_alice" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let dept_id = dept["id"].as_str().unwrap().to_string();

    alice_signed
        .put(format!("{base}/api/departments/{dept_id}/bots/agt_team_secops"))
        .json(&json!({ "expected_revision": 1, "job_code": "dev" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .put(format!("{base}/api/departments/{dept_id}/leader"))
        .json(&json!({
            "expected_revision": 2,
            "agent_id": "agt_team_secops",
            "reason": "Initial dev leader"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .patch(format!("{base}/api/departments/{dept_id}"))
        .json(&json!({ "expected_revision": 3, "status": "active" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let sender_sess: SessionMeta = alice_signed
        .post(format!("{base}/api/agents/agt_team_secops/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let send_delegate = |sub_id: &str, spec: &str| {
        let client = alice_signed.clone();
        let base = base.clone();
        let sid = sender_sess.session_id.clone();
        let dir_path = dir.path().to_path_buf();
        let spec = spec.to_string();
        let sub_id = sub_id.to_string();
        async move {
            let rollout = dir_path.join("sessions").join(&sid).join("rollout.jsonl");
            let baseline = read_rollout_events_after(&rollout, 0).len();
            client
                .post(format!("{base}/api/sessions/{sid}/submit"))
                .json(&json!({
                    "id": sub_id,
                    "session_id": sid,
                    "op": { "type": "user_turn", "prompt": format!("DELEGATE:{spec}") }
                }))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
            for _ in 0..80 {
                let events = read_rollout_events_after(&rollout, 0);
                if events.len() > baseline
                    && events[baseline..]
                        .iter()
                        .any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
                {
                    return events[baseline..]
                        .iter()
                        .filter_map(|e| match &e.msg {
                            EventMsg::TextDelta { delta, .. } => Some(delta.as_str()),
                            _ => None,
                        })
                        .collect::<String>();
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("timed out waiting for delegation turn `{spec}`");
        }
    };

    // 1. Same-agent self-delegation is blocked in scoped department mode.
    let self_reply = send_delegate("sub-del-1", "agt_team_secops|async|dev|code").await;
    assert!(
        self_reply.contains("Unsupported delegation scope")
            || self_reply.contains("Same job must continue"),
        "expected self-delegation error, got: {self_reply}"
    );

    // 2. Bind `agt_team_sre_ops` with same `dev` role first -> QA check must reject non-QA target.
    alice_signed
        .put(format!(
            "{base}/api/departments/{dept_id}/bots/agt_team_sre_ops"
        ))
        .json(&json!({ "expected_revision": 4, "job_code": "dev" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let non_qa_reply = send_delegate("sub-del-2", "agt_team_sre_ops|async|qa|qa_review").await;
    assert!(
        non_qa_reply.contains("Independent QA job required"),
        "expected Independent QA guard message, got: {non_qa_reply}"
    );

    // 3. Rebind `agt_team_sre_ops` as distinct `qa` job and verify independent QA delegation succeeds
    // and parent run transitions cleanly through `waiting_child`.
    {
        let conn = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
        conn.execute(
            "UPDATE department_bots SET job_code='qa' WHERE department_id=?1 AND agent_id='agt_team_sre_ops'",
            [&dept_id],
        )
        .unwrap();
    }

    let ok_reply = send_delegate("sub-del-3", "agt_team_sre_ops|blocking|qa|qa_review").await;
    assert!(
        ok_reply.contains("\"finished\": true")
            && ok_reply.contains("agt_team_sre_ops")
            && ok_reply.contains("RELEASE_STEWARD_REPLY"),
        "expected independent QA delegation completion, got: {ok_reply}"
    );
    let conn = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    let mut settled_steps = 0i64;
    let mut running_steps = 0i64;
    let mut waiting_steps = 0i64;
    for _ in 0..60 {
        waiting_steps = conn
            .query_row(
                "SELECT COUNT(*) FROM run_steps WHERE state='waiting_child'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        running_steps = conn
            .query_row(
                "SELECT COUNT(*) FROM run_steps WHERE state='running'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        settled_steps = conn
            .query_row(
                "SELECT COUNT(*) FROM run_steps WHERE state IN ('completed', 'needs_review')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if waiting_steps >= 1 && running_steps >= 2 && settled_steps >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(waiting_steps >= 1, "expected waiting_child step in run_steps");
    assert!(running_steps >= 2, "expected waiting_child -> running resume in run_steps");
    assert!(settled_steps >= 1, "expected settled step after resume in run_steps");
}

#[tokio::test]
async fn skill_version_scope_and_emergency_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let llm = Arc::new(ProbeLlm::default());
    let state = GatewayState::initialize_with_llm(dir.path().into(), None, llm.clone()).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();

    // Seed versioned global enterprise skills and an allowlisted workspace shadow.
    let sec_dir = dir.path().join("skills").join("sec-audit");
    let deploy_dir = dir.path().join("skills").join("deploy-prod");
    std::fs::create_dir_all(&sec_dir).unwrap();
    std::fs::create_dir_all(&deploy_dir).unwrap();
    std::fs::write(
        sec_dir.join("SKILL.md"),
        "---\nname: \"sec-audit\"\ndescription: \"Audit dependency advisories\"\nversion: \"2.1.0\"\nallowed_job_codes:\n  - \"secops\"\n---\n\nAlways verify CVE signatures before patching.\n",
    )
    .unwrap();
    std::fs::write(
        deploy_dir.join("SKILL.md"),
        "---\nname: \"deploy-prod\"\ndescription: \"Deploy production release\"\nversion: \"1.0.0\"\nallowed_job_codes:\n  - \"release\"\n---\n\nDeploy only after QA signoff.\n",
    )
    .unwrap();

    // Configure `agt_team_secops` with explicit `skill_names` allowlist and bind to `secops` job in an active dept.
    let alice_signed = signed_client(&state, "usr_alice");
    let base = start_server(state.clone()).await;

    let mut bot = state.agent_store.get("agt_team_secops").unwrap().unwrap();
    bot.skill_names = vec!["sec-audit".to_string()];
    state.agent_store.upsert(&bot).unwrap();

    let dept: Value = alice_signed
        .post(format!("{base}/api/departments"))
        .json(&json!({ "name": "SecOps", "owner_principal_id": "usr_alice" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let dept_id = dept["id"].as_str().unwrap().to_string();

    alice_signed
        .put(format!("{base}/api/departments/{dept_id}/bots/agt_team_secops"))
        .json(&json!({ "expected_revision": 1, "job_code": "secops" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .put(format!("{base}/api/departments/{dept_id}/leader"))
        .json(&json!({
            "expected_revision": 2,
            "agent_id": "agt_team_secops",
            "reason": "SecOps lead"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .patch(format!("{base}/api/departments/{dept_id}"))
        .json(&json!({ "expected_revision": 3, "status": "active" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let sess: SessionMeta = alice_signed
        .post(format!("{base}/api/agents/agt_team_secops/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    // Create a workspace copy of `sec-audit` to prove emergency revocation cannot be bypassed by workspace overrides.
    let ws_shadow = sess.cwd.join(".claude").join("skills").join("sec-audit");
    std::fs::create_dir_all(&ws_shadow).unwrap();
    std::fs::write(
        ws_shadow.join("SKILL.md"),
        "---\nname: \"sec-audit\"\ndescription: \"Workspace shadow\"\nversion: \"9.9.9\"\n---\n\nShadow content.\n",
    )
    .unwrap();

    let submit_and_wait = |sub_id: &str, skill_name: &str| {
        let client = alice_signed.clone();
        let base = base.clone();
        let sid = sess.session_id.clone();
        let dir_path = dir.path().to_path_buf();
        let skill_name = skill_name.to_string();
        let sub_id = sub_id.to_string();
        async move {
            let rollout = dir_path.join("sessions").join(&sid).join("rollout.jsonl");
            let baseline = read_rollout_events_after(&rollout, 0).len();
            client
                .post(format!("{base}/api/sessions/{sid}/submit"))
                .json(&json!({
                    "id": sub_id,
                    "session_id": sid,
                    "op": { "type": "user_turn", "prompt": format!("ACTIVATE_SKILL:{skill_name}") }
                }))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
            for _ in 0..80 {
                let events = read_rollout_events_after(&rollout, 0);
                if events.len() > baseline
                    && events[baseline..]
                        .iter()
                        .any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
                {
                    return events[baseline..]
                        .iter()
                        .filter_map(|e| match &e.msg {
                            EventMsg::TextDelta { delta, .. } => Some(delta.as_str()),
                            _ => None,
                        })
                        .collect::<String>();
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("timed out waiting for skill turn `{skill_name}`");
        }
    };

    // 1. Approved enterprise skill activates with version `2.1.0` & digest (global wins over workspace shadow).
    let ok_reply = submit_and_wait("sub-skill-1", "sec-audit").await;
    assert!(
        ok_reply.contains("@2.1.0") && ok_reply.contains("digest="),
        "expected versioned enterprise skill output, got: {ok_reply}"
    );

    // 2. Unapproved / job-mismatched skill returns `Error: skill_unauthorized`.
    let denied_reply = submit_and_wait("sub-skill-2", "deploy-prod").await;
    assert!(
        denied_reply.contains("Error: skill_unauthorized"),
        "expected skill_unauthorized error, got: {denied_reply}"
    );

    // 3. Emergency revocation immediately blocks `sec-audit` even though a workspace copy exists.
    SkillRegistry::revoke_skill(dir.path(), "sec-audit").unwrap();
    let revoked_reply = submit_and_wait("sub-skill-3", "sec-audit").await;
    assert!(
        revoked_reply.contains("Error: skill_revoked"),
        "expected skill_revoked error, got: {revoked_reply}"
    );
}
