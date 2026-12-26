//! Enterprise R&D Phase 2 Integration Tests:
//! 1. Structured R&D Spec Handoff Contract (`shared/specs/*` + `task_state` linkage & immutable version pinning).
//! 2. Standard 5-Role R&D Department Bootstrap (`@req-analyst`, `@dev-engineer`, `@qa-verifier`, `@secops`, `@sre-ops`)
//!    and `rd_branch_delivery_gate` (`Dev -> Independent QA -> SecOps`) Workflow execution.
//! 3. Real Gitea Webhook / PR Gate Closed-Loop:
//!    - HMAC-SHA256 `X-Gitea-Signature` verification (401 on missing/bad signature),
//!    - `X-Gitea-Delivery` replay deduplication,
//!    - Protected branch (`main`, `release/*`) and zero-SHA deletion filtering,
//!    - Blocking verdict (`changes_requested` -> Gitea commit status `failure` + PR review `REQUEST_CHANGES`),
//!    - Passing verdict (`ready_for_merge` -> Gitea commit status `success` + PR review `APPROVED`),
//!    - Anti-self-attestation guard (model claiming `{"approved": true}` with 0 tool calls downgraded to `needs_review`).

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{
    Json, Router,
    extract::Path as AxumPath,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use ea_core::task_state::list_pinned_specs_in_session_dir;
use ea_gateway::{
    GatewayState, build_router,
    rd_pipeline::compute_hmac_sha256_hex,
};
use ea_protocol::{PinnedSharedSpecView, ProviderConfig, RdDepartmentStatusView, RdPipelineRunView};
use parking_lot::Mutex;
use reqwest::Client;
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
struct MockGiteaRecorder {
    burst: std::sync::atomic::AtomicBool,
    reads: AtomicUsize,
    status_attempts: AtomicUsize,
    review_attempts: AtomicUsize,
    release_reads: tokio::sync::Notify,
    commit_statuses: Mutex<Vec<(String, String, String, Value)>>,
    pr_reviews: Mutex<Vec<(String, String, i64, String, Value)>>,
}

async fn start_mock_gitea_server(recorder: Arc<MockGiteaRecorder>) -> String {
    let rec_status = recorder.clone();
    let rec_review = recorder.clone();
    let app = Router::new()
        .route(
            "/api/v1/user",
            axum::routing::get(move || {
                let rec = recorder.clone();
                async move {
                    rec.reads.fetch_add(1, Ordering::SeqCst);
                    rec.release_reads.notified().await;
                    StatusCode::TOO_MANY_REQUESTS
                }
            }),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/statuses/{sha}",
            post(
                move |AxumPath((owner, repo, sha)): AxumPath<(String, String, String)>,
                      headers: HeaderMap,
                      Json(body): Json<Value>| {
                    let rec = rec_status.clone();
                    async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        assert_eq!(auth, "token gitea_test_bot_token");
                        let n = rec.status_attempts.fetch_add(1, Ordering::SeqCst);
                        if rec.burst.load(Ordering::SeqCst) && n < 2 {
                            return (
                                if n == 0 {
                                    StatusCode::TOO_MANY_REQUESTS
                                } else {
                                    StatusCode::BAD_GATEWAY
                                },
                                Json(json!({})),
                            );
                        }
                        rec.commit_statuses.lock().push((owner, repo, sha, body));
                        (StatusCode::CREATED, Json(json!({ "id": 101 })))
                    }
                },
            ),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/pulls/{pr}/reviews",
            post(
                move |AxumPath((owner, repo, pr)): AxumPath<(String, String, i64)>,
                      headers: HeaderMap,
                      Json(body): Json<Value>| {
                    let rec = rec_review.clone();
                    async move {
                        let auth = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        assert_eq!(auth, "token gitea_test_bot_token");
                        if rec.review_attempts.fetch_add(1, Ordering::SeqCst) == 0
                            && rec.burst.load(Ordering::SeqCst)
                        {
                            return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})));
                        }
                        rec.pr_reviews.lock().push((owner, repo, pr, auth, body));
                        (StatusCode::OK, Json(json!({ "id": 202 })))
                    }
                },
            ),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[derive(Default)]
struct Phase2GateMockState {
    qa_read_contents: Mutex<Vec<String>>,
    qa_read_versions: Mutex<Vec<i64>>,
    secops_block_next: std::sync::atomic::AtomicBool,
    qa_skip_tools_next: std::sync::atomic::AtomicBool,
    llm_calls: AtomicUsize,
    hold: std::sync::atomic::AtomicBool,
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
    requests: Mutex<Vec<Value>>,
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

fn extract_prompt_spec_ref(prompt: &str) -> Option<(String, i64)> {
    let marker = "Pinned specification: `";
    let rest = prompt.split(marker).nth(1)?;
    let (path, after_path) = rest.split_once('`')?;
    let ver_str = after_path
        .split("version=")
        .nth(1)?
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>();
    let ver = ver_str.parse::<i64>().ok()?;
    Some((path.to_string(), ver))
}

async fn start_phase2_mock_llm(mock: Arc<Phase2GateMockState>) -> String {
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let mock = mock.clone();
            async move {
                let idx = mock.llm_calls.fetch_add(1, Ordering::SeqCst);
                mock.requests.lock().push(body.clone());
                if mock.hold.load(Ordering::SeqCst) {
                    mock.started.notify_one();
                    mock.release.notified().await;
                }
                let messages = body["messages"].as_array().cloned().unwrap_or_default();
                let last_user_idx = messages
                    .iter()
                    .rposition(|m| m["role"] == "user")
                    .unwrap_or(0);
                let prompt = messages
                    .get(last_user_idx)
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or("");
                let turn_tools: Vec<&Value> = messages[last_user_idx + 1..]
                    .iter()
                    .filter(|m| m["role"] == "tool")
                    .collect();
                let step = turn_tools.len();

                let delta = if prompt.contains("[RD_GATE_QA]") {
                    if mock.qa_skip_tools_next.load(Ordering::SeqCst) {
                        // Lazy / self-attesting reply with ZERO tool calls!
                        json!({
                            "content": json!({
                                "approved": true,
                                "summary": "Looks good without running tools.",
                                "checks": [],
                                "blocking_defects": []
                            }).to_string()
                        })
                    } else if step == 0 {
                        if let Some((spec_path, spec_ver)) = extract_prompt_spec_ref(prompt) {
                            mock.qa_read_versions.lock().push(spec_ver);
                            tool_call_delta(
                                &format!("qa_read_{idx}"),
                                "shared_read",
                                json!({ "path": spec_path, "version": spec_ver }),
                            )
                        } else {
                            tool_call_delta(
                                &format!("qa_list_{idx}"),
                                "list_dir",
                                json!({ "path": "." }),
                            )
                        }
                    } else if step == 1 {
                        if let Some(raw_tool) = turn_tools[0]["content"].as_str() {
                            let clean = raw_tool.split("<system-reminder>").next().unwrap_or(raw_tool).trim();
                            if let Ok(parsed) = serde_json::from_str::<Value>(clean)
                                && let Some(content) = parsed["content"].as_str()
                            {
                                mock.qa_read_contents.lock().push(content.to_string());
                            }
                        }
                        tool_call_delta(
                            &format!("qa_test_{idx}"),
                            "run_shell",
                            json!({ "command": include!("common_workflow_check.inc") }),
                        )
                    } else if step == 2 && prompt.contains("target shared-findings") {
                        tool_call_delta(
                            &format!("qa_finding_{idx}"),
                            "bot_message_send",
                            json!({"kind":"notice","target":"shared-findings","body":json!({
                                "kind":"finding","file_path":"tests/slow.js","symptom":"Baseline clock drift"
                            }).to_string()}),
                        )
                    } else {
                        json!({
                            "content": json!({
                                "approved": true,
                                "summary": "Verified pinned v1 Given/When/Then criteria and negative rollback boundary.",
                                "checks": [
                                    "Pinned shared/specs v1 read and matched",
                                    "Batch rollback negative test exited 0"
                                ],
                                "blocking_defects": []
                            }).to_string()
                        })
                    }
                } else if prompt.contains("[RD_GATE_SECOPS]") {
                    if step == 0 {
                        tool_call_delta(
                            &format!("sec_scan_{idx}"),
                            "scan_oss_vulnerabilities",
                            json!({ "path": "." }),
                        )
                    } else if mock.secops_block_next.load(Ordering::SeqCst) {
                        json!({
                            "content": json!({
                                "approved": false,
                                "summary": "Blocked: missing SystemAdmin RBAC check on bulk transfer mutation endpoint.",
                                "reachable_vulns": [],
                                "secret_or_auth_findings": [
                                    "HIGH: POST /api/admin/bulk-transfer lacks SystemAdmin role guard"
                                ]
                            }).to_string()
                        })
                    } else {
                        json!({
                            "content": json!({
                                "approved": true,
                                "summary": "Zero reachable critical advisories; SystemAdmin RBAC guard and secret scan clean.",
                                "reachable_vulns": [],
                                "secret_or_auth_findings": []
                            }).to_string()
                        })
                    }
                } else {
                    json!({
                        "content": "# 员工批量调岗需求规格\n\
                            ## 影响面清单 (Impact Map)\n\
                            - crates/ea-gateway/src/admin_routes.rs\n\
                            ## 异常系矩阵 (Exception Matrix)\n\
                            - 遇到停用部门或重复工号：整批事务回滚并返回 HTTP 409\n\
                            ## 验收标准 (Acceptance Criteria)\n\
                            - Given 导入包含停用部门 When 提交批量调岗 Then 整批回滚且零脏写\n\
                            - Given 合法列表 When 系统管理员提交 Then 原子更新成员关系并写审计日志"
                    })
                };

                let frame = json!({
                    "choices": [{ "delta": delta }],
                    "usage": { "prompt_tokens": 30, "completion_tokens": 20, "total_tokens": 50,
                       "prompt_tokens_details":{"cached_tokens":15},"completion_tokens_details":{"reasoning_tokens":5} }
                });
                format!("data: {frame}\n\ndata: [DONE]\n\n")
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}/v1")
}

fn commit(dir: &std::path::Path, content: &str) -> String {
    std::fs::create_dir_all(dir).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "user.name=test",
                "-c",
                "user.email=test@example.test",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    if !dir.join(".git").exists() {
        git(&["init", "-b", "main"]);
    }
    std::fs::write(dir.join("fixture.txt"), content).unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "fixture"]);
    git(&["rev-parse", "HEAD"])
}

#[tokio::test]
async fn rd_phase2_shared_specs_pinning_and_gitea_webhook_pr_gate_closed_loop() {
    let dir = tempfile::tempdir().unwrap();
    let mock_llm = Arc::new(Phase2GateMockState::default());
    let llm_base = start_phase2_mock_llm(mock_llm.clone()).await;
    let gitea_rec = Arc::new(MockGiteaRecorder::default());
    let gitea_base = start_mock_gitea_server(gitea_rec.clone()).await;

    let state = GatewayState::initialize(dir.path().to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig {
        base_url: llm_base,
        model: "rd-phase2-mock".into(),
        context_window: 32_768,
        max_output_tokens: 1024,
        ..ProviderConfig::mac_studio_qwen_template()
    };
    state.config.write().inference.max_in_flight = 1;
    state.config.write().collaboration.work_enabled = true;
    state.config.write().collaboration.budget_mode = ea_protocol::BudgetMode::Enforce;
    state
        .inference_scheduler
        .configure(state.config.read().inference.clone());
    let base = start_gateway(state.clone()).await;

    let alice = signed_client(&state, "usr_alice");
    let bob = signed_client(&state, "usr_bob");
    let raw_http = Client::builder().no_proxy().build().unwrap();

    // 0. Fresh database starts with has_jobs == false and ready == false.
    let initial_status: RdDepartmentStatusView = alice
        .get(format!("{base}/api/rd-pipeline/status"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!initial_status.ready);

    // Non-admin Bob cannot bootstrap the standard R&D department.
    let bob_boot = bob
        .post(format!("{base}/api/rd-pipeline/bootstrap"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_boot.status(), StatusCode::FORBIDDEN);

    // 1. Alice bootstraps the 5-role standard R&D department & `rd_branch_delivery_gate` workflow.
    let booted: RdDepartmentStatusView = alice
        .post(format!("{base}/api/rd-pipeline/bootstrap"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(booted.ready);
    assert!(booted.workflow_registered);
    let dept_id = booted.department_id.clone().expect("department_id");
    let mirror = ea_gateway::rd_pipeline::mirror_path(dir.path(), &dept_id, "enterprise/core");
    let sha1 = commit(&mirror, "first");
    let sha2 = commit(&mirror, "unverified");
    let sha3 = commit(&mirror, "fixed");
    for job in ["ba", "dev", "qa", "secops", "sre"] {
        assert!(
            booted.active_jobs.iter().any(|j| j == job),
            "expected active job `{job}` in {:?}",
            booted.active_jobs
        );
    }

    // 2. Create a `@req-analyst` session and publish finalized v1 specification under `shared/specs/*`.
    let req_sess: Value = alice
        .post(format!("{base}/api/sessions"))
        .json(&json!({
            "agent_id": "agt_team_req_analyst",
            "title": "Bulk Employee Transfer Clarification"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let req_sid = req_sess["session_id"].as_str().unwrap().to_string();

    // Non-owner Bob cannot pin a spec from Alice's `@req-analyst` session.
    let bob_pin = bob
        .post(format!("{base}/api/sessions/{req_sid}/rd-specs/publish"))
        .json(&json!({
            "slug": "bulk-employee-transfer",
            "content": "# Unauthorized spec"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_pin.status(), StatusCode::FORBIDDEN);

    // Path outside `shared/specs/` is rejected with 400.
    let bad_path = alice
        .post(format!("{base}/api/sessions/{req_sid}/rd-specs/publish"))
        .json(&json!({
            "logical_path": "shared/notes/not-a-spec.md",
            "content": "# Wrong namespace"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_path.status(), StatusCode::BAD_REQUEST);

    let v1_spec_markdown = "# 员工批量调岗规格 (v1 Pinned Baseline)\n\
        ## 影响面清单 (Impact Map)\n\
        - crates/ea-gateway/src/admin_routes.rs\n\
        - crates/ea-gateway/src/departments.rs\n\
        ## 异常系矩阵 (Exception Matrix)\n\
        - 停用部门或重复工号：整批事务回滚并返回 HTTP 409 Conflict\n\
        ## 验收标准 (Acceptance Criteria)\n\
        - Given 调岗名单含停用部门 When 提交批量调岗请求 Then 整批回滚且无部分写入\n\
        - Given 合法员工名单 When 系统管理员提交 Then 部门成员原子更新并记录审计日志";

    let pinned_v1: PinnedSharedSpecView = alice
        .post(format!("{base}/api/sessions/{req_sid}/rd-specs/publish"))
        .json(&json!({
            "slug": "bulk-employee-transfer",
            "content": v1_spec_markdown
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pinned_v1.path, "shared/specs/bulk-employee-transfer.md");
    assert_eq!(pinned_v1.version, 1);
    assert_eq!(
        pinned_v1.sections,
        vec!["impact_map", "exception_matrix", "acceptance_criteria"]
    );
    assert_eq!(pinned_v1.acceptance_criteria.len(), 2);
    let linked_task_id = pinned_v1.task_id.clone().expect("linked task_state task_id");
    assert!(linked_task_id.starts_with("tsk_"));

    // Verify `tasks.sqlite3` inside the session directory physically pinned v1 + extracted acceptance criteria!
    let sess_dir = dir.path().join("sessions").join(&req_sid);
    let scope = serde_json::to_string(&(false, "usr_alice")).unwrap();
    let persisted_specs = list_pinned_specs_in_session_dir(&sess_dir, &scope).unwrap();
    assert_eq!(persisted_specs.len(), 1);
    assert_eq!(persisted_specs[0].0, linked_task_id);
    assert_eq!(persisted_specs[0].1.version, 1);
    assert_eq!(persisted_specs[0].2.len(), 2);

    // Publish a later v2 iteration on the same path (`expected_version: 1`) to verify v1 immutability!
    let v2_spec_markdown = "# 员工批量调岗规格 (v2 Future Draft - DO NOT CONSUME FOR V1 PR)\n\
        ## 影响面清单\n- future_v2_module.rs\n\
        ## 异常系矩阵\n- v2 draft\n\
        ## 验收标准\n- Given v2 draft When tested Then skip";
    let pinned_v2: PinnedSharedSpecView = alice
        .post(format!("{base}/api/sessions/{req_sid}/rd-specs/publish"))
        .json(&json!({
            "logical_path": "shared/specs/bulk-employee-transfer.md",
            "content": v2_spec_markdown,
            "expected_version": 1
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pinned_v2.version, 2);
    assert_ne!(pinned_v2.digest, pinned_v1.digest);

    // 3. Configure Gitea Webhook HMAC secret + Mock Gitea PR write-back endpoint.
    let webhook_secret = "enterprise_gitea_hmac_secret_2026";
    alice
        .put(format!(
            "{base}/api/departments/{dept_id}/rd-pipeline/webhook-config"
        ))
        .json(&json!({
            "hmac_secret": webhook_secret,
            "gitea_base_url": gitea_base,
            "gitea_access_token": "gitea_test_bot_token",
            "default_owner": "enterprise",
            "auto_post_pr_review": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    // 4. Negative checks: bad HMAC signature (401), protected `main` push (ignored), and direct `main` run (400).
    let pr_opened_body = serde_json::to_vec(&json!({
        "action": "opened",
        "number": 42,
        "repository": { "full_name": "enterprise/core" },
        "pull_request": {
            "number": 42,
            "html_url": "http://gitea.local/enterprise/core/pulls/42",
            "body": "Implements shared/specs/bulk-employee-transfer.md@v1 on isolated bot branch.",
            "head": {
                "ref": "bot/dev-engineer/bulk-transfer",
                "sha": sha1
            },
            "base": { "ref": "main" }
        }
    }))
    .unwrap();

    let bad_sig_resp = raw_http
        .post(format!("{base}/api/webhooks/gitea/{dept_id}?wait=true"))
        .header("content-type", "application/json")
        .header("x-gitea-event", "pull_request")
        .header("x-gitea-delivery", "deliv_bad_sig")
        .header("x-gitea-signature", "deadbeef0000")
        .body(pr_opened_body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(bad_sig_resp.status(), StatusCode::UNAUTHORIZED);

    let main_push_body = serde_json::to_vec(&json!({
        "ref": "refs/heads/main",
        "after": "9999999988888888777777776666666655555555",
        "repository": { "full_name": "enterprise/core" }
    }))
    .unwrap();
    let main_push_sig = compute_hmac_sha256_hex(webhook_secret.as_bytes(), &main_push_body);
    let main_push_resp: Value = raw_http
        .post(format!("{base}/api/webhooks/gitea/{dept_id}?wait=true"))
        .header("content-type", "application/json")
        .header("x-gitea-event", "push")
        .header("x-gitea-delivery", "deliv_main_push")
        .header("x-gitea-signature", main_push_sig)
        .body(main_push_body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(main_push_resp["ignored"], true);
    assert_eq!(main_push_resp["reason"], "protected_or_deleted_ref");

    let direct_protected_err = alice
        .post(format!("{base}/api/departments/{dept_id}/rd-pipeline/runs"))
        .json(&json!({
            "repo": "enterprise/core",
            "branch": "main",
            "target_commit_sha": sha1
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(direct_protected_err.status(), StatusCode::BAD_REQUEST);

    // 5. Blocking Gate Run via Gitea PR Webhook (`@secops` rejects missing RBAC check -> `changes_requested`).
    mock_llm.secops_block_next.store(true, Ordering::SeqCst);
    let pr_opened_sig = compute_hmac_sha256_hex(webhook_secret.as_bytes(), &pr_opened_body);
    let blocked_hook: Value = raw_http
        .post(format!("{base}/api/webhooks/gitea/{dept_id}?wait=true"))
        .header("content-type", "application/json")
        .header("x-gitea-event", "pull_request")
        .header("x-gitea-delivery", "deliv_pr42_round1")
        .header("x-gitea-signature", &pr_opened_sig)
        .body(pr_opened_body.clone())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let blocked_run: RdPipelineRunView =
        serde_json::from_value(blocked_hook["pipeline"].clone()).unwrap();
    assert_eq!(blocked_run.verdict, "changes_requested", "{blocked_run:?}");
    assert_eq!(blocked_run.gitea_sync_status, "synced");
    let telemetry = &blocked_run.telemetry;
    assert!(
        telemetry.tool_io_ms > 0 && telemetry.llm_decode_ms > 0,
        "{telemetry:?}"
    );
    assert_eq!(telemetry.verification_token_share_pct, Some(100));
    assert_eq!(telemetry.reasoning_token_share_pct, Some(25));
    assert_eq!(telemetry.kv_cache_hit_pct, Some(50));
    let department_status: RdDepartmentStatusView = alice
        .get(format!(
            "{base}/api/departments/{dept_id}/rd-pipeline/status"
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        &department_status
            .recent_runs
            .iter()
            .find(|r| r.pipeline_id == blocked_run.pipeline_id)
            .unwrap()
            .telemetry,
        telemetry
    );
    let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    assert_eq!(db.query_row("SELECT count(*) FROM shared_findings f JOIN rd_pipeline_runs p
            ON p.target_commit_sha=f.target_commit_sha AND p.repo=f.repo AND f.department_id=p.department_id
            WHERE p.workflow_run_id=? AND f.file_path='tests/slow.js' AND length(f.tool_digest)=64",
            [&blocked_run.workflow_run_id],|r|r.get::<_,i64>(0)).unwrap(),1);
    let slots = |id: &str| {
        db.prepare("SELECT step_key FROM workflow_step_ledger WHERE workflow_run_id=? AND job_code IN ('qa','secops') ORDER BY job_code").unwrap()
        .query_map([id],|r|r.get::<_,String>(0)).unwrap().collect::<Result<Vec<_>,_>>().unwrap()
    };
    assert_eq!(
        slots(&blocked_run.workflow_run_id),
        [
            "qa_gate:qa:independent_qa_gate:0",
            "secops_gate:secops:secops_audit_gate:1"
        ]
    );
    assert_eq!(
        blocked_run.gitea_review_event.as_deref(),
        Some("REQUEST_CHANGES")
    );
    // Confirm `@qa-verifier` consumed exact pinned v1 (NOT v2)!
    assert_eq!(
        blocked_run.pinned_spec.as_ref().map(|s| s.version),
        Some(1)
    );
    assert_eq!(*mock_llm.qa_read_versions.lock(), vec![1]);
    assert!(
        mock_llm.qa_read_contents.lock()[0].contains("v1 Pinned Baseline"),
        "QA must read immutable v1 content, never v2 draft"
    );
    // Confirm independent QA bot is strictly distinct from Dev bot!
    let qa_stage = blocked_run
        .stages
        .iter()
        .find(|s| s.stage_id == "qa_gate")
        .unwrap();
    let sec_stage = blocked_run
        .stages
        .iter()
        .find(|s| s.stage_id == "secops_gate")
        .unwrap();
    assert_eq!(qa_stage.agent_id.as_deref(), Some("agt_team_qa_verifier"));
    assert_eq!(qa_stage.status, "passed");
    assert!(qa_stage.verified_evidence);
    assert_eq!(sec_stage.agent_id.as_deref(), Some("agt_team_secops"));
    assert_eq!(sec_stage.status, "blocked");

    // Verify Mock Gitea received `failure` commit status + `REQUEST_CHANGES` PR #42 review!
    assert_eq!(gitea_rec.commit_statuses.lock().len(), 1);
    assert_eq!(
        gitea_rec.commit_statuses.lock()[0].3["state"],
        "failure"
    );
    assert_eq!(gitea_rec.pr_reviews.lock().len(), 1);
    assert_eq!(gitea_rec.pr_reviews.lock()[0].2, 42);
    assert_eq!(gitea_rec.pr_reviews.lock()[0].4["event"], "REQUEST_CHANGES");

    // 6. Replay exact same `X-Gitea-Delivery` -> deduplicated with 0 extra LLM or Gitea calls!
    let calls_before_replay = mock_llm.llm_calls.load(Ordering::SeqCst);
    let replay_hook: Value = raw_http
        .post(format!("{base}/api/webhooks/gitea/{dept_id}?wait=true"))
        .header("content-type", "application/json")
        .header("x-gitea-event", "pull_request")
        .header("x-gitea-delivery", "deliv_pr42_round1")
        .header("x-gitea-signature", &pr_opened_sig)
        .body(pr_opened_body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(replay_hook["deduplicated"], true);
    assert_eq!(mock_llm.llm_calls.load(Ordering::SeqCst), calls_before_replay);
    assert_eq!(gitea_rec.pr_reviews.lock().len(), 1);

    // 7. Anti-self-attestation guard: if QA model claims `approved: true` with ZERO tool calls,
    //    server-side ledger verification refuses `ready_for_merge` and marks `needs_review`!
    mock_llm.secops_block_next.store(false, Ordering::SeqCst);
    mock_llm.qa_skip_tools_next.store(true, Ordering::SeqCst);
    let unverified_run: RdPipelineRunView = bob
        .post(format!("{base}/api/departments/{dept_id}/rd-pipeline/runs"))
        .json(&json!({
            "repo": "enterprise/core",
            "branch": "bot/dev-engineer/bulk-transfer",
            "target_commit_sha": sha2,
            "spec_path": "shared/specs/bulk-employee-transfer.md",
            "spec_version": 1
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        unverified_run.verdict, "needs_review",
        "Tool-free QA narration must never achieve ready_for_merge"
    );

    // 8. Synchronized PR #42 after Dev fixes RBAC -> QA + SecOps both pass with verified tool evidence -> `ready_for_merge` + Gitea `APPROVED`!
    mock_llm.qa_skip_tools_next.store(false, Ordering::SeqCst);
    let pr_sync_body = serde_json::to_vec(&json!({
        "action": "synchronized",
        "number": 42,
        "repository": { "full_name": "enterprise/core" },
        "pull_request": {
            "number": 42,
            "html_url": "http://gitea.local/enterprise/core/pulls/42",
            "body": "Added SystemAdmin RBAC check per shared/specs/bulk-employee-transfer.md@v1.",
            "head": {
                "ref": "bot/dev-engineer/bulk-transfer",
                "sha": sha3
            },
            "base": { "ref": "main" }
        }
    }))
    .unwrap();
    let pr_sync_sig = compute_hmac_sha256_hex(webhook_secret.as_bytes(), &pr_sync_body);
    let passed_hook: Value = raw_http
        .post(format!("{base}/api/webhooks/gitea/{dept_id}?wait=true"))
        .header("content-type", "application/json")
        .header("x-gitea-event", "pull_request")
        .header("x-gitea-delivery", "deliv_pr42_round2")
        .header("x-gitea-signature", pr_sync_sig)
        .body(pr_sync_body)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    let passed_run: RdPipelineRunView =
        serde_json::from_value(passed_hook["pipeline"].clone()).unwrap();
    assert_eq!(
        slots(&passed_run.workflow_run_id),
        slots(&blocked_run.workflow_run_id)
    );
    assert_eq!(passed_run.verdict, "ready_for_merge", "{passed_run:?}");
    assert_eq!(passed_run.gitea_sync_status, "synced");
    assert_eq!(passed_run.gitea_review_event.as_deref(), Some("APPROVED"));
    assert!(
        passed_run
            .stages
            .iter()
            .all(|s| s.status == "passed"),
        "expected all 5 stages passed: {:?}",
        passed_run.stages
    );

    // Verify Mock Gitea recorded passing commit status (`success`) and `APPROVED` PR #42 review!
    let statuses = gitea_rec.commit_statuses.lock();
    let latest_status = statuses.last().unwrap();
    assert_eq!(latest_status.2, sha3);
    assert_eq!(latest_status.3["state"], "success");

    let reviews = gitea_rec.pr_reviews.lock();
    let latest_review = reviews.last().unwrap();
    assert_eq!(latest_review.2, 42);
    assert_eq!(latest_review.4["event"], "APPROVED");
    let review_md = latest_review.4["body"].as_str().unwrap_or("");
    assert!(review_md.contains("READY FOR MERGE"));
    assert!(review_md.contains("shared/specs/bulk-employee-transfer.md"));
    drop(reviews);
    drop(statuses);

    // 3A-03. Prove the server checked detached trees and rechecks persisted evidence on reload.
    let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    let rows = db
        .prepare("SELECT session_id,target_sha FROM rd_gate_sessions WHERE workflow_run_id=?")
        .unwrap()
        .query_map([&passed_run.workflow_run_id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows.len(), 2);
    for (id, sha) in rows {
        let meta = state.session_store.get(&id).unwrap().unwrap();
        assert_eq!(
            std::fs::read_to_string(meta.cwd.join(".git/HEAD"))
                .unwrap()
                .trim(),
            sha
        );
        assert_eq!(sha, sha3);
        assert_eq!(
            std::fs::read_to_string(meta.cwd.join("fixture.txt")).unwrap(),
            "fixed"
        );
    }
    assert!(
        mock_llm
            .requests
            .lock()
            .iter()
            .all(|r| !r["tools"].to_string().to_lowercase().contains("gitea"))
    );
    assert!(
        mock_llm
            .requests
            .lock()
            .iter()
            .any(|r| r["messages"].to_string().contains("secret_findings"))
    );
    // 3B-01. Duplicate citations cannot supply a second independent sign-off.
    let saved:String=db.query_row("SELECT evidence_json FROM workflow_step_ledger WHERE workflow_run_id=? AND job_code='secops'",
        [&passed_run.workflow_run_id],|r|r.get(0)).unwrap();
    db.execute("UPDATE workflow_step_ledger SET evidence_json=(SELECT evidence_json FROM workflow_step_ledger WHERE workflow_run_id=?1 AND job_code='qa')
        WHERE workflow_run_id=?1 AND job_code='secops'",[&passed_run.workflow_run_id]).unwrap();
    let duplicate: RdDepartmentStatusView = alice
        .get(format!("{base}/api/rd-pipeline/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        duplicate
            .recent_runs
            .iter()
            .find(|v| v.pipeline_id == passed_run.pipeline_id)
            .unwrap()
            .verdict,
        "needs_review"
    );
    db.execute("UPDATE workflow_step_ledger SET evidence_json=? WHERE workflow_run_id=? AND job_code='secops'",
        rusqlite::params![saved,passed_run.workflow_run_id]).unwrap();
    assert_eq!(db.execute("UPDATE workflow_step_ledger SET evidence_json=json_set(evidence_json,'$.verification.engineering.head_commit',?) WHERE workflow_run_id=? AND job_code='qa'",
        rusqlite::params![sha1,passed_run.workflow_run_id]).unwrap(),1);
    let refreshed: RdDepartmentStatusView = alice
        .get(format!("{base}/api/rd-pipeline/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let drifted = refreshed
        .recent_runs
        .iter()
        .find(|r| r.pipeline_id == passed_run.pipeline_id)
        .unwrap();
    assert_eq!(drifted.verdict, "needs_review");
    assert!(drifted.stages.iter().any(|s| s.job_code == "qa"
        && s.status == "needs_review"
        && s.findings.iter().any(|v| v == "commit_sha_mismatch")));
}

struct LocalGate {
    _data: tempfile::TempDir,
    state: Arc<GatewayState>,
    db: rusqlite::Connection,
    llm: Arc<Phase2GateMockState>,
    remote: Arc<MockGiteaRecorder>,
    endpoint: String,
    hook: String,
    mirror: std::path::PathBuf,
}

impl LocalGate {
    const KEY: &'static str = "test_fixture_credential_for_local_signed_events";
    async fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let llm = Arc::new(Phase2GateMockState::default());
        let remote = Arc::new(MockGiteaRecorder::default());
        let endpoint = start_mock_gitea_server(remote.clone()).await;
        let state = GatewayState::initialize(data.path().into(), None).unwrap();
        state.config.write().provider = ProviderConfig {
            base_url: start_phase2_mock_llm(llm.clone()).await,
            ..ProviderConfig::mac_studio_qwen_template()
        };
        state
            .inference_scheduler
            .configure(ea_protocol::InferenceConfig {
                max_in_flight: 1,
                ..Default::default()
            });
        let base = start_gateway(state.clone()).await;
        let actor = state.agent_store.resolve_principal("usr_alice");
        let dept = ea_gateway::rd_pipeline::bootstrap_standard_rd_department(&state, &actor, None)
            .unwrap();
        signed_client(&state,"usr_alice").put(format!("{base}/api/departments/{dept}/rd-pipeline/webhook-config"))
            .json(&json!({"hmac_secret":Self::KEY,"gitea_base_url":endpoint,"gitea_access_token":"gitea_test_bot_token"}))
            .send().await.unwrap().error_for_status().unwrap();
        let mirror = ea_gateway::rd_pipeline::mirror_path(data.path(), &dept, "example/local");
        let db = rusqlite::Connection::open(data.path().join("enterprise_agent.db")).unwrap();
        Self {
            _data: data,
            state,
            db,
            llm,
            remote,
            endpoint,
            hook: format!("{base}/api/webhooks/gitea/{dept}"),
            mirror,
        }
    }

    async fn post(&self, id: &str, sha: &str, wait: bool) -> Value {
        let body = serde_json::to_vec(
            &json!({"action":"synchronized","number":123,"repository":{"full_name":"example/local"},
            "pull_request":{"head":{"ref":"bot/test","sha":sha}}}),
        )
        .unwrap();
        Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("{}?wait={wait}", self.hook))
            .header("content-type", "application/json")
            .header("x-gitea-event", "pull_request")
            .header("x-gitea-delivery", id)
            .header(
                "x-gitea-signature",
                compute_hmac_sha256_hex(Self::KEY.as_bytes(), &body),
            )
            .body(body)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
}

// 3A-03. The first webhook has a real inference slot when its successor arrives.
#[tokio::test]
async fn supersede_active_pr_before_the_second_snapshot_enters_inference() {
    let f = LocalGate::new().await;
    let sha1 = commit(&f.mirror, "baseline");
    let sha2 = commit(&f.mirror, "-----BEGIN PRIVATE KEY-----");
    f.llm.hold.store(true, Ordering::SeqCst);
    let first = f.post("first", &sha1, false).await;
    tokio::time::timeout(std::time::Duration::from_secs(30), f.llm.started.notified())
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let (next, retry) = tokio::join!(f.post("next", &sha2, true), f.post("next", &sha2, true));
    let (next, retry) = if next["deduplicated"] == true {
        (retry, next)
    } else {
        (next, retry)
    };
    assert_eq!(retry["deduplicated"], true);
    assert_eq!(next["pipeline"]["verdict"], "changes_requested", "{next}");
    assert_eq!(f.llm.llm_calls.load(Ordering::SeqCst), 1);
    let (verdict,workflow,run):(String,String,String)=f.db.query_row(
        "SELECT p.verdict,w.state,r.state FROM rd_pipeline_runs p JOIN workflow_runs w USING(workflow_run_id)
         JOIN rd_gate_sessions s USING(workflow_run_id) JOIN task_runs r USING(session_id) WHERE p.pipeline_id=?",
        [first["pipeline_id"].as_str().unwrap()],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(
        (verdict.as_str(), workflow.as_str(), run.as_str()),
        ("superseded", "cancelled", "cancelled")
    );
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while f.state.inference_scheduler.snapshot().running > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    f.llm.release.notify_waiters();
    assert_eq!(f.remote.commit_statuses.lock().len(), 1);
    assert_eq!(f.remote.commit_statuses.lock()[0].2, sha2);
    assert_eq!(f.remote.pr_reviews.lock().len(), 1);
}

// 3A-03/04. Occupy all general connector permits with real slow reads.
// The deterministic rejection must still publish both receipts and survive restart.
#[tokio::test]
async fn offline_precheck_and_reserved_gitea_lane_survive_rate_limits_and_reopen() {
    let f = LocalGate::new().await;
    f.remote.burst.store(true, Ordering::SeqCst);
    let leak = commit(&f.mirror, "-----BEGIN PRIVATE KEY-----");
    let mut readers = vec![];
    for _ in 0..3 {
        let client =
            ea_mcp::builtins::gitea::GiteaConnectorClient::new(&f.endpoint, "fixture", "example")
                .unwrap();
        readers.push(tokio::spawn(async move { client.profile().await }));
    }
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while f.remote.reads.load(Ordering::SeqCst) < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        f.post("leak", &leak, true),
    )
    .await
    .unwrap();
    assert_eq!(out["pipeline"]["verdict"], "changes_requested", "{out}");
    assert_eq!(out["pipeline"]["gitea_sync_status"], "synced");
    assert_eq!(f.remote.status_attempts.load(Ordering::SeqCst), 3);
    assert_eq!(f.remote.review_attempts.load(Ordering::SeqCst), 2);
    f.remote.release_reads.notify_waiters();
    for reader in readers {
        assert!(reader.await.unwrap().is_err());
    }
    let missing = f
        .post("missing", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", true)
        .await;
    assert_eq!(missing["pipeline"]["verdict"], "needs_review");
    assert!(
        missing["pipeline"]["stages"]
            .to_string()
            .contains("missing_target_commit")
    );
    std::fs::write(
        f.mirror.join("package.json"),
        r#"{"dependencies":{"minimist":"1.2.0"}}"#,
    )
    .unwrap();
    let vuln = commit(&f.mirror, "updated");
    let critical = f.post("critical", &vuln, true).await;
    assert_eq!(
        critical["pipeline"]["verdict"], "changes_requested",
        "{critical}"
    );
    assert_eq!(f.llm.llm_calls.load(Ordering::SeqCst), 0);
    let db = rusqlite::Connection::open(f._data.path().join("enterprise_agent.db")).unwrap();
    let rows:i64=db.query_row("SELECT count(*) FROM workflow_step_ledger WHERE job_code='pregate' AND tokens_used=0 AND status='needs_review'",[],|r|r.get(0)).unwrap();
    assert_eq!(rows, 3);
    let reopened = GatewayState::initialize(f._data.path().into(), None).unwrap();
    let id = out["pipeline"]["workflow_run_id"].as_str().unwrap();
    let wf = reopened.workflows.get_workflow_run(id).unwrap().unwrap();
    assert_eq!(wf["state"], "needs_review");
    assert!(!wf.to_string().contains("BEGIN PRIVATE KEY"));
}
