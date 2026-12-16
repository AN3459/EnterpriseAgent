//! P6 Gate 3: Department workflow-bound routines, 0-pending-work noop,
//! trigger deduplication, unapproved `rhai:` rejection, and Flow B OSS maintenance idempotency.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk};
use ea_protocol::{AgentMode, ProviderConfig, RoutineTrigger};
use ea_scheduler::RoutineExecutor;
use reqwest::Client;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct RoutineMockLlm {
    calls: AtomicUsize,
}

#[async_trait]
impl LlmClient for RoutineMockLlm {
    async fn complete_streaming(
        &self,
        _: &ProviderConfig,
        messages: &[LlmMessage],
        _: &[ea_llm::ToolDefinition],
        tx: mpsc::UnboundedSender<StreamChunk>,
        _: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let call_num = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let prompt = messages
            .iter()
            .rev()
            .find_map(|m| match m {
                LlmMessage::User { content, .. } => Some(content.as_str()),
                _ => None,
            })
            .unwrap_or_default();

        let local = prompt.contains("LOCAL_CHECK");
        if local && matches!(messages.last(), Some(LlmMessage::User { .. })) {
            return Ok(LlmResponse {
                content: String::new(),
                reasoning_content: None,
                tool_calls: vec![ea_llm::ToolCallSpec {
                    id: format!("check_{call_num}"),
                    name: "run_shell".into(),
                    arguments: json!({"command":include!("common_workflow_check.inc")}).to_string(),
                }],
                usage: LlmUsage {
                    prompt_tokens: 18,
                    completion_tokens: 9,
                    cached_tokens: 0,
                },
            });
        }
        let reply = if prompt.contains("FLOW_B_MAINT_PATCH") {
            let status = if prompt.contains("PASS_2") {
                "pr_verified"
            } else {
                "pr_opened"
            };
            let mut output = json!({
                "items": [
                    {
                        "project_id": "proj_alpha",
                        "advisory_id": "GHSA-1111-alpha",
                        "package_name": "openssl",
                        "status": status,
                        "pr_ref": format!("https://gitea.local/oss/proj_alpha/pulls/{call_num}")
                    },
                    {
                        "project_id": "proj_beta",
                        "advisory_id": "CVE-2026-2222",
                        "package_name": "serde_yaml",
                        "status": status,
                        "pr_ref": format!("https://gitea.local/oss/proj_beta/pulls/{call_num}")
                    }
                ],
                "summary": "2 projects checked; 2 advisories updated"
            });
            if local && !prompt.contains("FORGED") {
                for item in output["items"].as_array_mut().unwrap() {
                    item.as_object_mut().unwrap().remove("pr_ref");
                    item["status"] = json!("checked");
                }
            }
            output.to_string()
        } else {
            json!({ "ok": true }).to_string()
        };

        let _ = tx.send(StreamChunk::Text(reply.clone()));
        Ok(LlmResponse {
            content: reply,
            reasoning_content: None,
            tool_calls: Vec::new(),
            usage: LlmUsage {
                prompt_tokens: 18,
                completion_tokens: 9,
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

async fn seed_maintenance_dept(alice: &Client, base: &str) -> String {
    let dept: Value = alice
        .post(format!("{base}/api/departments"))
        .json(&json!({ "name": "OSS Maintainers", "owner_principal_id": "usr_alice" }))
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
        .json(&json!({ "expected_revision": 1, "job_code": "secops" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice
        .put(format!("{base}/api/departments/{dept_id}/leader"))
        .json(&json!({
            "expected_revision": 2,
            "agent_id": "agt_team_sec_fixer",
            "reason": "OSS triage lead"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    alice
        .patch(format!("{base}/api/departments/{dept_id}"))
        .json(&json!({ "expected_revision": 3, "status": "active" }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    dept_id
}

#[tokio::test]
async fn routine_zero_pending_noop_and_trigger_dedup() {
    let dir = tempfile::tempdir().unwrap();
    let llm = Arc::new(RoutineMockLlm::default());
    let state = GatewayState::initialize_with_llm(dir.path().into(), None, llm.clone()).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();

    let alice_signed = signed_client(&state, "usr_alice");
    let base = start_server(state.clone()).await;
    let dept_id = seed_maintenance_dept(&alice_signed, &base).await;

    alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows"))
        .json(&json!({
            "definition_id": "oss_nightly_scan",
            "version": 1,
            "name": "OSS Nightly Scan",
            "status": "published",
            "allowed_jobs": ["secops"],
            "script_body": r#"
                let meta = #{ name: "oss-nightly-scan", description: "nightly maintenance scan" };
                let r = agent("FLOW_B_MAINT_PATCH", #{
                    agent_type: "secops",
                    label: "scan_patch"
                });
                let out = r.output;
                let items = if type_of(out) == "map" && "items" in out { out["items"] } else { [] };
                let summary = if type_of(out) == "map" && "summary" in out { out["summary"] } else { "" };
                complete(#{ maintenance_items: items, summary: summary });
            "#
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let routine = state
        .scheduler
        .create_full(
            "Nightly Advisory Check".to_string(),
            std::env::temp_dir(),
            "Run scheduled dependency check".to_string(),
            AgentMode::Execute,
            RoutineTrigger::Interval { seconds: 3600 },
            false,
            Some("agt_team_sec_fixer".to_string()),
            Some("usr_alice".to_string()),
            None,
            true,
        )
        .unwrap();

    alice_signed
        .post(format!("{base}/api/routines/{}/bind-workflow", routine.id))
        .json(&json!({
            "department_id": dept_id,
            "definition_id": "oss_nightly_scan",
            "definition_version": 1,
            "agent_id": "agt_team_sec_fixer"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    // 1. Zero pending advisories -> `completed`, 0 LLM calls, `last_session_id == None`.
    let wf_noop_id = state
        .execute_routine(
            routine.clone(),
            Some(r#"{"advisories":[]}"#.to_string()),
            "manual:noop_check",
        )
        .await
        .unwrap();
    assert_eq!(llm.calls.load(Ordering::SeqCst), 0);
    let noop_run = state.workflows.get_workflow_run(&wf_noop_id).unwrap().unwrap();
    assert_eq!(noop_run["state"], "completed");
    assert_eq!(noop_run["result"]["no_pending_work"], true);
    let stored = state.scheduler.get(&routine.id).unwrap().unwrap();
    assert_eq!(stored.last_status.as_deref(), Some("completed"));
    assert_eq!(stored.last_session_id, None);

    // 2. Advisory source unavailable -> `needs_review` (`incomplete_check`), 0 LLM calls.
    let wf_unavail_id = state
        .execute_routine(
            routine.clone(),
            Some(r#"{"source_unavailable":true}"#.to_string()),
            "manual:unavail_check",
        )
        .await
        .unwrap();
    assert_eq!(llm.calls.load(Ordering::SeqCst), 0);
    let unavail_run = state
        .workflows
        .get_workflow_run(&wf_unavail_id)
        .unwrap()
        .unwrap();
    assert_eq!(unavail_run["state"], "needs_review");
    assert_eq!(unavail_run["result"]["incomplete_check"], true);

    // 3. Duplicate `schedule:...` key across timer and manual triggers deduplicates to 1 workflow run.
    let first = state
        .execute_routine(
            routine.clone(),
            Some(r#"{"advisories":[{"id":"CVE-1"}]}"#.to_string()),
            "schedule:daily:2026-12-13",
        )
        .await
        .unwrap();
    let calls_after_first = llm.calls.load(Ordering::SeqCst);
    assert!(calls_after_first >= 1);

    let second = state
        .execute_routine(
            routine.clone(),
            Some(r#"{"advisories":[{"id":"CVE-1"}]}"#.to_string()),
            "schedule:daily:2026-12-13",
        )
        .await
        .unwrap();
    assert!(
        second.starts_with("deduped:"),
        "expected deduped response, got {second} (first was {first})"
    );
    assert_eq!(llm.calls.load(Ordering::SeqCst), calls_after_first);
}

#[tokio::test]
async fn flow_b_oss_scheduled_maintenance_two_projects_and_idempotent_prs() {
    let dir = tempfile::tempdir().unwrap();
    let llm = Arc::new(RoutineMockLlm::default());
    let state = GatewayState::initialize_with_llm(dir.path().into(), None, llm.clone()).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();

    let alice_signed = signed_client(&state, "usr_alice");
    let base = start_server(state.clone()).await;
    let dept_id = seed_maintenance_dept(&alice_signed, &base).await;

    // 1. Unapproved inline `rhai:` script prompt on an unbound routine must be rejected before spawning any session.
    let unapproved = state
        .scheduler
        .create_full(
            "Inline Rhai Blocked".to_string(),
            std::env::temp_dir(),
            "rhai: agent(#{ agent_type: \"secops\", prompt: \"hack\" })".to_string(),
            AgentMode::Execute,
            RoutineTrigger::Interval { seconds: 3600 },
            false,
            Some("agt_team_sec_fixer".to_string()),
            Some("usr_alice".to_string()),
            None,
            true,
        )
        .unwrap();
    let err = state
        .execute_routine(unapproved, None, "manual:inline")
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("unapproved_rhai_script"),
        "expected unapproved_rhai_script rejection, got {err}"
    );
    assert_eq!(llm.calls.load(Ordering::SeqCst), 0);

    // 2. Bind approved workflow for Flow B 2-project OSS maintenance.
    alice_signed
        .post(format!("{base}/api/departments/{dept_id}/workflows"))
        .json(&json!({
            "definition_id": "flow_b_oss_maint",
            "version": 1,
            "name": "Flow B OSS Maintenance",
            "status": "published",
            "allowed_jobs": ["secops"],
            "script_body": r#"
                let meta = #{ name: "flow-b-oss-maint", description: "2-project advisory maintenance" };
                let pass = if "pass" in args { args["pass"] } else { "PASS_1" };
                let r = agent("FLOW_B_MAINT_PATCH " + pass, #{
                    agent_type: "secops",
                    label: "patch_2_projects"
                });
                let out = r.output;
                let items = if type_of(out) == "map" && "items" in out { out["items"] } else { [] };
                let summary = if type_of(out) == "map" && "summary" in out { out["summary"] } else { "" };
                complete(#{
                    maintenance_items: items,
                    summary: summary
                });
            "#
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let maint_routine = state
        .scheduler
        .create_full(
            "OSS 2-Project Maintenance".to_string(),
            std::env::temp_dir(),
            "Maintain OSS repos".to_string(),
            AgentMode::Execute,
            RoutineTrigger::Interval { seconds: 3600 },
            false,
            Some("agt_team_sec_fixer".to_string()),
            Some("usr_alice".to_string()),
            None,
            true,
        )
        .unwrap();

    alice_signed
        .post(format!(
            "{base}/api/routines/{}/bind-workflow",
            maint_routine.id
        ))
        .json(&json!({
            "department_id": dept_id,
            "definition_id": "flow_b_oss_maint",
            "definition_version": 1,
            "agent_id": "agt_team_sec_fixer"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    // A model-only PR claim must not create a delivery or any maintenance rows.
    let rejected = state
        .execute_routine(
            maint_routine.clone(),
            Some(r#"{"pass":"PASS_1"}"#.into()),
            "schedule:unverified",
        )
        .await
        .unwrap();
    assert_eq!(
        state
            .workflows
            .get_workflow_run(&rejected)
            .unwrap()
            .unwrap()["state"],
        "needs_review"
    );
    assert!(
        state
            .workflows
            .list_maintenance_items(&dept_id)
            .unwrap()
            .is_empty()
    );

    // Even a passing local test cannot verify a model-supplied remote PR URL.
    let forged = state
        .execute_routine(
            maint_routine.clone(),
            Some(r#"{"pass":"LOCAL_CHECK_FORGED"}"#.into()),
            "schedule:forged",
        )
        .await
        .unwrap();
    let run = state.workflows.get_workflow_run(&forged).unwrap().unwrap();
    assert_eq!(run["state"], "needs_review");
    assert!(
        state
            .workflows
            .list_maintenance_items(&dept_id)
            .unwrap()
            .is_empty()
    );
    let preview: Vec<Value> = alice_signed
        .get(format!("{base}/api/routines?agent_id=agt_team_sec_fixer"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let plan = preview
        .iter()
        .find(|r| r["id"] == maint_routine.id)
        .unwrap();
    assert!(plan["timezone"].as_str().unwrap().starts_with("UTC"));
    assert!(plan["budget"]["output_tokens"].as_u64().unwrap() > 0);
    assert_eq!(plan["dry_run"]["workflow"], "flow_b_oss_maint v1");

    // A local test can complete the check, but cannot supply a PR receipt.
    let run1_id = state
        .execute_routine(
            maint_routine.clone(),
            Some(r#"{"pass":"LOCAL_CHECK_1"}"#.to_string()),
            "schedule:weekly:2026-w50",
        )
        .await
        .unwrap();
    let run1 = state.workflows.get_workflow_run(&run1_id).unwrap().unwrap();
    assert_eq!(run1["state"], "completed");

    let items_pass1: Vec<Value> = alice_signed
        .get(format!("{base}/api/departments/{dept_id}/maintenance-items"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(items_pass1.len(), 2);
    assert!(
        items_pass1
            .iter()
            .all(|item| item["status"] == "checked" && item["pr_ref"].is_null())
    );
    // Running the same checks again must preserve both item keys.
    let run2_id = state
        .execute_routine(
            maint_routine,
            Some(r#"{"pass":"LOCAL_CHECK_2"}"#.to_string()),
            "schedule:weekly:2026-w51",
        )
        .await
        .unwrap();
    let run2 = state.workflows.get_workflow_run(&run2_id).unwrap().unwrap();
    assert_eq!(run2["state"], "completed");

    let checked = state.workflows.list_maintenance_items(&dept_id).unwrap();
    assert_eq!(checked.len(), 2);
    assert!(checked.iter().all(|row| row.pr_ref.is_none()));
}

#[tokio::test]
async fn maintenance_store_preserves_original_refs_on_status_change() {
    // Storage contract only. Fixture references never count as delivery evidence.
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().into(), None).unwrap();
    let alice_signed = signed_client(&state, "usr_alice");
    let base = start_server(state.clone()).await;
    let dept_id = seed_maintenance_dept(&alice_signed, &base).await;
    let write = |number: u8, status: &str| {
        for (project, advisory, package) in [
            ("proj_alpha", "GHSA-1111-alpha", "openssl"),
            ("proj_beta", "CVE-2026-2222", "serde_yaml"),
        ] {
            state
                .workflows
                .upsert_maintenance_item(
                    &dept_id,
                    project,
                    advisory,
                    package,
                    status,
                    None,
                    Some(&format!("https://fixture.invalid/{project}/pulls/{number}")),
                    None,
                )
                .unwrap();
        }
    };
    write(1, "pr_opened");
    let items_pass1: Vec<Value> = alice_signed
        .get(format!(
            "{base}/api/departments/{dept_id}/maintenance-items"
        ))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(items_pass1.len(), 2);
    let initial_pr_alpha = items_pass1
        .iter()
        .find(|i| i["project_id"] == "proj_alpha")
        .unwrap()["pr_ref"]
        .as_str()
        .unwrap()
        .to_string();
    let initial_pr_beta = items_pass1
        .iter()
        .find(|i| i["project_id"] == "proj_beta")
        .unwrap()["pr_ref"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(initial_pr_alpha.contains("pulls/1"));
    assert!(initial_pr_beta.contains("pulls/1"));

    write(2, "pr_verified");
    let items_pass2: Vec<Value> = alice_signed
        .get(format!("{base}/api/departments/{dept_id}/maintenance-items"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(items_pass2.len(), 2, "must not duplicate maintenance items across reruns");
    for item in &items_pass2 {
        assert_eq!(item["status"], "pr_verified");
    }
    assert_eq!(
        items_pass2
            .iter()
            .find(|i| i["project_id"] == "proj_alpha")
            .unwrap()["pr_ref"]
            .as_str()
            .unwrap(),
        initial_pr_alpha
    );
    assert_eq!(
        items_pass2
            .iter()
            .find(|i| i["project_id"] == "proj_beta")
            .unwrap()["pr_ref"]
            .as_str()
            .unwrap(),
        initial_pr_beta
    );
}
