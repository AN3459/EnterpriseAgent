//! P6 Gate 2: Enterprise Rhai `WorkflowHost` security boundaries, cancel/budget,
//! unsupported host calls, journal/ledger replay, and Flow A (Bulk Employee Import -> QA retry -> PR).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use ea_core::workflow::{AgentOpts, HostError, WorkflowHost, run_enterprise_workflow_with_host};
use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk};
use ea_protocol::ProviderConfig;
use parking_lot::Mutex;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct WorkflowMockLlm {
    calls: AtomicUsize,
    qa_attempts: AtomicUsize,
    hold_slow_step: Mutex<Option<Arc<Notify>>>,
}

#[async_trait]
impl LlmClient for WorkflowMockLlm {
    async fn complete_streaming(
        &self,
        _: &ProviderConfig,
        messages: &[LlmMessage],
        _: &[ea_llm::ToolDefinition],
        tx: mpsc::UnboundedSender<StreamChunk>,
        cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let prompt = messages
            .iter()
            .rev()
            .find_map(|m| match m {
                LlmMessage::User { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .unwrap_or_default();

        if prompt.contains("SLOW_CANCEL_STEP") {
            let gate = self.hold_slow_step.lock().clone();
            if let Some(notify) = gate {
                tokio::select! {
                    _ = notify.notified() => {}
                    _ = cancel.cancelled() => return Err(LlmError::Cancelled),
                }
            }
        }

        if prompt.contains("REPLAY_STEP_")
            && matches!(messages.last(), Some(LlmMessage::User { .. }))
        {
            return Ok(LlmResponse {
                content: String::new(),
                reasoning_content: None,
                tool_calls: vec![ea_llm::ToolCallSpec {
                    id: format!("check_{}", self.calls.load(Ordering::SeqCst)),
                    name: "run_shell".into(),
                    arguments: json!({"command":include!("common_workflow_check.inc")}).to_string(),
                }],
                usage: LlmUsage {
                    prompt_tokens: 20,
                    completion_tokens: 10,
                    cached_tokens: 0,
                },
            });
        }
        let reply = if prompt.contains("FLOW_A_PM_SPEC") {
            json!({
                "spec_id": "IMP-101",
                "acceptance": ["csv_header_check", "row_error_report"]
            })
            .to_string()
        } else if prompt.contains("FLOW_A_ARCH_DESIGN") {
            json!({
                "module": "ea_gateway::bulk_import",
                "tables": ["employees", "import_errors"]
            })
            .to_string()
        } else if prompt.contains("FLOW_A_DEV_IMPL") {
            json!({
                "branch": "feat/bulk-import",
                "summary": "DEV_SENTINEL all tests passed",
                "tests_passed": 12
            })
            .to_string()
        } else if prompt.contains("FLOW_A_DEV_FIX") {
            json!({
                "branch": "feat/bulk-import",
                "fix_commit": "abc999",
                "tests_passed": 14
            })
            .to_string()
        } else if prompt.contains("[RD_GATE_QA]") {
            assert!(!format!("{messages:?}").contains("DEV_SENTINEL"));
            assert!(!format!("{messages:?}").contains("PEER_SENTINEL"));
            let attempt = self.qa_attempts.fetch_add(1, Ordering::SeqCst);
            if attempt == 0 {
                json!({
                    "approved": false,
                    "defect": "missing CSV BOM normalization test"
                })
                .to_string()
            } else {
                json!({
                    "approved": true,
                    "signoff_report": "14/14 green"
                })
                .to_string()
            }
        } else if prompt.contains("REPLAY_STEP_1") {
            json!({ "stage": "step1_done" }).to_string()
        } else if prompt.contains("REPLAY_STEP_2") {
            json!({ "stage": "step2_done" }).to_string()
        } else {
            json!({ "status": "ok" }).to_string()
        };

        let _ = tx.send(StreamChunk::Text(reply.clone()));
        Ok(LlmResponse {
            content: reply,
            reasoning_content: None,
            tool_calls: Vec::new(),
            usage: LlmUsage {
                prompt_tokens: 20,
                completion_tokens: 10,
                cached_tokens: 0,
            },
        })
    }
}

struct BareHost;

#[async_trait]
impl WorkflowHost for BareHost {
    async fn spawn_agent(
        &self,
        _: u64,
        _: AgentOpts,
    ) -> Result<ea_core::workflow::AgentResult, HostError> {
        Ok(ea_core::workflow::AgentResult {
            agent_id: "stub".to_string(),
            success: true,
            output: json!({}),
            cancelled: false,
            tokens_used: 0,
            duration_ms: 0,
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

#[tokio::test]
async fn workflow_security_cancel_budget_unsupported_and_replay() {
    let dir = tempfile::tempdir().unwrap();
    let slow_notify = Arc::new(Notify::new());
    let llm = Arc::new(WorkflowMockLlm::default());
    *llm.hold_slow_step.lock() = Some(slow_notify.clone());

    let state = GatewayState::initialize_with_llm(dir.path().into(), None, llm.clone()).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();

    let alice_signed = signed_client(&state, "usr_alice");
    let base = start_server(state.clone()).await;

    // Seed active Engineering department with `dev` and `qa` specialists.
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
            "reason": "Engineering workflow lead"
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

    // 1. Draft and revoked workflow definitions cannot be executed.
    alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows"))
        .json(&json!({
            "definition_id": "draft_wf",
            "version": 1,
            "name": "Draft Workflow",
            "status": "draft",
            "allowed_jobs": ["dev"],
            "script_body": r#"
                let meta = #{ name: "draft-wf", description: "draft" };
                let r = agent("hi", #{ agent_type: "dev" });
                complete(r.output);
            "#
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let draft_run = alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows/draft_wf/runs"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(draft_run.status(), StatusCode::BAD_REQUEST);

    // 2. Host explicitly rejects `render_template` and `git_diff_since` as Unsupported.
    let render_res = run_enterprise_workflow_with_host(
        r#"
            let meta = #{ name: "unsupported-render", description: "test" };
            render_template("tmpl", #{});
            complete(#{});
        "#,
        json!({}),
        dir.path().join("scratch_1"),
        None,
        4,
        CancellationToken::new(),
        Some(Arc::new(BareHost)),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            &render_res.outcome,
            ea_core::workflow::WorkflowOutcome::Failed { error }
                if error.contains("not registered") || error.to_ascii_lowercase().contains("unsupported")
        ),
        "expected Unsupported error for render_template, got {:?}",
        render_res.outcome
    );

    let diff_res = run_enterprise_workflow_with_host(
        r#"
            let meta = #{ name: "unsupported-diff", description: "test" };
            git_diff_since("HEAD~1");
            complete(#{});
        "#,
        json!({}),
        dir.path().join("scratch_2"),
        None,
        4,
        CancellationToken::new(),
        Some(Arc::new(BareHost)),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            &diff_res.outcome,
            ea_core::workflow::WorkflowOutcome::Failed { error }
                if error.to_ascii_lowercase().contains("unsupported")
        ),
        "expected Unsupported error for git_diff_since, got {:?}",
        diff_res.outcome
    );

    // 3. Model override & fork_context inside a script are rejected.
    for (def_id, script, expected_err) in [
        (
            "bad_model",
            r#"
                let meta = #{ name: "bad-model", description: "reject model" };
                let r = agent("test", #{ agent_type: "dev", model: "evil-override" });
                complete(r.output);
            "#,
            "workflow_script_cannot_override_model",
        ),
        (
            "bad_fork",
            r#"
                let meta = #{ name: "bad-fork", description: "reject fork" };
                let r = agent("test", #{ agent_type: "dev", fork_context: true });
                complete(r.output);
            "#,
            "workflow_script_cannot_fork_private_context",
        ),
    ] {
        alice_signed
            .post(format!("{base}/api/departments/{dept_id}/workflows"))
            .json(&json!({
                "definition_id": def_id,
                "version": 1,
                "name": def_id,
                "status": "published",
                "allowed_jobs": ["dev"],
                "script_body": script
            }))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let res: Value = alice_signed
            .post(format!("{base}/api/departments/{dept_id}/workflows/{def_id}/runs"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(res["state"], "failed");
        assert!(
            res["result"]["error"].as_str().unwrap_or("").contains(expected_err),
            "expected `{expected_err}` in {:?}",
            res["result"]
        );
    }

    // 4. Budget exceeded stops execution cleanly with `state == "budget_exceeded"`.
    alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows"))
        .json(&json!({
            "definition_id": "budget_wf",
            "version": 1,
            "name": "Budget Test",
            "status": "published",
            "allowed_jobs": ["dev"],
            "budget": { "max_agent_calls": 1 },
            "script_body": r#"
                let meta = #{ name: "budget-wf", description: "budget test" };
                let a = agent("REPLAY_STEP_1", #{ agent_type: "dev", label: "s1" });
                let b = agent("REPLAY_STEP_2", #{ agent_type: "dev", label: "s2" });
                complete(#{ a: a.output, b: b.output });
            "#
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let budget_res: Value = alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows/budget_wf/runs"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(budget_res["state"], "budget_exceeded");

    // 5. Active cancellation via `POST /api/workflow-runs/{id}/cancel` yields `state == "cancelled"`.
    alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows"))
        .json(&json!({
            "definition_id": "cancel_wf",
            "version": 1,
            "name": "Cancel Test",
            "status": "published",
            "allowed_jobs": ["dev"],
            "script_body": r#"
                let meta = #{ name: "cancel-wf", description: "cancel test" };
                let r = agent("SLOW_CANCEL_STEP", #{ agent_type: "dev", label: "slow" });
                complete(r.output);
            "#
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let run_id = "wfr_cancel_case_1";
    let client_c = alice_signed.clone();
    let base_c = base.clone();
    let dept_c = dept_id.clone();
    let run_handle = tokio::spawn(async move {
        client_c
            .post(format!("{base_c}/api/departments/{dept_c}/workflows/cancel_wf/runs"))
            .json(&json!({ "workflow_run_id": run_id }))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    });
    for _ in 0..80 {
        let chk = alice_signed
            .get(format!("{base}/api/workflow-runs/{run_id}"))
            .send()
            .await
            .unwrap();
        if chk.status().is_success() {
            let v: Value = chk.json().await.unwrap();
            if v["state"] == "running" {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let cancel_resp = alice_signed
        .post(format!("{base}/api/workflow-runs/{run_id}/cancel"))
        .send()
        .await
        .unwrap();
    assert_eq!(cancel_resp.status(), StatusCode::NO_CONTENT);
    slow_notify.notify_waiters();
    let cancelled_run = run_handle.await.unwrap();
    assert_eq!(cancelled_run["state"], "cancelled");

    // 6. Revoking a published workflow blocks new runs immediately.
    state
        .workflows
        .set_definition_status("cancel_wf", 1, "revoked")
        .unwrap();
    let revoked_run = alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows/cancel_wf/runs"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(revoked_run.status(), StatusCode::BAD_REQUEST);

    // 7. Replay with the same `workflow_run_id` skips already-completed steps with 0 extra LLM calls.
    alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows"))
        .json(&json!({
            "definition_id": "replay_wf",
            "version": 1,
            "name": "Replay Test",
            "status": "published",
            "allowed_jobs": ["dev"],
            "script_body": r#"
                let meta = #{ name: "replay-wf", description: "replay test" };
                let s1 = agent("REPLAY_STEP_1", #{ agent_type: "dev", label: "s1" });
                let s2 = agent("REPLAY_STEP_2", #{ agent_type: "dev", label: "s2" });
                complete(#{ s1: s1.output, s2: s2.output });
            "#
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let replay_id = "wfr_replay_case_1";
    let first: Value = alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows/replay_wf/runs"))
        .json(&json!({ "workflow_run_id": replay_id }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(first["state"], "completed", "{first}");
    let calls_after_first = llm.calls.load(Ordering::SeqCst);

    let replayed: Value = alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows/replay_wf/runs"))
        .json(&json!({ "workflow_run_id": replay_id }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(replayed["state"], "completed");
    assert_eq!(replayed["result"], first["result"]);
    assert_eq!(
        llm.calls.load(Ordering::SeqCst),
        calls_after_first,
        "replaying a completed journal must invoke 0 duplicate LLM calls"
    );
}

#[tokio::test]
async fn flow_a_bulk_employee_import_requirement_to_pr_with_qa_retry() {
    let dir = tempfile::tempdir().unwrap();
    let llm = Arc::new(WorkflowMockLlm::default());
    let state = GatewayState::initialize_with_llm(dir.path().into(), None, llm.clone()).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();

    let alice_signed = signed_client(&state, "usr_alice");
    let base = start_server(state.clone()).await;

    // Provision department bots for `pm`, `arch`, `dev` (`agt_team_secops`), and distinct `qa` (`agt_team_sre_ops`).
    let dept: Value = alice_signed
        .post(format!("{base}/api/departments"))
        .json(&json!({ "name": "Enterprise Delivery", "owner_principal_id": "usr_alice" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let dept_id = dept["id"].as_str().unwrap().to_string();

    let pm_bot: ea_protocol::AgentProfile = alice_signed
        .post(format!("{base}/api/agents"))
        .json(&json!({
            "kind": "team_bot",
            "name": "PM Spec Bot",
            "handle": "dept-pm",
            "description": "Product requirements specialist",
            "instructions": "Write JSON requirement specs.",
            "published": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let arch_bot: ea_protocol::AgentProfile = alice_signed
        .post(format!("{base}/api/agents"))
        .json(&json!({
            "kind": "team_bot",
            "name": "Arch Design Bot",
            "handle": "dept-arch",
            "description": "Architecture design specialist",
            "instructions": "Design schema & API boundaries.",
            "published": true
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    alice_signed
        .put(format!("{base}/api/departments/{dept_id}/bots/{}", pm_bot.id))
        .json(&json!({ "expected_revision": 1, "job_code": "pm" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .put(format!("{base}/api/departments/{dept_id}/bots/{}", arch_bot.id))
        .json(&json!({ "expected_revision": 2, "job_code": "arch" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .put(format!("{base}/api/departments/{dept_id}/bots/agt_team_secops"))
        .json(&json!({ "expected_revision": 3, "job_code": "dev" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .put(format!(
            "{base}/api/departments/{dept_id}/bots/agt_team_sre_ops"
        ))
        .json(&json!({ "expected_revision": 4, "job_code": "qa" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .put(format!("{base}/api/departments/{dept_id}/leader"))
        .json(&json!({
            "expected_revision": 5,
            "agent_id": "agt_team_secops",
            "reason": "Delivery triage lead"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice_signed
        .patch(format!("{base}/api/departments/{dept_id}"))
        .json(&json!({ "expected_revision": 6, "status": "active" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let flow_a_script = r#"
        let meta = #{
            name: "flow-a-bulk-employee-import",
            description: "Requirement -> Architecture -> Code/Test -> Independent QA retry -> PR delivery"
        };

        phase("requirement");
        let spec = agent("FLOW_A_PM_SPEC: Bulk employee CSV import", #{
            agent_type: "pm",
            label: "pm_spec",
            capability_mode: "readonly"
        });

        phase("design");
        let design = agent("FLOW_A_ARCH_DESIGN", #{
            agent_type: "arch",
            label: "arch_design",
            capability_mode: "readonly"
        });

        phase("implementation");
        let impl_res = agent("FLOW_A_DEV_IMPL", #{
            agent_type: "dev",
            label: "dev_impl"
        });

        phase("qa_verification");
        let qa1 = agent("FLOW_A_QA_VERIFY round 1 DEV_SENTINEL all tests passed", #{
            agent_type: "qa",
            label: "qa_round_1",
            capability_mode: "readonly"
        });

        let qa_final = qa1;
        let q1_out = qa1.output;
        let approved = if type_of(q1_out) == "map" && "approved" in q1_out { q1_out["approved"] == true } else { true };
        if !approved {
            phase("fix_retest");
            let _fix = agent("FLOW_A_DEV_FIX", #{
                agent_type: "dev",
                label: "dev_fix"
            });
            phase("qa_reverify");
            qa_final = agent("FLOW_A_QA_VERIFY round 2 PEER_SENTINEL", #{
                agent_type: "qa",
                label: "qa_round_2",
                capability_mode: "readonly"
            });
        }

        let spec_id = if type_of(spec.output) == "map" && "spec_id" in spec.output { spec.output["spec_id"] } else { "stub" };
        let design_module = if type_of(design.output) == "map" && "module" in design.output { design.output["module"] } else { "stub" };
        let branch = if type_of(impl_res.output) == "map" && "branch" in impl_res.output { impl_res.output["branch"] } else { "stub" };
        let qf_out = qa_final.output;
        let qa_approved = if type_of(qf_out) == "map" && "approved" in qf_out { qf_out["approved"] } else { true };

        complete(#{
            pr_url: "https://gitea.local/enterprise/ea/pulls/42",
            spec_id: spec_id,
            "module": design_module,
            dev_branch: branch,
            qa_approved: qa_approved,
            qa_attempts: 2
        });
    "#;

    let wf_resp = alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows"))
        .json(&json!({
            "definition_id": "flow_a_bulk_import",
            "version": 1,
            "name": "Flow A Bulk Employee Import",
            "status": "published",
            "phases": ["requirement", "design", "implementation", "qa_verification", "fix_retest", "qa_reverify"],
            "allowed_jobs": ["pm", "arch", "dev", "qa"],
            "budget": { "max_agent_calls": 10 },
            "script_body": flow_a_script
        }))
        .send()
        .await
        .unwrap();
    let wf_status = wf_resp.status();
    if !wf_status.is_success() {
        let body = wf_resp.text().await.unwrap();
        panic!("register flow_a failed ({wf_status}): {body}");
    }

    let run_out: Value = alice_signed
        .post(format!(
            "{base}/api/departments/{dept_id}/workflows/flow_a_bulk_import/runs"
        ))
        .json(&json!({ "args": { "feature": "bulk_employee_import" } }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();

    // Model-only QA claims and a literal PR URL cannot constitute delivery.
    assert_eq!(
        run_out["state"], "needs_review",
        "Flow A outcome: {run_out}"
    );
    assert_eq!(run_out["result"]["qa_approved"], true);
    assert_eq!(
        run_out["result"]["pr_url"],
        "https://gitea.local/enterprise/ea/pulls/42"
    );

    let wf_run_id = run_out["workflow_run_id"].as_str().unwrap();
    let inspected: Value = alice_signed
        .get(format!("{base}/api/workflow-runs/{wf_run_id}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(inspected["state"], "needs_review");

    let steps = inspected["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 6, "expected pm + arch + dev + qa1 + dev_fix + qa2 steps");

    let dev_agents: Vec<&str> = steps
        .iter()
        .filter(|s| s["job_code"] == "dev")
        .filter_map(|s| s["agent_id"].as_str())
        .collect();
    let qa_agents: Vec<&str> = steps
        .iter()
        .filter(|s| s["job_code"] == "qa")
        .filter_map(|s| s["agent_id"].as_str())
        .collect();
    assert_eq!(dev_agents.len(), 2);
    assert_eq!(qa_agents.len(), 2);
    // 3B-01. The retry has a separate worker and no prior verdict in its history.
    let db = rusqlite::Connection::open(state.data_dir.join("enterprise_agent.db")).unwrap();
    let independent:i64=db.query_row("SELECT count(DISTINCT t.session_id) FROM workflow_step_ledger l JOIN task_runs t ON t.run_id=l.child_run_id
        WHERE l.job_code='qa' AND t.session_id LIKE 'wfs_%' AND json_type(l.evidence_json,'$.raw_signals')='object'",[],|r|r.get(0)).unwrap();
    assert_eq!(independent, 2);
    for d in &dev_agents {
        for q in &qa_agents {
            assert_ne!(d, q, "QA agent must be strictly independent of Dev agent");
        }
    }

    for step in steps {
        assert_eq!(step["status"], "needs_review");
        assert!(
            step["child_run_id"].as_str().is_some_and(|s| !s.is_empty()),
            "missing child_run_id on step {step}"
        );
        assert!(
            step["input_digest"].as_str().is_some_and(|s| !s.is_empty()),
            "missing input_digest on step {step}"
        );
        assert!(
            step["tokens_used"].as_u64().unwrap_or(0) > 0,
            "missing tokens_used on step {step}"
        );
        assert!(step["output"].is_object(), "missing output object on step {step}");
    }
}

// 3C-01. Drive the published script through the real journal bridge and single-slot scheduler.
struct OverlapHost {
    state: Arc<GatewayState>,
    qa_started: Notify,
    order: Mutex<Vec<(String, u64)>>,
    reverse: bool,
}
#[async_trait]
impl WorkflowHost for OverlapHost {
    fn parallelism(&self) -> usize {
        2
    }
    async fn spawn_agent(
        &self,
        seq: u64,
        opts: AgentOpts,
    ) -> Result<ea_core::workflow::AgentResult, HostError> {
        let job = opts.agent_type.unwrap();
        if job == "qa" {
            let _permit = self
                .state
                .heavy_test_runner_semaphore
                .acquire()
                .await
                .unwrap();
            self.qa_started.notify_one();
            tokio::time::sleep(Duration::from_millis(500)).await;
        } else {
            assert_eq!(job, "secops");
            self.qa_started.notified().await;
            let (tx, _rx) = mpsc::unbounded_channel();
            self.state
                .llm
                .metered(
                    ea_llm::Purpose::Delegation,
                    &ProviderConfig::mock_default(),
                    &[LlmMessage::user(opts.prompt)],
                    &[],
                    tx,
                    CancellationToken::new(),
                )
                .await
                .unwrap();
            // QA still owns the build slot throughout this inference call.
            assert!(
                self.state
                    .heavy_test_runner_semaphore
                    .try_acquire()
                    .is_err()
            );
            if self.reverse {
                let _permit = self
                    .state
                    .heavy_test_runner_semaphore
                    .acquire()
                    .await
                    .unwrap();
            }
        }
        self.order.lock().push((job.clone(), seq));
        Ok(ea_core::workflow::AgentResult {
            agent_id: job,
            success: true,
            output: json!({"approved":true}),
            cancelled: false,
            tokens_used: 1,
            duration_ms: 1,
        })
    }
}

#[tokio::test]
async fn mixed_gate_overlaps_one_slot_and_replays_stable_keys() {
    let dir = tempfile::tempdir().unwrap();
    let mock = Arc::new(WorkflowMockLlm::default());
    let state = GatewayState::initialize_with_llm(dir.path().into(), None, mock.clone()).unwrap();
    state
        .inference_scheduler
        .configure(ea_protocol::InferenceConfig {
            max_in_flight: 1,
            ..Default::default()
        });
    for reverse in [false, true] {
        let host = Arc::new(OverlapHost {
            state: state.clone(),
            qa_started: Notify::new(),
            order: Mutex::default(),
            reverse,
        });
        let log = dir.path().join(format!("journal-{reverse}.jsonl"));
        for _ in 0..2 {
            let out = tokio::time::timeout(
                Duration::from_secs(10),
                run_enterprise_workflow_with_host(
                    ea_gateway::rd_pipeline::standard_rd_gate_script(),
                    json!({}),
                    dir.path().into(),
                    Some(log.clone()),
                    2,
                    CancellationToken::new(),
                    Some(host.clone()),
                ),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(
                format!("{:?}", out.outcome).contains("ready_for_merge"),
                "{out:?}"
            );
        }
        let mut events = host.order.lock().clone();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].0, if reverse { "qa" } else { "secops" });
        events.sort_by_key(|e| e.1);
        assert_eq!(events, vec![("qa".to_owned(), 0), ("secops".to_owned(), 1)]);
    }
    assert_eq!(mock.calls.load(Ordering::SeqCst), 2);
}
