//! Stage A Integration Tests: Enterprise startup prerequisites, proactive follow-up
//! lifecycle & QA child execution, outbox consumer deduplication, unified draining,
//! department-scoped Ops overview, and department connector test / delegation RBAC.

use std::sync::Arc;
use std::time::Duration;

use ea_gateway::{GatewayState, build_router};
use ea_mcp::store::McpStore;
use ea_protocol::{AgentMode, McpServerRecord, McpTransportSpec, ProviderConfig, RoutineTrigger, now_ms};
use ea_scheduler::RoutineExecutor;
use reqwest::{Client, StatusCode};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

fn signed_client(state: &GatewayState, principal_id: &str, gateway_token: Option<&str>) -> Client {
    let auth = state
        .agent_store
        .create_auth_session(principal_id, false, "session_token")
        .unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-ea-session-token", auth.session_token.parse().unwrap());
    if let Some(tok) = gateway_token {
        headers.insert(
            "authorization",
            format!("Bearer {tok}").parse().unwrap(),
        );
    }
    Client::builder().no_proxy().default_headers(headers).build().unwrap()
}

async fn start_server(state: Arc<GatewayState>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
    format!("http://{addr}")
}

async fn seed_active_dept(
    sys_client: &Client,
    base: &str,
    name: &str,
    owner_principal_id: &str,
    leader_agent_id: &str,
    extra_bot_id: Option<&str>,
    member_id: &str,
) -> String {
    let dept: Value = sys_client
        .post(format!("{base}/api/departments"))
        .json(&json!({ "name": name, "owner_principal_id": owner_principal_id }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let dept_id = dept["id"].as_str().unwrap().to_string();
    let mut rev = 1;

    sys_client
        .put(format!("{base}/api/departments/{dept_id}/bots/{leader_agent_id}"))
        .json(&json!({ "expected_revision": rev, "job_code": "dev" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    rev += 1;

    if let Some(bot_id) = extra_bot_id {
        sys_client
            .put(format!("{base}/api/departments/{dept_id}/bots/{bot_id}"))
            .json(&json!({ "expected_revision": rev, "job_code": "qa" }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        rev += 1;
    }

    sys_client
        .put(format!("{base}/api/departments/{dept_id}/leader"))
        .json(&json!({
            "expected_revision": rev,
            "agent_id": leader_agent_id,
            "reason": "Stage A test leader"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    rev += 1;

    sys_client
        .patch(format!("{base}/api/departments/{dept_id}"))
        .json(&json!({ "expected_revision": rev, "status": "active" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    rev += 1;

    if member_id != owner_principal_id {
        sys_client
            .put(format!("{base}/api/departments/{dept_id}/members/{member_id}"))
            .json(&json!({
                "expected_revision": rev,
                "role": "member",
                "active": true,
                "is_primary": true
            }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }

    dept_id
}

#[tokio::test]
async fn enterprise_mode_startup_requires_token_and_reports_readiness() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        include_str!("../../../deploy/enterprise.example.toml"),
    )
    .unwrap();

    // Missing authorization token is rejected without weakening policy.
    let err = GatewayState::initialize(dir.path().to_path_buf(), None)
        .err()
        .expect("enterprise without token must fail")
        .to_string();
    assert!(
        err.to_lowercase().contains("authorization"),
        "expected authorization requirement, got: {err}"
    );

    // With bearer token + strict_ask + macOS sandbox + local/mock provider, enterprise starts cleanly.
    let state = GatewayState::initialize(dir.path().to_path_buf(), Some("stage-a-token".into()))
        .expect("enterprise with auth token should boot cleanly");
    let base = start_server(state.clone()).await;
    let alice = signed_client(&state, "usr_alice", Some("stage-a-token"));

    let readiness: Value = alice
        .get(format!("{base}/api/readiness"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(readiness["ready"], true);
    assert_eq!(readiness["deployment_mode"], "enterprise");
    assert_eq!(readiness["enterprise_prerequisites_ok"], true);
}

#[tokio::test]
async fn proactive_prefs_filter_cold_session_qa_child_run_and_draining() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let base = start_server(state.clone()).await;
    let alice = signed_client(&state, "usr_alice", None);
    let bob = signed_client(&state, "usr_bob", None);

    let dept_id = seed_active_dept(
        &alice,
        &base,
        "Platform",
        "usr_alice",
        "agt_team_sec_fixer",
        Some("agt_team_release_steward"),
        "usr_bob",
    )
    .await;

    // 1. Proactive preferences round-trip for Bob.
    let default_prefs: Value = bob
        .get(format!("{base}/api/proactive-messages/preferences"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(default_prefs["timezone"], "UTC");

    let updated_prefs: Value = bob
        .put(format!("{base}/api/proactive-messages/preferences"))
        .json(&json!({
            "timezone": "Asia/Shanghai",
            "quiet_start_hour": 22,
            "quiet_end_hour": 8,
            "cooldown_secs": 120
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(updated_prefs["timezone"], "Asia/Shanghai");
    assert_eq!(updated_prefs["cooldown_secs"], 120);

    // 2. Dispatch proactive message with two items while Bob has zero active sessions.
    assert!(
        state
            .sessions
            .iter()
            .all(|s| s.value().meta.lock().caller_id.as_deref() != Some("usr_bob"))
    );
    let dispatched: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/proactive-messages"))
        .json(&json!({
            "event_key": "stage_a_evt_1",
            "recipient_rule": { "kind": "submitter", "principal_id": "usr_bob" },
            "reply_required": true,
            "title": "Release readiness triage",
            "body": "Two items need review",
            "items": [
                { "item_key": "item_a", "project_id": "proj_alpha", "expected_revision": 1 },
                { "item_key": "item_b", "project_id": "proj_beta", "expected_revision": 1 }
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
    let msg_id = dispatched["message_id"].as_str().unwrap().to_string();

    // Verify proactive_channel_deliveries transitioned pending -> delivered with target_record_id.
    let conn = Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    let (chat_state, target_id): (String, Option<String>) = conn
        .query_row(
            "SELECT state, target_record_id FROM proactive_channel_deliveries WHERE event_key=?1 AND recipient_id='usr_bob' AND channel='chat'",
            ["stage_a_evt_1"],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(chat_state, "delivered");
    assert!(target_id.as_deref().is_some_and(|s| !s.is_empty()));

    // 3. Query filtering by reply_state & department_id.
    let pending_list: Vec<Value> = bob
        .get(format!(
            "{base}/api/proactive-messages?reply_state=pending&department_id={dept_id}"
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pending_list.len(), 1);
    assert_eq!(pending_list[0]["message_id"], msg_id);

    let handled_empty: Vec<Value> = bob
        .get(format!("{base}/api/proactive-messages?reply_state=handled"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(handled_empty.is_empty());

    // 4. Cold-session removal before responding: ensure response still spawns real restricted QA run.
    let cold_sid = dispatched["target_session_id"].as_str().unwrap().to_string();
    state.sessions.remove(&cold_sid);

    let resp: Value = bob
        .post(format!("{base}/api/proactive-messages/{msg_id}/responses"))
        .json(&json!({
            "response_key": "stage_a_qa_resp",
            "reply_text": "Verify item_a and defer item_b",
            "expected_revision": 1,
            "item_actions": [
                { "item_key": "item_a", "action": "qa" },
                { "item_key": "item_b", "action": "defer", "deferred_until_ms": now_ms() + 86_400_000 }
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
    assert_eq!(resp["status"], "handled");
    assert_eq!(resp["executed"], true);
    let results = resp["item_results"].as_array().unwrap();
    let qa_res = results
        .iter()
        .find(|r| r["item_key"] == "item_a")
        .expect("qa item result");
    let qa_sid = qa_res["qa_session_id"].as_str().unwrap();
    assert!(qa_sid.starts_with("qa_"));
    assert!(qa_res["qa_run_id"].as_str().is_some_and(|s| !s.is_empty()));

    // Wait briefly for the real QA team_bot queue task to finish or be recorded in session store.
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(state.session_store.get(qa_sid).unwrap().is_some());

    // 5. Draining blocks proactive replies & scheduled routines with 503 / daemon_draining.
    alice
        .post(format!("{base}/api/admin/drain"))
        .json(&json!({ "draining": true }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let drain_proactive = bob
        .post(format!("{base}/api/proactive-messages/{msg_id}/responses"))
        .json(&json!({ "reply_text": "While draining" }))
        .send()
        .await
        .unwrap();
    assert_eq!(drain_proactive.status(), StatusCode::SERVICE_UNAVAILABLE);

    let routine = state
        .scheduler
        .create_full(
            "Stage A drain check".to_string(),
            dir.path().to_path_buf(),
            "Run diagnostics".to_string(),
            AgentMode::Execute,
            RoutineTrigger::Interval { seconds: 3600 },
            false,
            Some("agt_team_sec_fixer".to_string()),
            Some("usr_alice".to_string()),
            None,
            true,
        )
        .unwrap();
    let routine_err = RoutineExecutor::execute_routine(&*state, routine, None, "manual:drain_check")
        .await
        .err()
        .expect("execute_routine must reject while draining")
        .to_string();
    assert!(routine_err.contains("daemon_draining"), "got: {routine_err}");
}

#[tokio::test]
async fn delivery_outbox_consumer_deduplicates_root_and_quiets_child_runs() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    let base = start_server(state.clone()).await;
    let alice = signed_client(&state, "usr_alice", None);
    let dept_id = seed_active_dept(
        &alice,
        &base,
        "OutboxDept",
        "usr_alice",
        "agt_team_sec_fixer",
        None,
        "usr_alice",
    )
    .await;
    let root_meta = state
        .create_session_for_agent_with_prefix(
            Some("Root Delivery Session".into()),
            None,
            None,
            None,
            None,
            Some("agt_team_sec_fixer".into()),
            Some("usr_alice".into()),
            None,
            None,
            None,
        )
        .await
        .unwrap();

    let conn = Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    let now = now_ms();

    // Seed parent root run and child delegation run, then transition both to completed to trigger delivery_outbox.
    conn.execute(
        "INSERT INTO task_runs(run_id, root_run_id, task_id, session_id, requester_id, agent_id, department_id, project_id, source, request_key, input_digest, payload_json, state, revision, deadline, created_at_ms, updated_at_ms, result_json)
         VALUES(?1, ?1, NULL, ?2, 'usr_alice', 'agt_team_sec_fixer', ?3, NULL, 'chat', 'req_root', 'dig_1', '{}', 'running', 1, ?4, ?5, ?5, NULL)",
        params!["run_root_1", root_meta.session_id, dept_id, now + 60_000, now - 10],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_runs(run_id, root_run_id, task_id, session_id, requester_id, agent_id, department_id, project_id, source, request_key, input_digest, payload_json, state, revision, deadline, created_at_ms, updated_at_ms, result_json)
         VALUES('run_child_1', 'run_root_1', NULL, 'sess_child', 'usr_alice', 'agt_team_release_steward', ?1, NULL, 'delegation', 'req_child', 'dig_2', '{\"parent_run_id\":\"run_root_1\",\"callback_target\":\"leader\"}', 'running', 1, ?2, ?3, ?3, NULL)",
        params![dept_id, now + 60_000, now - 10],
    )
    .unwrap();

    conn.execute(
        "UPDATE task_runs SET state='completed', revision=2, updated_at_ms=?1 WHERE run_id IN ('run_root_1', 'run_child_1')",
        params![now - 1],
    )
    .unwrap();

    let first = state.drain_delivery_outbox_once().await;
    assert_eq!(first, 2, "both child (quiet archive) and root (notify) drain once");
    let second = state.drain_delivery_outbox_once().await;
    assert_eq!(second, 0, "idempotent outbox must not emit duplicate notifications");

    let inbox = state.notifications.list_for_principal("usr_alice", false, 50).unwrap();
    let root_notifs: Vec<_> = inbox
        .iter()
        .filter(|n| n.run_id.as_deref() == Some("run_root_1"))
        .collect();
    let child_notifs: Vec<_> = inbox
        .iter()
        .filter(|n| n.run_id.as_deref() == Some("run_child_1"))
        .collect();
    assert_eq!(root_notifs.len(), 1);
    assert_eq!(root_notifs[0].kind, "task_terminal");
    assert_eq!(child_notifs.len(), 0, "child callback run must stay quiet");
}

#[tokio::test]
async fn ops_overview_scopes_by_department_and_reports_exact_per_dept_counters() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    let base = start_server(state.clone()).await;
    let alice = signed_client(&state, "usr_alice", None);
    let bob = signed_client(&state, "usr_bob", None);

    let dept_a = seed_active_dept(
        &alice,
        &base,
        "AlphaDept",
        "usr_bob",
        "agt_team_sec_fixer",
        None,
        "usr_bob",
    )
    .await;
    let dept_b = seed_active_dept(
        &alice,
        &base,
        "BetaDept",
        "usr_alice",
        "agt_team_release_steward",
        None,
        "usr_alice",
    )
    .await;

    let conn = Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    let now = now_ms();
    // DeptA: 1 queued, 1 waiting_approval (+ 1 pending approval_request), 1 completed
    conn.execute(
        "INSERT INTO task_runs(run_id, root_run_id, task_id, session_id, requester_id, agent_id, department_id, project_id, source, request_key, input_digest, payload_json, state, revision, deadline, created_at_ms, updated_at_ms, result_json)
         VALUES('ra_q', 'ra_q', NULL, 's_a1', 'usr_bob', 'agt_team_sec_fixer', ?1, NULL, 'chat', 'ka1', 'd', '{}', 'queued', 1, ?2, ?3, ?3, NULL),
               ('ra_wa', 'ra_wa', NULL, 's_a2', 'usr_bob', 'agt_team_sec_fixer', ?1, NULL, 'chat', 'ka2', 'd', '{}', 'waiting_approval', 1, ?2, ?3, ?3, NULL),
               ('ra_done', 'ra_done', NULL, 's_a3', 'usr_bob', 'agt_team_sec_fixer', ?1, NULL, 'chat', 'ka3', 'd', '{}', 'completed', 1, ?2, ?3, ?3, NULL)",
        params![dept_a, now + 60_000, now - 1000],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO approval_requests(approval_id, run_id, lease_epoch, action_digest, scope_digest, deadline, status)
         VALUES('apr_a1', 'ra_wa', 1, 'ad', 'sd', ?1, 'pending')",
        params![now + 60_000],
    )
    .unwrap();

    // DeptB: 2 waiting_child, 1 failed
    conn.execute(
        "INSERT INTO task_runs(run_id, root_run_id, task_id, session_id, requester_id, agent_id, department_id, project_id, source, request_key, input_digest, payload_json, state, revision, deadline, created_at_ms, updated_at_ms, result_json)
         VALUES('rb_wc1', 'rb_wc1', NULL, 's_b1', 'usr_alice', 'agt_team_release_steward', ?1, NULL, 'chat', 'kb1', 'd', '{}', 'waiting_child', 1, ?2, ?3, ?3, NULL),
               ('rb_wc2', 'rb_wc2', NULL, 's_b2', 'usr_alice', 'agt_team_release_steward', ?1, NULL, 'chat', 'kb2', 'd', '{}', 'waiting_child', 1, ?2, ?3, ?3, NULL),
               ('rb_fail', 'rb_fail', NULL, 's_b3', 'usr_alice', 'agt_team_release_steward', ?1, NULL, 'chat', 'kb3', 'd', '{}', 'failed', 1, ?2, ?3, ?3, NULL)",
        params![dept_b, now + 60_000, now - 500],
    )
    .unwrap();

    // Bob (AlphaDept admin) sees ONLY AlphaDept and scoped queue_summary + restricted storage.
    let bob_ops: Value = bob
        .get(format!("{base}/api/admin/ops/overview"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_depts = bob_ops["departments"].as_array().unwrap();
    assert_eq!(bob_depts.len(), 1);
    assert_eq!(bob_depts[0]["department_id"], dept_a);
    assert_eq!(bob_depts[0]["queued_runs"], 1);
    assert_eq!(bob_depts[0]["waiting_approval_runs"], 1);
    assert_eq!(bob_depts[0]["waiting_child_runs"], 0);
    assert_eq!(bob_depts[0]["pending_approvals"], 1);
    assert_eq!(bob_ops["queue_summary"]["queued_runs"], 1);
    assert_eq!(bob_ops["queue_summary"]["waiting_approval_runs"], 1);
    assert_eq!(bob_ops["queue_summary"]["waiting_child_runs"], 0);
    assert_eq!(bob_ops["queue_summary"]["pending_approvals"], 1);
    assert_eq!(bob_ops["storage"]["backup_status"], "restricted");
    assert_eq!(bob_ops["storage"]["db_bytes"], 0);

    // Alice (SystemAdmin) sees BOTH departments with exact isolated per-dept stats & storage.
    let alice_ops: Value = alice
        .get(format!("{base}/api/admin/ops/overview"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_depts = alice_ops["departments"].as_array().unwrap();
    assert_eq!(alice_depts.len(), 2);
    let beta_stat = alice_depts
        .iter()
        .find(|d| d["department_id"] == dept_b)
        .unwrap();
    assert_eq!(beta_stat["waiting_child_runs"], 2);
    assert_eq!(beta_stat["failed_runs"], 1);
    assert_eq!(beta_stat["queued_runs"], 0);
    assert_eq!(alice_ops["queue_summary"]["queued_runs"], 1);
    assert_eq!(alice_ops["queue_summary"]["waiting_child_runs"], 2);
    assert_eq!(alice_ops["draining"], false);
    assert!(alice_ops["storage"]["db_bytes"].as_u64().unwrap() > 0);
}

#[tokio::test]
async fn connector_test_and_delegations_enforce_rbac_and_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    let base = start_server(state.clone()).await;
    let alice = signed_client(&state, "usr_alice", None);
    let carol = signed_client(&state, "usr_carol", None);

    let dept_id = seed_active_dept(
        &alice,
        &base,
        "ConnectorsDept",
        "usr_alice",
        "agt_team_sec_fixer",
        None,
        "usr_bob",
    )
    .await;

    McpStore::open(&dir.path().join("enterprise_agent.db"))
        .unwrap()
        .save(&McpServerRecord {
            id: "dept_srv_github".into(),
            owner_agent_id: None,
            owner_department_id: Some(dept_id.clone()),
            preset_id: Some("github".into()),
            account_identity: Some("dept-bot-acct".into()),
            name: "Dept GitHub".into(),
            enabled: true,
            spec: McpTransportSpec::Http {
                url: "https://api.github.invalid/mcp".into(),
                headers: Default::default(),
            },
            created_at_ms: now_ms(),
        })
        .unwrap();

    let id_resp: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/identities"))
        .json(&json!({
            "provider": "github",
            "external_ref": "dept-bot-acct",
            "display_label": "Platform GitHub Bot",
            "default_mailbox": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let identity_id = id_resp["identity_id"].as_str().unwrap();

    let conn_resp: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/connectors"))
        .json(&json!({
            "identity_id": identity_id,
            "mcp_server_id": "dept_srv_github",
            "ceiling": [
                { "action": "issues_list", "resource": "org_repo", "may_write": false }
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
    let connector_id = conn_resp["connector_id"].as_str().unwrap();

    // Verify enriched connector list + test endpoint.
    let tested: Value = alice
        .post(format!(
            "{base}/api/departments/{dept_id}/connectors/{connector_id}/test"
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tested["ok"], true);
    assert_eq!(tested["ceiling_count"], 1);
    assert_eq!(tested["mcp_server_id"], "dept_srv_github");

    // Non-member Carol is forbidden from testing connectors or managing delegations.
    assert_eq!(
        carol
            .post(format!(
                "{base}/api/departments/{dept_id}/connectors/{connector_id}/test"
            ))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // Grant -> Delegation CRUD lifecycle.
    let grant: Value = alice
        .post(format!(
            "{base}/api/departments/{dept_id}/connectors/{connector_id}/grants"
        ))
        .json(&json!({
            "agent_id": "agt_team_sec_fixer",
            "action": "issues_list",
            "resource": "org_repo",
            "leader_only": true,
            "expires_at_ms": now_ms() + 600_000
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let grant_id = grant["grant_id"].as_str().unwrap();

    let delg: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/delegations"))
        .json(&json!({
            "grant_id": grant_id,
            "principal_id": "usr_bob",
            "task_id": "routine_triage_1",
            "trigger_source": "routine",
            "expires_at_ms": now_ms() + 300_000
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let delegation_id = delg["delegation_id"].as_str().unwrap();

    let list_before: Vec<Value> = alice
        .get(format!("{base}/api/departments/{dept_id}/delegations"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list_before.len(), 1);
    assert_eq!(list_before[0]["status"], "active");

    let rev = alice
        .delete(format!(
            "{base}/api/departments/{dept_id}/delegations/{delegation_id}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(rev.status(), StatusCode::NO_CONTENT);

    let list_after: Vec<Value> = alice
        .get(format!("{base}/api/departments/{dept_id}/delegations"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list_after[0]["status"], "revoked");
}

#[test]
fn validate_enterprise_runtime_enforces_sandbox_capability_fail_closed() {
    for rejected in [
        "unavailable",
        "windows-mxc-unavailable",
        "windows-powershell-unavailable",
        "none",
        "unrestricted",
        "",
    ] {
        assert!(
            !ea_sandbox::SandboxCapability::from_status(rejected).is_enforced(),
            "expected `{rejected}` to be rejected"
        );
    }
    assert!(ea_sandbox::SandboxCapability::from_status("macos-seatbelt").is_enforced());
    assert!(ea_sandbox::SandboxCapability::from_status("windows-mxc-processcontainer").is_enforced());
    assert!(ea_sandbox::SandboxCapability::from_status("windows-restricted").is_enforced());

    let dir = tempfile::tempdir().unwrap();
    let mut ent_cfg = ea_protocol::DaemonConfig::default();
    ent_cfg.enterprise.mode = ea_protocol::DeploymentMode::Enterprise;
    std::fs::write(
        dir.path().join("config.toml"),
        toml::to_string_pretty(&ent_cfg).unwrap(),
    )
    .unwrap();
    let err = GatewayState::initialize(dir.path().to_path_buf(), None).err();
    assert!(
        err.is_some(),
        "enterprise initialization without auth token must fail closed"
    );
}
