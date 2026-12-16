//! Stage F (§9) Integration Tests:
//! Department workflow list/run/cancel/resume, routine-to-workflow binding,
//! maintenance items, Leader dispatch triage, department knowledge approval & revocation,
//! enriched Ops overview telemetry (`failure_breakdown`, `bot_collab_health`, `shared_blobs_bytes`),
//! and consistent SQLite + `shared_blobs/` cold backup & restore recovery.

use std::sync::Arc;

use axum::{Router, routing::post};
use ea_core::bot_router::{BotRouter, SharedReadRequest};
use ea_gateway::{GatewayState, build_router};
use ea_protocol::ProviderConfig;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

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

#[derive(Default)]
struct WorkflowProbe {
    first: std::sync::atomic::AtomicUsize,
    second: std::sync::atomic::AtomicUsize,
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

async fn start_noop_mock_llm(probe: Arc<WorkflowProbe>) -> String {
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |axum::Json(body): axum::Json<Value>| {
            let probe = probe.clone();
            async move {
            let messages = body["messages"].as_array().unwrap();
            let pos = messages.iter().rposition(|m| m["role"]=="user").unwrap();
            let prompt = messages[pos]["content"].as_str().unwrap_or("");
            let tool = messages[pos+1..].iter().find(|m| m["role"]=="tool");
            let delta = if prompt.contains("NO_EVIDENCE") {
                json!({"content":r#"{"require_verified_evidence":false,"pr_url":"https://invalid.example/42","verified":true}"#})
            } else if (prompt.contains("CHECK_ONE") || prompt.contains("CHECK_TWO")) && tool.is_none() {
                use std::sync::atomic::Ordering::SeqCst;
                if prompt.contains("CHECK_ONE") {
                    probe.first.fetch_add(1, SeqCst);
                } else if probe.second.fetch_add(1, SeqCst) == 0 {
                    probe.started.notify_one();
                    probe.release.notified().await;
                }
                let command = include!("common_workflow_check.inc");
                json!({"tool_calls":[{"index":0,"id":"verify","type":"function","function":{
                    "name":"run_shell","arguments":json!({"command":command}).to_string()}}]})
            } else {
                json!({"content":json!({"route":"dev","rationale":"route to dev","tool":tool.map(|m|&m["content"])}).to_string()})
            };
            let data = json!({
                "choices": [{ "delta": delta }],
                "usage": { "prompt_tokens": 20, "completion_tokens": 10, "total_tokens": 30 }
            });
            format!("data: {data}\n\ndata: [DONE]\n\n")
        }}),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/v1")
}

async fn setup_dept(sys: &Client, base: &str) -> (String, String, String) {
    let dept: Value = sys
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

    let dev_bot: Value = sys
        .post(format!("{base}/api/agents"))
        .json(&json!({
            "kind": "team_bot",
            "name": "Platform Dev",
            "handle": "plat_dev_f",
            "role": "Developer",
            "instructions": "Ship reliable code.",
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
            "name": "Platform QA",
            "handle": "plat_qa_f",
            "role": "QA Engineer",
            "instructions": "Verify builds independently.",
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
        .json(&json!({ "expected_revision": 3, "agent_id": dev_id, "reason": "Stage F setup" }))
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

    for bid in [&dev_id, &qa_id] {
        sys.post(format!("{base}/api/agents/{bid}/publish"))
            .json(&json!({ "published": true, "promote_to_team": true }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }

    (dept_id, dev_id, qa_id)
}

#[tokio::test]
async fn stage_f_workflows_list_run_cancel_resume_dispatch_and_maintenance() {
    let data = tempfile::tempdir().unwrap();
    let probe = Arc::new(WorkflowProbe::default());
    let mock_base = start_noop_mock_llm(probe.clone()).await;
    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig {
        base_url: mock_base,
        model: "stage-f-mock".into(),
        context_window: 32_768,
        max_output_tokens: 512,
        ..ProviderConfig::mac_studio_qwen_template()
    };
    let base = start_gateway(state.clone()).await;
    let sys = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let (dept_id, dev_id, _qa_id) = setup_dept(&sys, &base).await;

    // 1. Leader dispatch triage preview.
    let dispatch: Value = bob
        .post(format!("{base}/api/departments/{dept_id}/dispatch"))
        .json(&json!({ "prompt": "Audit crate dependencies for advisories" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dispatch["route"], "leader_triage");
    assert_eq!(dispatch["leader_calls"], 1);
    assert_eq!(dispatch["leader_agent_id"], dev_id);

    // 2. Register published Rhai workflow + list workflows as member.
    sys.post(format!("{base}/api/departments/{dept_id}/workflows"))
        .json(&json!({
            "definition_id": "dep_audit",
            "version": 1,
            "name": "Dependency Audit",
            "status": "published",
            "allowed_jobs": ["dev", "qa"],
            "script_body": r#"
                let meta = #{ name: "dep-audit", description: "Audit deps cleanly" };
                complete(#{ status: "ok", items: 2 });
            "#
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let defs: Vec<Value> = bob
        .get(format!("{base}/api/departments/{dept_id}/workflows"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0]["definition_id"], "dep_audit");

    // 3. Execute workflow run -> verify listed for member -> cancel a live run -> resume!
    let run1: Value = bob
        .post(format!("{base}/api/departments/{dept_id}/workflows/dep_audit/runs"))
        .json(&json!({ "args": { "crate": "reqwest" } }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let run1_id = run1["workflow_run_id"].as_str().unwrap().to_string();
    assert_eq!(run1["state"], "completed");

    let bob_runs: Vec<Value> = bob
        .get(format!("{base}/api/departments/{dept_id}/workflow-runs"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(bob_runs.iter().any(|r| r["workflow_run_id"] == run1_id));

    // Completed run cannot be resumed -> 409 Conflict; cancelled run CAN be resumed!
    let bad_resume = bob
        .post(format!("{base}/api/workflow-runs/{run1_id}/resume"))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_resume.status(), StatusCode::CONFLICT);

    let workflows = format!("{base}/api/departments/{dept_id}/workflows");
    for (id, script) in [
        (
            "strict",
            r#"let meta = #{ name: "strict", description: "reject fake evidence" };
            let a = agent("NO_EVIDENCE", #{agent_type:"dev"});
            complete(a.output);"#,
        ),
        (
            "recover",
            r#"let meta = #{ name: "recover", description: "resume verified checks" };
            let a = agent("CHECK_ONE", #{agent_type:"dev",label:"first"});
            let b = agent("CHECK_TWO", #{agent_type:"dev",label:"second"});
            complete(b.output);"#,
        ),
    ] {
        sys.post(&workflows).json(&json!({"definition_id":id,"name":id,"status":"published",
            "allowed_jobs":["dev"],"budget":{"require_verified_evidence":true},"script_body":script}))
            .send().await.unwrap().error_for_status().unwrap();
    }
    let denied: Value = bob
        .post(format!("{workflows}/strict/runs"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(denied["state"], "needs_review", "{denied}");
    assert_eq!(denied["steps"][0]["status"], "needs_review");
    assert_eq!(
        denied["steps"][0]["output"]["require_verified_evidence"],
        false
    );
    let run1_id = "wfr_interrupted_checks";
    let request = bob
        .post(format!("{workflows}/recover/runs"))
        .json(&json!({"workflow_run_id":run1_id}));
    let active = tokio::spawn(async move {
        request
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    });
    tokio::time::timeout(std::time::Duration::from_secs(15), probe.started.notified())
        .await
        .unwrap();
    let cancel_resp = bob
        .post(format!("{base}/api/workflow-runs/{run1_id}/cancel"))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel_resp.status(), StatusCode::NO_CONTENT);

    probe.release.notify_one();
    let parent = active.await.unwrap();
    assert_eq!(parent["state"], "cancelled", "{parent}");
    assert_eq!(parent["steps"][0]["status"], "completed", "{parent}");
    let resumed: Value = bob
        .post(format!("{base}/api/workflow-runs/{run1_id}/resume"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resumed["state"], "completed", "{resumed}");
    assert_eq!(resumed["parent_workflow_run_id"], run1_id);
    assert_eq!(
        resumed["steps"][0]["child_run_id"],
        parent["steps"][0]["child_run_id"]
    );
    assert_eq!(probe.first.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(probe.second.load(std::sync::atomic::Ordering::SeqCst), 2);
    let runs = state.workflows.list_workflow_runs(&dept_id, Some("usr_bob")).unwrap();
    let listed = runs.iter().find(|run| run["workflow_run_id"] == resumed["workflow_run_id"]).unwrap();
    assert_eq!(listed["parent_workflow_run_id"], run1_id);
    assert!(listed["tokens_used"].as_i64().unwrap() > 0);
    assert_ne!(resumed["workflow_run_id"], run1_id);

    // 4. Bind an approved routine to this workflow + read maintenance items.
    let routine: Value = sys
        .post(format!("{base}/api/routines"))
        .json(&json!({
            "name": "Nightly Audit",
            "cwd": data.path().to_string_lossy().to_string(),
            "prompt": "Run nightly dependency audit workflow.",
            "agent_id": dev_id,
            "trigger": { "kind": "interval", "seconds": 3600 }
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let routine_id = routine["id"].as_str().unwrap();

    let binding: Value = sys
        .post(format!("{base}/api/routines/{routine_id}/bind-workflow"))
        .json(&json!({
            "department_id": dept_id,
            "definition_id": "dep_audit",
            "definition_version": 1,
            "agent_id": dev_id
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(binding["definition_id"], "dep_audit");

    let items: Vec<Value> = sys
        .get(format!("{base}/api/departments/{dept_id}/maintenance-items"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(items.is_empty());
}

#[tokio::test]
async fn stage_f_department_knowledge_propose_review_search_and_revoke() {
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    let base = start_gateway(state.clone()).await;
    let sys = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let (_dept_id, dev_id, _qa_id) = setup_dept(&sys, &base).await;

    // Create sessions owned by usr_bob and usr_alice for the department dev bot.
    let bob_sess: Value = bob
        .post(format!("{base}/api/sessions"))
        .json(&json!({ "title": "Bob Dev", "agent_id": dev_id }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_sid = bob_sess["session_id"].as_str().unwrap();

    let alice_sess: Value = sys
        .post(format!("{base}/api/sessions"))
        .json(&json!({ "title": "Alice Admin Review", "agent_id": dev_id }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_sid = alice_sess["session_id"].as_str().unwrap();

    // 1. Bob proposes knowledge -> NOT yet searchable, visible in admin pending reviews.
    let prop: Value = bob
        .post(format!("{base}/api/sessions/{bob_sid}/knowledge"))
        .json(&json!({
            "topic": "Seatbelt Git Author Standard",
            "content": "Always isolate GIT_CONFIG_GLOBAL during sandbox provisioning.",
            "source_ref": "docs_dev_guides_stage_d",
            "valid_until": ea_protocol::now_ms() + 86_400_000
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let entry_id = prop["entry_id"].as_str().unwrap().to_string();
    let digest = prop["digest"].as_str().unwrap().to_string();
    assert_eq!(prop["version"], 1);

    let search_before: Vec<Value> = bob
        .get(format!("{base}/api/sessions/{bob_sid}/knowledge?q=Seatbelt"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(search_before.is_empty());

    let reviews: Vec<Value> = sys
        .get(format!("{base}/api/sessions/{alice_sid}/knowledge/reviews"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reviews.len(), 1);
    assert_eq!(reviews[0]["entry_id"], entry_id);
    assert_eq!(reviews[0]["state"], "pending");

    // 2. Non-admin Bob cannot approve knowledge (403 forbidden), Alice approves -> searchable!
    let bob_approve = bob
        .put(format!("{base}/api/sessions/{bob_sid}/knowledge/{entry_id}"))
        .json(&json!({ "action": "publish", "digest": digest }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_approve.status(), StatusCode::FORBIDDEN);

    let approve_resp = sys
        .put(format!("{base}/api/sessions/{alice_sid}/knowledge/{entry_id}"))
        .json(&json!({ "action": "publish", "digest": digest }))
        .send()
        .await
        .unwrap();
    assert_eq!(approve_resp.status(), StatusCode::NO_CONTENT);

    let search_after: Vec<Value> = bob
        .get(format!("{base}/api/sessions/{bob_sid}/knowledge?q=Seatbelt"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(search_after.len(), 1);

    // 3. Alice revokes -> immediately excluded from search!
    let revoke_resp = sys
        .put(format!("{base}/api/sessions/{alice_sid}/knowledge/{entry_id}"))
        .json(&json!({ "action": "revoke", "digest": digest }))
        .send()
        .await
        .unwrap();
    assert_eq!(revoke_resp.status(), StatusCode::NO_CONTENT);

    let search_revoked: Vec<Value> = bob
        .get(format!("{base}/api/sessions/{bob_sid}/knowledge?q=Seatbelt"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(search_revoked.is_empty());
}

#[tokio::test]
async fn stage_f_ops_overview_telemetry_scoping_and_backup_recovery() {
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    let base = start_gateway(state.clone()).await;
    let sys = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let (_dept_id, _dev_id, qa_id) = setup_dept(&sys, &base).await;

    // Publish shared artifact (populates shared_blobs/) and start a bot conversation.
    let pub_art: Value = bob
        .post(format!("{base}/api/shared-artifacts/publish"))
        .json(&json!({
            "logical_path": "shared/STAGE-F/checklist.md",
            "content": "Stage F cold backup verification payload."
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pub_art["version"], 1);

    bob.post(format!("{base}/api/bot-conversations/_new/messages"))
        .json(&json!({
            "target": qa_id,
            "kind": "notice",
            "body": "Ops health ping"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    // Non-admin member cannot read ops overview -> 403.
    let bob_ops = bob
        .get(format!("{base}/api/admin/ops/overview"))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_ops.status(), StatusCode::FORBIDDEN);

    // Admin sees failure_breakdown, bot_collab_health, shared_blobs_bytes, free_disk_bytes.
    let ops: Value = sys
        .get(format!("{base}/api/admin/ops/overview"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(ops["failure_breakdown"]["failed"].is_i64());
    assert!(ops["failure_breakdown"]["needs_review"].is_i64());
    assert!(ops["failure_breakdown"]["budget_exceeded"].is_i64());
    assert_eq!(ops["bot_collab_health"]["open_conversations"], 1);
    assert_eq!(ops["bot_collab_health"]["queued_deliveries"], 1);
    assert!(ops["storage"]["db_bytes"].as_u64().unwrap() > 0);
    assert!(ops["storage"]["shared_blobs_bytes"].as_u64().unwrap() > 0);

    // Consistent DB + shared_blobs backup into a clean directory and cold recovery read check.
    let restore_dir = tempfile::tempdir().unwrap();
    let backup_db_path = restore_dir.path().join("enterprise_agent.db");
    {
        let src = rusqlite::Connection::open(data.path().join("enterprise_agent.db")).unwrap();
        src.execute("VACUUM INTO ?1", [backup_db_path.to_string_lossy().as_ref()])
            .unwrap();
    }
    copy_dir_all(&data.path().join("shared_blobs"), &restore_dir.path().join("shared_blobs"));
    drop(sys);
    drop(bob);
    drop(state);

    let restored = GatewayState::initialize(restore_dir.path().to_path_buf(), None).unwrap();
    let read_back = restored
        .bot_router
        .shared_read(SharedReadRequest {
            session_id: String::new(),
            agent_id: None,
            caller_principal_id: "usr_bob".into(),
            logical_path: "shared/STAGE-F/checklist.md".into(),
            version: Some(1),
            conversation_id: None,
            start_line: None,
            end_line: None,
        })
        .await
        .unwrap();
    assert_eq!(read_back.content, "Stage F cold backup verification payload.");
}

fn copy_dir_all(src: &std::path::Path, dst: &std::path::Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let ty = entry.file_type().unwrap();
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &dst.join(entry.file_name()));
        } else {
            std::fs::copy(entry.path(), dst.join(entry.file_name())).unwrap();
        }
    }
}
