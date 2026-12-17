//! Stage C (§5.2) Integration Tests:
//! Tool governance, department profiles, per-bot bindings, live authorization enforcement,
//! prompt/schema bytes/token preview fidelity, optimistic concurrency, RBAC ceilings,
//! skill governance (`version`, `allowed_job_codes`, `required_tools`, `revoke`/`restore`),
//! and `EA_REVIEW_TOOL_AGENTS` migration preview/apply.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use axum::{Json, Router, routing::post};
use ea_gateway::{GatewayState, build_router};
use ea_protocol::{ProviderConfig, TurnEndStatus};
use parking_lot::Mutex;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
struct CapturedRequest {
    model: Option<String>,
    system_prompt: String,
    tool_names: Vec<String>,
    raw_tools_bytes: usize,
    messages: Vec<Value>,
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
    Client::builder().no_proxy().default_headers(headers).build().unwrap()
}

async fn serve_scripted_llm(
    captures: Arc<Mutex<Vec<CapturedRequest>>>,
    force_tool_call: Arc<Mutex<Option<(String, String)>>>,
    call_counter: Arc<AtomicUsize>,
) -> String {
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let captures = captures.clone();
            let force_tool_call = force_tool_call.clone();
            let call_counter = call_counter.clone();
            async move {
                let tools_arr = body
                    .get("tools")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let raw_tools_bytes = serde_json::to_vec(&tools_arr).unwrap().len();
                let tool_names: Vec<String> = tools_arr
                    .iter()
                    .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
                    .collect();
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                let system_prompt = messages
                    .first()
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or_default()
                    .to_string();

                captures.lock().push(CapturedRequest {
                    model: body["model"].as_str().map(str::to_string),
                    system_prompt,
                    tool_names,
                    raw_tools_bytes,
                    messages: messages.clone(),
                });

                let idx = call_counter.fetch_add(1, Ordering::SeqCst);
                let is_after_tool = messages.last().is_some_and(|m| m["role"] == "tool");
                let forced = force_tool_call.lock().take();
                let delta = if let (false, Some((tool_name, args_json))) = (is_after_tool, forced) {
                    json!({
                        "tool_calls": [{
                            "index": 0,
                            "id": format!("call_{idx}"),
                            "type": "function",
                            "function": {
                                "name": tool_name,
                                "arguments": args_json
                            }
                        }]
                    })
                } else {
                    json!({ "content": "stage-c-mock-ok" })
                };
                let data = json!({
                    "choices": [{ "delta": delta }],
                    "usage": {
                        "prompt_tokens": 120,
                        "completion_tokens": 12,
                        "total_tokens": 132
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

async fn setup_dept_and_bots(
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
            "name": "Dev Runner",
            "handle": "dev_runner_c",
            "role": "Software Engineer",
            "instructions": "Build and test.",
            "published": true,
            "visibility": "organization",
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
    let dev_bot_id = dev_bot["id"].as_str().unwrap().to_string();

    let review_bot: Value = sys
        .post(format!("{base}/api/agents"))
        .json(&json!({
            "kind": "team_bot",
            "name": "Code Reviewer",
            "handle": "code_reviewer_c",
            "role": "Code Reviewer",
            "instructions": "Inspect diffs cleanly.",
            "published": true,
            "visibility": "organization",
            "default_mode": "execute",
            "default_security": "full_auto",
            "placement": {
                "department_id": dept_id,
                "expected_revision": 2,
                "job_code": "review",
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
    let review_bot_id = review_bot["id"].as_str().unwrap().to_string();

    sys.put(format!("{base}/api/departments/{dept_id}/leader"))
        .json(&json!({ "expected_revision": 3, "agent_id": dev_bot_id, "reason": "Stage C leader setup" }))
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

    for bot_id in [&dev_bot_id, &review_bot_id] {
        sys.post(format!("{base}/api/agents/{bot_id}/publish"))
            .json(&json!({ "published": true, "promote_to_team": true }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }

    (dept_id, other_dept_id, dev_bot_id, review_bot_id)
}

#[tokio::test]
async fn stage_c_tool_profiles_wire_enforcement_preview_rbac_and_restart() {
    let data = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("notes.txt"), "hello stage c").unwrap();

    let captures = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
    let forced = Arc::new(Mutex::new(None::<(String, String)>));
    let counter = Arc::new(AtomicUsize::new(0));
    let mock_base = serve_scripted_llm(captures.clone(), forced.clone(), counter).await;

    let provider = ProviderConfig {
        base_url: mock_base,
        model: "stage-c-mock-model".to_string(),
        context_window: 32_768,
        max_output_tokens: 1024,
        ..ProviderConfig::mac_studio_qwen_template()
    };

    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    state.config.write().provider = provider.clone();
    let base = start_gateway(state.clone()).await;
    let alice = signed_client(&state, "usr_alice"); // SystemAdmin & owner of Engineering
    let carol = signed_client(&state, "usr_carol"); // TeamBotAdmin & owner of Finance
    let bob = signed_client(&state, "usr_bob"); // Regular Member

    let (dept_id, other_dept_id, dev_bot_id, review_bot_id) =
        setup_dept_and_bots(&alice, &base).await;

    // 1. Unified tool catalog discovery
    let catalog: Vec<Value> = alice
        .get(format!("{base}/api/tool-catalog"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(catalog.iter().any(|t| t["id"] == "read_file"));
    assert!(catalog.iter().any(|t| t["id"] == "run_shell"));

    // Create explicit department profiles for `dev` and `review`
    let dev_tools = [
        "read_file",
        "list_dir",
        "search_files",
        "edit_file",
        "apply_patch",
        "run_shell",
    ];
    let review_tools = ["read_file", "list_dir", "search_files"];

    let dev_prof_resp: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/tool-profiles"))
        .json(&json!({
            "job_code": "dev",
            "name": "Engineering Dev v1",
            "expected_revision": 0,
            "selection_mode": "explicit",
            "allowed_tools": dev_tools,
            "denied_tools": [],
            "change_reason": "initial dev profile"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dev_prof_resp["profile"]["version"], 1);

    let review_prof_resp: Value = alice
        .post(format!("{base}/api/departments/{dept_id}/tool-profiles"))
        .json(&json!({
            "job_code": "review",
            "name": "Engineering Review v1",
            "expected_revision": 0,
            "selection_mode": "explicit",
            "allowed_tools": review_tools,
            "denied_tools": [],
            "change_reason": "initial review profile"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(review_prof_resp["profile"]["version"], 1);

    // 4. Optimistic lock 409 & RBAC 403 checks
    let conflict_dept = alice
        .post(format!("{base}/api/departments/{dept_id}/tool-profiles"))
        .json(&json!({
            "job_code": "review",
            "expected_revision": 0,
            "selection_mode": "explicit",
            "allowed_tools": ["read_file"],
            "denied_tools": [],
            "change_reason": "stale revision"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_dept.status(), StatusCode::CONFLICT);

    let forbidden_bob = bob
        .post(format!("{base}/api/departments/{dept_id}/tool-profiles"))
        .json(&json!({
            "job_code": "review",
            "expected_revision": 1,
            "selection_mode": "explicit",
            "allowed_tools": ["read_file"],
            "denied_tools": [],
            "change_reason": "member attempt"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden_bob.status(), StatusCode::FORBIDDEN);

    let cross_dept_carol = carol
        .post(format!("{base}/api/departments/{dept_id}/tool-profiles"))
        .json(&json!({
            "job_code": "review",
            "expected_revision": 1,
            "selection_mode": "explicit",
            "allowed_tools": ["read_file"],
            "denied_tools": [],
            "change_reason": "cross dept write"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(cross_dept_carol.status(), StatusCode::FORBIDDEN);
    assert_ne!(dept_id, other_dept_id);

    // TeamBotAdmin cannot widen `review` bot outside Engineering `review` ceiling (`run_shell`)
    let widen_carol = carol
        .put(format!("{base}/api/agents/{review_bot_id}/tool-binding"))
        .json(&json!({
            "expected_revision": 0,
            "selection_mode": "explicit",
            "allowed_tools": ["read_file", "run_shell"],
            "denied_tools": [],
            "change_reason": "attempt widen"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(widen_carol.status(), StatusCode::FORBIDDEN);

    // Binding within ceiling succeeds with `inherit`
    alice
        .put(format!("{base}/api/agents/{review_bot_id}/tool-binding"))
        .json(&json!({
            "expected_revision": 0,
            "selection_mode": "inherit",
            "allowed_tools": [],
            "denied_tools": [],
            "change_reason": "bind review inherit"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    // Atomic creation with disallowed widening must fail 403 and leave zero orphaned agent row
    let bad_create = alice
        .post(format!("{base}/api/agents"))
        .json(&json!({
            "kind": "team_bot",
            "name": "Orphan Guard",
            "handle": "orphan_guard_c",
            "role": "Reviewer",
            "instructions": "Should fail.",
            "placement": {
                "department_id": dept_id,
                "expected_revision": 6,
                "job_code": "review",
                "workspace_policy": "isolated"
            },
            "tool_binding": {
                "selection_mode": "explicit",
                "allowed_tools": ["run_shell"],
                "denied_tools": [],
                "change_reason": "bad initial tools"
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_create.status(), StatusCode::FORBIDDEN);
    let agents_after_fail: Vec<Value> = alice
        .get(format!("{base}/api/agents"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(agents_after_fail.iter().all(|a| a["handle"] != "orphan_guard_c"));

    // 2. Preview exact schema bytes/tokens & Run Mock HTTP LLM on review session
    let preview_review: Value = alice
        .post(format!("{base}/api/tool-profiles/preview"))
        .json(&json!({
            "agent_id": review_bot_id,
            "department_id": dept_id,
            "job_code": "review",
            "selection_mode": "explicit",
            "allowed_tools": review_tools,
            "denied_tools": [],
            "skill_names": []
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(preview_review["proposed_tool_count"], 3);
    assert_eq!(preview_review["breakdown"]["token_estimator"], "cl100k_estimate");

    let rev_sess_res = bob
        .post(format!("{base}/api/sessions"))
        .json(&json!({ "agent_id": review_bot_id }))
        .send()
        .await
        .unwrap();
    let rev_status = rev_sess_res.status();
    let rev_body = rev_sess_res.text().await.unwrap();
    assert!(rev_status.is_success(), "review session create failed {rev_status}: {rev_body}");
    let review_sess: Value = serde_json::from_str(&rev_body).unwrap();
    let review_sid = review_sess["session_id"].as_str().unwrap().to_string();
    let review_handle = state.sessions.get(&review_sid).unwrap().clone();
    let sub1 = serde_json::from_value(json!({
        "id": "rev_1",
        "session_id": review_sid,
        "op": { "type": "user_turn", "prompt": "check notes" }
    }))
    .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), review_handle.submit_tracked_turn(sub1).unwrap())
            .await
            .unwrap()
            .unwrap(),
        TurnEndStatus::Completed
    );

    let first_cap = captures.lock().last().unwrap().clone();
    assert_eq!(first_cap.model.as_deref(), Some("stage-c-mock-model"));
    assert_eq!(first_cap.tool_names, vec!["read_file", "list_dir", "search_files"]);
    assert_eq!(
        first_cap.raw_tools_bytes,
        preview_review["proposed_schema_bytes"].as_u64().unwrap() as usize
    );
    assert!(!first_cap.system_prompt.contains("`run_shell`"));
    assert!(!first_cap.system_prompt.contains("`edit_file`"));
    assert!(!first_cap.system_prompt.contains("`apply_patch`"));

    let eff_review: Value = bob
        .get(format!("{base}/api/sessions/{review_sid}/effective-tools"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let review_hash = eff_review["schema_hash"].as_str().unwrap().to_string();
    assert!(!review_hash.is_empty());

    // 5a. Direct execution of unexposed tool (`run_shell`) is blocked by ea-core runtime
    *forced.lock() = Some(("run_shell".to_string(), r#"{"command":"echo pwned"}"#.to_string()));
    let sub2 = serde_json::from_value(json!({
        "id": "rev_blocked_shell",
        "session_id": review_sid,
        "op": { "type": "user_turn", "prompt": "try shell" }
    }))
    .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), review_handle.submit_tracked_turn(sub2).unwrap())
            .await
            .unwrap()
            .unwrap(),
        TurnEndStatus::Failed { error: "tool_verification_failed".into() }
    );
    let after_blocked = captures.lock().last().unwrap().clone();
    assert_eq!(after_blocked.raw_tools_bytes, first_cap.raw_tools_bytes);
    let tool_reply = after_blocked
        .messages
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .expect("expected blocked tool result sent back to model");
    assert!(
        tool_reply["content"]
            .as_str()
            .unwrap()
            .contains("not enabled in this session's tool policy"),
        "expected policy block error, got: {}",
        tool_reply["content"]
    );

    // Compare negative delta preview vs unrestricted legacy baseline
    let vs_unrestricted: Value = alice
        .post(format!("{base}/api/tool-profiles/preview"))
        .json(&json!({
            "department_id": dept_id,
            "job_code": "review",
            "selection_mode": "explicit",
            "allowed_tools": review_tools,
            "denied_tools": [],
            "skill_names": []
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(vs_unrestricted["provider_kind"], json!(provider.kind));
    assert_eq!(vs_unrestricted["schema_hash"], review_hash);

    // Drop & restart GatewayState on same DB/data_dir -> persistence check
    drop(review_handle);
    drop(state);
    let restarted = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    restarted.config.write().provider = provider;
    let base2 = start_gateway(restarted.clone()).await;
    let alice2 = signed_client(&restarted, "usr_alice");
    let bob2 = signed_client(&restarted, "usr_bob");

    let persisted_profiles: Value = alice2
        .get(format!("{base2}/api/departments/{dept_id}/tool-profiles"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(persisted_profiles["profiles"].as_array().unwrap().len(), 2);

    // 3a. Explicit empty [] sends 0 tools (never falling back to full)
    alice2
        .put(format!("{base2}/api/agents/{review_bot_id}/tool-binding"))
        .json(&json!({
            "expected_revision": 1,
            "selection_mode": "explicit",
            "allowed_tools": [],
            "denied_tools": [],
            "change_reason": "empty explicit set"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let empty_sess: Value = bob2
        .post(format!("{base2}/api/sessions"))
        .json(&json!({ "agent_id": review_bot_id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let empty_sid = empty_sess["session_id"].as_str().unwrap().to_string();
    let empty_handle = restarted.sessions.get(&empty_sid).unwrap().clone();
    let sub_empty = serde_json::from_value(json!({
        "id": "rev_empty",
        "session_id": empty_sid,
        "op": { "type": "user_turn", "prompt": "no tools" }
    }))
    .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), empty_handle.submit_tracked_turn(sub_empty).unwrap())
            .await
            .unwrap()
            .unwrap(),
        TurnEndStatus::Completed
    );
    let cap_empty = captures.lock().last().unwrap().clone();
    assert!(cap_empty.tool_names.is_empty());

    // 3b. Update dept profile vs explicit override + Rollback preserves history
    // Give `dev_bot` inherit first, clone/keep another override bot, check update + rollback
    alice2
        .put(format!("{base2}/api/agents/{dev_bot_id}/tool-binding"))
        .json(&json!({
            "expected_revision": 0,
            "selection_mode": "explicit",
            "allowed_tools": ["read_file", "list_dir"],
            "denied_tools": [],
            "change_reason": "explicit subset"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    // Stale expected_revision=0 on agent binding -> 409
    let conflict_bot = alice2
        .put(format!("{base2}/api/agents/{dev_bot_id}/tool-binding"))
        .json(&json!({
            "expected_revision": 0,
            "selection_mode": "explicit",
            "allowed_tools": ["read_file"],
            "denied_tools": [],
            "change_reason": "stale"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict_bot.status(), StatusCode::CONFLICT);

    // Update dev profile v1 -> v2 adding web_fetch
    let dev_v2: Value = alice2
        .post(format!("{base2}/api/departments/{dept_id}/tool-profiles"))
        .json(&json!({
            "job_code": "dev",
            "expected_revision": 1,
            "selection_mode": "explicit",
            "allowed_tools": ["read_file", "list_dir", "search_files", "edit_file", "apply_patch", "run_shell", "web_fetch"],
            "denied_tools": [],
            "change_reason": "add web_fetch v2"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dev_v2["profile"]["version"], 2);

    // Explicit bot binding must be preserved despite department update!
    let dev_binding: Value = alice2
        .get(format!("{base2}/api/agents/{dev_bot_id}/tool-binding"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dev_binding["binding"]["selection_mode"], "explicit");
    assert_eq!(
        dev_binding["resolved_allowed_tools"],
        json!(["read_file", "list_dir"])
    );

    // Rollback dev to v1 -> produces version 3 with rollback_from_version = 1
    let dev_v3: Value = alice2
        .post(format!("{base2}/api/departments/{dept_id}/tool-profiles"))
        .json(&json!({
            "job_code": "dev",
            "expected_revision": 2,
            "rollback_to_version": 1,
            "selection_mode": "explicit",
            "allowed_tools": [],
            "denied_tools": [],
            "change_reason": "rollback to v1"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dev_v3["profile"]["version"], 3);
    assert_eq!(dev_v3["profile"]["parent_revision"], 1);
    assert!(!dev_v3["profile"]["allowed_tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t == "web_fetch"));

    // 7. Legacy PUT /api/agents/{id} preserves tool_binding!
    let dev_profile_raw: Value = alice2
        .get(format!("{base2}/api/agents/{dev_bot_id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    alice2
        .put(format!("{base2}/api/agents/{dev_bot_id}"))
        .json(&json!({
            "name": dev_profile_raw["name"],
            "description": "Updated legacy description only",
            "instructions": dev_profile_raw["instructions"]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let dev_binding_after: Value = alice2
        .get(format!("{base2}/api/agents/{dev_bot_id}/tool-binding"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        dev_binding_after["resolved_allowed_tools"],
        json!(["read_file", "list_dir"])
    );

    // 6. Mid-session tightening blocks next call immediately & sets revoked_since_session_start
    let dev_sess: Value = bob2
        .post(format!("{base2}/api/sessions"))
        .json(&json!({ "agent_id": dev_bot_id }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let dev_sid = dev_sess["session_id"].as_str().unwrap().to_string();
    let dev_cwd = std::path::PathBuf::from(dev_sess["cwd"].as_str().unwrap());
    std::fs::write(dev_cwd.join("notes.txt"), "hello stage c").unwrap();
    drop(ws);
    let dev_handle = restarted.sessions.get(&dev_sid).unwrap().clone();

    // Turn 1: `read_file` works cleanly
    *forced.lock() = Some(("read_file".to_string(), r#"{"path":"notes.txt"}"#.to_string()));
    let dev_t1 = serde_json::from_value(json!({
        "id": "dev_t1",
        "session_id": dev_sid,
        "op": { "type": "user_turn", "prompt": "read notes first" }
    }))
    .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), dev_handle.submit_tracked_turn(dev_t1).unwrap())
            .await
            .unwrap()
            .unwrap(),
        TurnEndStatus::Completed
    );
    let after_t1 = captures.lock().last().unwrap().clone();
    let t1_tool_reply = after_t1
        .messages
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .expect("expected read_file tool result on turn 1");
    assert!(
        t1_tool_reply["content"]
            .as_str()
            .unwrap()
            .contains("hello stage c"),
        "expected file contents on turn 1, got: {}",
        t1_tool_reply["content"]
    );

    // Now tighten `dev_bot` to ONLY `list_dir` (revoking `read_file`)
    let tighten_resp: Value = alice2
        .put(format!("{base2}/api/agents/{dev_bot_id}/tool-binding"))
        .json(&json!({
            "expected_revision": 1,
            "selection_mode": "explicit",
            "allowed_tools": ["list_dir"],
            "denied_tools": [],
            "change_reason": "tighten mid-session"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(tighten_resp["affected_session_count"].as_u64().unwrap() >= 1);

    let eff_mid: Value = bob2
        .get(format!("{base2}/api/sessions/{dev_sid}/effective-tools"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let revoked_list = eff_mid["revoked_since_session_start"].as_array().unwrap();
    assert!(revoked_list.iter().any(|x| x == "read_file"));

    // Turn 2 on SAME session attempts `read_file` -> blocked immediately by live authz!
    *forced.lock() = Some(("read_file".to_string(), r#"{"path":"notes.txt"}"#.to_string()));
    let dev_t2 = serde_json::from_value(json!({
        "id": "dev_t2",
        "session_id": dev_sid,
        "op": { "type": "user_turn", "prompt": "read notes again" }
    }))
    .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), dev_handle.submit_tracked_turn(dev_t2).unwrap())
            .await
            .unwrap()
            .unwrap(),
        TurnEndStatus::Failed { error: "tool_verification_failed".into() }
    );
    let after_revoke = captures.lock().last().unwrap().clone();
    let revoked_reply = after_revoke
        .messages
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .expect("expected live revocation tool error");
    assert!(
        revoked_reply["content"]
            .as_str()
            .unwrap()
            .contains("revoked by updated policy"),
        "expected revoked_by_live_policy error, got: {}",
        revoked_reply["content"]
    );
}

#[tokio::test]
async fn stage_c_skills_governance_warnings_and_env_migration() {
    struct EnvRestore(Option<String>);
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            unsafe {
                if let Some(ref old) = self.0 {
                    std::env::set_var("EA_REVIEW_TOOL_AGENTS", old);
                } else {
                    std::env::remove_var("EA_REVIEW_TOOL_AGENTS");
                }
            }
        }
    }

    let _guard = EnvRestore(std::env::var("EA_REVIEW_TOOL_AGENTS").ok());
    unsafe {
        std::env::set_var("EA_REVIEW_TOOL_AGENTS", "agt_legacy_env_review_c");
    }

    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().to_path_buf(), None).unwrap();
    let base = start_gateway(state.clone()).await;
    let alice = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");

    // 8. Skill governance: version, allowed_job_codes, required_tools, revoke, restore
    let skill: Value = alice
        .post(format!("{base}/api/skills"))
        .json(&json!({
            "name": "qa-shell-audit",
            "title": "QA Shell Audit",
            "description": "Runs build check before sign-off",
            "instructions": "Run tests via run_shell.",
            "version": "2.1.0",
            "allowed_job_codes": ["qa"],
            "required_tools": ["run_shell"]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(skill["version"], "2.1.0");
    assert_eq!(skill["allowed_job_codes"], json!(["qa"]));
    assert_eq!(skill["required_tools"], json!(["run_shell"]));
    assert_eq!(skill["revoked"], false);

    // Dependency warning emitted in preview when required tool `run_shell` is omitted
    let preview_warn: Value = alice
        .post(format!("{base}/api/tool-profiles/preview"))
        .json(&json!({
            "selection_mode": "explicit",
            "allowed_tools": ["read_file"],
            "denied_tools": [],
            "skill_names": ["qa-shell-audit"]
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let warnings = preview_warn["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| {
        w["code"] == "missing_skill_tool"
            && w["affected_skills"]
                .as_array()
                .is_some_and(|skills| skills.iter().any(|s| s == "qa-shell-audit"))
            && w["missing_tools"]
                .as_array()
                .is_some_and(|tools| tools.iter().any(|t| t == "run_shell"))
    }));

    // Preview delta tokens vs unrestricted full catalog without skills is strictly negative
    assert!(preview_warn["delta_schema_bytes"].as_i64().unwrap() < 0);

    // Revoke & restore skill
    alice
        .post(format!("{base}/api/skills/qa-shell-audit/revoke"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let list_revoked: Vec<Value> = bob
        .get(format!("{base}/api/skills"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let found_revoked = list_revoked
        .iter()
        .find(|s| s["name"] == "qa-shell-audit")
        .unwrap();
    assert_eq!(found_revoked["revoked"], true);

    alice
        .post(format!("{base}/api/skills/qa-shell-audit/restore"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let list_restored: Vec<Value> = bob
        .get(format!("{base}/api/skills"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let found_restored = list_restored
        .iter()
        .find(|s| s["name"] == "qa-shell-audit")
        .unwrap();
    assert_eq!(found_restored["revoked"], false);

    // 9. EA_REVIEW_TOOL_AGENTS migration preview & apply (SystemAdmin only)
    let bob_mig = bob
        .get(format!("{base}/api/tool-profiles/env-migration-preview"))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_mig.status(), StatusCode::FORBIDDEN);

    let preview_mig: Value = alice
        .get(format!("{base}/api/tool-profiles/env-migration-preview"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(preview_mig["env_var_set"], true);
    assert_eq!(preview_mig["entries"][0]["agent_id"], "agt_legacy_env_review_c");
    assert_eq!(preview_mig["entries"][0]["status"], "ready");

    let applied: Value = alice
        .post(format!("{base}/api/tool-profiles/env-migration-apply"))
        .json(&json!({ "overwrite_conflicts": false, "change_reason": "migrate env list" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(applied["entries"][0]["status"], "migrated");

    // Direct store verification after apply
    let binding = state
        .tool_profiles
        .get_agent_binding("agt_legacy_env_review_c")
        .unwrap()
        .expect("migrated binding must exist");
    assert_eq!(binding.allowed_tools, vec!["read_file", "list_dir", "search_files"]);
}

#[tokio::test]
async fn desktop_admin_host_access_and_replay() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    let base = start_gateway(state.clone()).await;
    let admin = signed_client(&state, "usr_alice");
    let member = signed_client(&state, "usr_bob");
    let body = json!({"command":"register","expected_revision":0,"operation":"one","reason":"test","department":"demo"});
    let cmd = format!("{base}/api/desktop/hosts/mini/commands");
    for endpoint in ["hosts", "policy", "queue", "reviews", "hosts/mini/health"] {
        assert_eq!(
            member
                .get(format!("{base}/api/desktop/{endpoint}"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    assert_eq!(
        member.post(&cmd).json(&body).send().await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    for _ in 0..2 {
        assert!(
            admin
                .post(&cmd)
                .json(&body)
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
    }
    let host: Value = admin
        .get(format!("{base}/api/desktop/hosts"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(host["hosts"][0]["state"], "offline");
    assert_eq!(host["native_ready"], false);
    assert_eq!(
        admin
            .post(&cmd)
            .json(
                &json!({"command":"enable","expected_revision":1,"operation":"two","reason":"test"})
            )
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn desktop_pins_require_registration_correct_job_and_new_session() {
    let data = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().into(), None).unwrap();
    {
        let mut c = state.config.write();
        c.workspace_roots = vec![dunce::canonicalize(root.path()).unwrap()];
        c.browser.enabled = true;
        c.desktop.host_pool = "mini".into();
        c.allowed_egress_hosts.push("reports.example.test".into());
    }
    let base = start_gateway(state.clone()).await;
    let a = signed_client(&state, "usr_alice");
    let (dept, _, dev, _) = setup_dept_and_bots(&a, &base).await;
    let post = |path: String, v: Value| {
        let req = a.post(format!("{base}/api/{path}")).json(&v);
        async move {
            req.send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };
    let roots: Vec<Value> = a
        .get(format!("{base}/api/project-roots"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let project=post(format!("departments/{dept}/projects"),json!({"resource_id":roots[0]["resource_id"],"agents":[dev],"members":[{"principal_id":"usr_alice","role":"owner"}]})).await;
    let pid = project["project_id"].as_str().unwrap();
    post(format!("departments/{dept}/tool-profiles"),json!({"job_code":"dev","name":"Read","expected_revision":0,"selection_mode":"explicit","allowed_tools":["web_fetch"],"denied_tools":[],"change_reason":"test"})).await;
    let create = || post(format!("agents/{dev}/sessions"), json!({"project_id":pid}));
    let before = create().await;
    let scopes = vec![
        "enterprise".into(),
        "host:mini".into(),
        format!("department:{dept}"),
        format!("job:{dept}:dev"),
        format!("bot:{dev}"),
        format!("project:{pid}"),
    ];
    let mut rules:Vec<Value>=scopes.iter().map(|key|json!({"scope":key,"enabled":true,"host":"mini","target":"weekly","resource":"https://reports.example.test","identity":"anonymous","mode":"dedicated_auto","actions":["read"],"expires_ms":ea_protocol::now_ms()+60000,"max_steps":3})).collect();
    post(
        "desktop/policy".into(),
        json!({"expected_revision":0,"rules":rules,"operation":"grant","reason":"test"}),
    )
    .await;
    assert!(
        !create().await["pinned_tool_ids"]
            .to_string()
            .contains("browser_task")
    );
    post("desktop/hosts/mini/commands".into(),json!({"command":"register","department":dept,"operation":"enrol","reason":"test","expected_revision":0})).await;
    let after = create().await;
    let pinned = |v: &Value| {
        let state = state.clone();
        let sid = v["session_id"].as_str().unwrap().to_owned();
        async move {
            for _ in 0..100 {
                let m = state.session_store.get(&sid).unwrap().unwrap();
                if let Some(ids) = m.pinned_tool_ids {
                    return ids;
                }
                tokio::task::yield_now().await
            }
            panic!("session pin missing")
        }
    };
    assert!(!pinned(&before).await.contains(&"browser_task".to_string()));
    assert!(pinned(&after).await.contains(&"browser_task".to_string()));
    let check = || {
        post(
            "desktop/preview".into(),
            json!({"session_id":after["session_id"],"host":"mini","target":"weekly","op":"read"}),
        )
    };
    let effective = || {
        let req = a.get(format!(
            "{base}/api/sessions/{}/effective-tools",
            after["session_id"].as_str().unwrap()
        ));
        async move {
            req.send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };
    assert!(
        effective().await["live_allowed_tools"]
            .to_string()
            .contains("browser_task")
    );
    assert_eq!(check().await["verdict"], "allow");
    let historical=post("desktop/preview".into(),json!({"session_id":before["session_id"],"host":"mini","target":"weekly","op":"read"})).await;
    assert_eq!(historical["verdict"],"deny");
    assert_eq!(historical["reason_code"],"session_rebuild_required");
    state.config.write().browser.enabled=false;
    assert_eq!(check().await["reason_code"],"device_unavailable");
    state.config.write().browser.enabled=true;
    for (rev,command,expected) in [(1,"drain","deny"),(2,"end_maintenance","allow")] {
        post("desktop/hosts/mini/commands".into(),json!({"command":command,"expected_revision":rev,"operation":command,"reason":"maintenance"})).await;
        assert_eq!(check().await["verdict"],expected);
    }
    let overview:Value=a.get(format!("{base}/api/desktop/hosts")).send().await.unwrap().json().await.unwrap();
    assert_eq!(overview["audit"][0]["revision"],1);
    assert_eq!(overview["audit"][0]["rules"],json!(rules));
    assert_eq!(overview["native_ready"],false);
    rules[3]["enabled"] = json!(false);
    post(
        "desktop/policy".into(),
        json!({"expected_revision":1,"rules":rules,"operation":"revoke","reason":"test"}),
    )
    .await;
    assert_eq!(check().await["verdict"], "deny");
    assert!(
        effective().await["revoked_since_session_start"]
            .to_string()
            .contains("browser_task")
    );
}

#[tokio::test]
async fn department_admin_can_only_reduce_their_existing_ceiling() {
    let data = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(data.path().into(), None).unwrap();
    let base = start_gateway(state.clone()).await;
    let admin = signed_client(&state, "usr_alice");
    let owner = signed_client(&state, "usr_carol");
    let (other, dept, _, _) = setup_dept_and_bots(&admin, &base).await;
    let url = format!("{base}/api/desktop/policy");
    let rule = |scope: String| {
        json!({"scope":scope,"enabled":true,"host":"mini","target":"reports",
        "resource":"https://reports.example.test","identity":"anonymous","actions":["read","download"],
        "max_steps":4,"expires_ms":2000000000000_i64,"mode":"dedicated_auto"})
    };
    let own = rule(format!("job:{dept}:office"));
    let foreign = rule(format!("department:{other}"));
    let payload = |n, op: &str, rules: Vec<Value>| json!({"operation":op,"reason":"scope","expected_revision":n,"rules":rules});
    admin
        .post(&url)
        .json(&payload(0, "create", vec![own.clone(), foreign.clone()]))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let view: Value = owner
        .get(&url)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(view["rules"], json!([own]));
    assert_eq!(view["restrict_only"], true);
    let mut lower = own.clone();
    lower["mode"] = json!("confirm");
    lower["actions"] = json!(["read"]);
    for denied in [
        vec![lower.clone(), foreign],
        vec![rule(format!("job:{dept}:new"))],
    ] {
        assert_eq!(
            owner
                .post(&url)
                .json(&payload(1, "bad", denied))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    for _ in 0..2 {
        let response: Value = owner
            .post(&url)
            .json(&payload(1, "reduce", vec![lower.clone()]))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(response["revision"], 2);
    }
    assert_eq!(
        owner
            .post(&url)
            .json(&payload(2, "expand", vec![own.clone()]))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let conflict = admin
        .post(&url)
        .json(&payload(1, "stale", vec![own]))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    let diff: Value = conflict.json().await.unwrap();
    assert_eq!(diff["revision"], 2);
    assert_eq!(diff["changed"][0]["scope"], lower["scope"]);
}
