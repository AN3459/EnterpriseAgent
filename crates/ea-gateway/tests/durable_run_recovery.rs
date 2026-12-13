//! A real process exits without dropping the runtime or unwinding queued work.
use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk};
use ea_protocol::{ProviderConfig, SessionMeta};
use reqwest::Client;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
const ENV: &str = "EA_TEST_DURABLE_EXIT_DIR";
struct Probe(PathBuf);
#[async_trait::async_trait]
impl LlmClient for Probe {
    async fn complete_streaming(
        &self,
        provider: &ProviderConfig,
        messages: &[LlmMessage],
        _: &[ea_llm::ToolDefinition],
        tx: mpsc::UnboundedSender<StreamChunk>,
        cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let prompt = messages
            .iter()
            .rev()
            .find_map(|m| {
                if let LlmMessage::User { content, .. } = m {
                    Some(content.as_str())
                } else {
                    None
                }
            })
            .unwrap();
        let tools_since_user = messages
            .iter()
            .rev()
            .take_while(|m| !matches!(m, LlmMessage::User { .. }))
            .filter(|m| matches!(m, LlmMessage::Tool { .. }))
            .count();
        if prompt.starts_with("exhaust quota") {
            return Err(LlmError::Budget("generation"));
        }
        if prompt.starts_with("bad response") {
            return Err(LlmError::Protocol("missing budget field".into()));
        }
        let has_line = |needle: &str| prompt.lines().any(|line| line.trim() == needle);
        if has_line("truncated output") {
            let _ = tx.send(StreamChunk::Text("cut off".into()));
            return Ok(LlmResponse {
                content: "cut off".into(),
                tool_calls: vec![],
                reasoning_content: None,
                usage: LlmUsage {
                    prompt_tokens: 10,
                    completion_tokens: u64::from(provider.max_output_tokens.max(1)),
                    cached_tokens: 0,
                },
            });
        }
        if has_line("eng verify pass") {
            if tools_since_user == 0 {
                return Ok(LlmResponse {
                    content: String::new(),
                    tool_calls: vec![ea_llm::ToolCallSpec {
                        id: "eng_patch".into(),
                        name: "apply_patch".into(),
                        arguments: json!({"patch":"*** Begin Patch\n*** Add File: eng.txt\n+ok\n*** End Patch"}).to_string(),
                    }],
                    reasoning_content: None,
                    usage: LlmUsage::default(),
                });
            }
            if tools_since_user == 1 {
                return Ok(LlmResponse {
                    content: String::new(),
                    tool_calls: vec![ea_llm::ToolCallSpec {
                        id: "eng_test".into(),
                        name: "run_shell".into(),
                        arguments: json!({"command": "echo ok # cargo test"}).to_string(),
                    }],
                    reasoning_content: None,
                    usage: LlmUsage::default(),
                });
            }
            let _ = tx.send(StreamChunk::Text("verified".into()));
            return Ok(LlmResponse {
                content: "verified".into(),
                tool_calls: vec![],
                reasoning_content: None,
                usage: LlmUsage::default(),
            });
        }
        if has_line("office write only") {
            if tools_since_user == 0 {
                return Ok(LlmResponse {
                    content: String::new(),
                    tool_calls: vec![ea_llm::ToolCallSpec {
                        id: "office_compose".into(),
                        name: "office_edit".into(),
                        arguments: json!({
                            "operation": "ppt_compose_from_template",
                            "template_id": "corporate_cobalt",
                            "output_path": "brief.pptx",
                            "slides": [{"layout": "cover", "title": "Quarterly briefing"}]
                        })
                        .to_string(),
                    }],
                    reasoning_content: None,
                    usage: LlmUsage::default(),
                });
            }
            let _ = tx.send(StreamChunk::Text("office done".into()));
            return Ok(LlmResponse {
                content: "office done".into(),
                tool_calls: vec![],
                reasoning_content: None,
                usage: LlmUsage::default(),
            });
        }
        if prompt.contains("patch once")
            && tools_since_user == 0
        {
            return Ok(LlmResponse{content:String::new(),tool_calls:vec![ea_llm::ToolCallSpec{
                id:"patch".into(),name:"apply_patch".into(),arguments:json!({"patch":"*** Begin Patch\n*** Add File: proof.txt\n+once\n*** End Patch"}).to_string()
            }], reasoning_content:None,usage:LlmUsage::default()});
        }
        // Live reminders can quote the interrupted prompt after the new input.
        // Match the submitted line, never a substring of a reminder.
        let key = messages
            .iter()
            .rev()
            .find_map(|message| {
                let LlmMessage::User { content, .. } = message else {
                    return None;
                };
                content.lines().find_map(|line| match line.trim() {
                    "hold until released" => Some("hold"),
                    "ordinary queued" => Some("ordinary"),
                    "resume once" => Some("second"),
                    "never replay" | "patch once never replay" => Some("first"),
                    _ => None,
                })
            })
            .unwrap_or("unexpected");
        use std::io::Write;
        writeln!(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.0.join("dispatches"))
                .unwrap(),
            "{key}"
        )
        .unwrap();
        if key == "hold" {
            while !self.0.join("release").exists() {
                tokio::select! {
                    _=cancel.cancelled()=>return Err(LlmError::Cancelled),
                    _=tokio::time::sleep(Duration::from_millis(10))=>{}
                }
            }
        }
        if key == "first" {
            cancel.cancelled().await;
            return Err(LlmError::Cancelled);
        }
        let _ = tx.send(StreamChunk::Text("done".into()));
        Ok(LlmResponse {
            content: "done".into(),
            tool_calls: vec![],
            reasoning_content: None,
            usage: LlmUsage::default(),
        })
    }
}
fn setup(dir: &Path, seed: bool) -> Arc<GatewayState> {
    let state =
        GatewayState::initialize_with_llm(dir.into(), None, Arc::new(Probe(dir.into()))).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    if dir.join("strict").exists() {
        state.config.write().provider.kind = ea_protocol::ProviderKind::OpenAiCompat;
        let mut agent = state
            .agent_store
            .get("agt_team_sec_fixer")
            .unwrap()
            .unwrap();
        agent.default_security = ea_protocol::SecurityPreset::StrictAsk;
        state.agent_store.upsert(&agent).unwrap();
    }
    if seed {
        let c = rusqlite::Connection::open(dir.join("enterprise_agent.db")).unwrap();
        c.execute_batch("INSERT INTO departments(id,name,owner_principal_id,created_at_ms,updated_at_ms)
 VALUES('eng','Engineering','usr_alice',1,1);
 INSERT INTO department_members(department_id,principal_id,role) VALUES('eng','usr_alice','admin'),('eng','usr_bob','member');
 INSERT INTO department_bots(agent_id,department_id,job_code) VALUES('agt_team_sec_fixer','eng','dev');
 UPDATE departments SET leader_agent_id='agt_team_sec_fixer',status='active' WHERE id='eng';").unwrap();
    }
    state
}
async fn start(dir: &Path, seed: bool) -> (String, Client, Client) {
    serve(setup(dir, seed)).await
}
async fn serve(state: Arc<GatewayState>) -> (String, Client, Client) {
    let client = |who: &str| {
        let token = state
            .agent_store
            .create_auth_session(who, false, "test")
            .unwrap()
            .session_token;
        let mut h = reqwest::header::HeaderMap::new();
        h.insert("x-ea-session-token", token.parse().unwrap());
        Client::builder().default_headers(h).build().unwrap()
    };
    let alice = client("usr_alice");
    let bob = client("usr_bob");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    let app = build_router(state);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (base, alice, bob)
}
async fn submit(
    client: &Client,
    base: &str,
    sid: &str,
    key: &str,
    text: &str,
) -> reqwest::Response {
    client.post(format!("{base}/sessions/{sid}/submit")).json(&json!({
 "id":uuid::Uuid::new_v4().to_string(),"session_id":sid,"op":{"type":"user_turn","client_turn_id":key,"prompt":text}
 })).send().await.unwrap()
}
async fn wait_state(client: &Client, base: &str, run: &str, expected: &str) -> Value {
    let mut last: Option<Value> = None;
    let res = tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let val: Value = client
                .get(format!("{base}/runs/{run}"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if val["state"] == expected {
                return val;
            }
            last = Some(val);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    match res {
        Ok(val) => val,
        Err(_) => panic!("wait_state timed out waiting for `{expected}` on `{run}`; last={last:?}"),
    }
}
#[tokio::test]
async fn crash_during_running_and_queued_turns() {
    if let Some(dir) = std::env::var_os(ENV) {
        let dir = PathBuf::from(dir);
        let (base, alice, bob) = start(&dir, true).await;
        let session: SessionMeta = alice
            .post(format!("{base}/agents/agt_team_sec_fixer/sessions"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let sid = &session.session_id;
        let first: Value = submit(&alice, &base, sid, "a", "never replay")
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let one = first["run_id"].as_str().unwrap();
        wait_state(&alice, &base, one, "running").await;
        tokio::time::timeout(Duration::from_secs(4), async {
            while !dir.join("dispatches").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await
            }
        })
        .await
        .unwrap();
        let steer = steer(&alice, &base, sid, "interrupt-note", "resume once", true)
            .await
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        let second: Value = submit(&alice, &base, sid, "b", "resume once")
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let two = second["run_id"].as_str().unwrap();
        assert_eq!(
            second,
            submit(&alice, &base, sid, "b", "resume once")
                .await
                .json::<Value>()
                .await
                .unwrap()
        );
        assert_eq!(
            submit(&alice, &base, sid, "b", "tampered").await.status(),
            409
        );
        assert_eq!(
            bob.get(format!("{base}/runs/{two}"))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        let third: Value = submit(&alice, &base, sid, "c", "cancel this")
            .await
            .json()
            .await
            .unwrap();
        let cancel = format!("{base}/runs/{}/cancel", third["run_id"].as_str().unwrap());
        for (revision, status) in [(9, 409), (1, 204), (1, 409)] {
            assert_eq!(
                alice
                    .post(&cancel)
                    .json(&json!({"expected_revision":revision}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                status
            );
        }
        let spoofed = alice.post(format!("{base}/sessions/{sid}/submit")).json(&json!({
            "id":"spoof","session_id":sid,
            "op":{"type":"user_turn","client_turn_id":"b","prompt":"resume once","initiator":"bot_delegation"}
        })).send().await.unwrap().error_for_status().unwrap().json::<Value>().await.unwrap();
        assert_eq!(spoofed["run_id"], two);
        let callback = submit(
            &alice,
            &base,
            sid,
            "callback-key",
            "must not recover as employee",
        )
        .await
        .json::<Value>()
        .await
        .unwrap();
        let internal = callback["run_id"].as_str().unwrap();
        let expired = submit(&alice, &base, sid, "d", "resume once")
            .await
            .json::<Value>()
            .await
            .unwrap();
        let four = expired["run_id"].as_str().unwrap();
        let db = rusqlite::Connection::open(dir.join("enterprise_agent.db")).unwrap();
        // Simulate a callback that was waiting for the same busy lane at exit.
        assert_eq!(
            db.execute(
                "UPDATE task_runs SET source='callback' WHERE run_id=? AND state='queued'",
                [internal]
            )
            .unwrap(),
            1
        );
        assert_eq!(
            db.execute(
                "UPDATE task_runs SET deadline=0 WHERE run_id=? AND state='queued'",
                [four]
            )
            .unwrap(),
            1
        );
        std::fs::write(
            dir.join("ids"),
            serde_json::to_vec(&json!([sid, one, two, four, internal, steer["run_id"]])).unwrap(),
        )
        .unwrap();
        std::process::exit(73)
    }
    let dir = tempfile::tempdir().unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "crash_during_running_and_queued_turns",
            "--nocapture",
        ])
        .env(ENV, dir.path())
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(73),
        "{} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let ids: Vec<String> =
        serde_json::from_slice(&std::fs::read(dir.path().join("ids")).unwrap()).unwrap();
    let (base, alice, _) = start(dir.path(), false).await;
    wait_state(&alice, &base, &ids[1], "needs_review").await;
    let final_state = wait_state(&alice, &base, &ids[2], "needs_review").await;
    assert_eq!(final_state["result"]["verified"], false);
    assert_eq!(final_state["result"]["failure"], "missing_verification");
    assert!(final_state["result"]["turn_id"].is_string());
    let steps: Vec<Value> = alice
        .get(format!("{base}/runs/{}/steps", ids[2]))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        steps
            .iter()
            .map(|s| s["state"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["queued", "running", "needs_review"]
    );
    assert_eq!(
        submit(&alice, &base, &ids[0], "b", "resume once")
            .await
            .json::<Value>()
            .await
            .unwrap()["run_id"],
        ids[2]
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("dispatches")).unwrap(),
        "first\nsecond\n"
    );
    let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    for table in ["task_runs", "queue_entries", "delivery_outbox"] {
        assert_eq!(
            db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            6
        );
    }
    let resume = |run: &str, revision: i64| {
        alice
            .post(format!("{base}/runs/{run}/resume"))
            .json(&json!({"request_key":"resume-key","expected_revision":revision}))
            .send()
    };
    let uncertain = wait_state(&alice, &base, &ids[5], "needs_review").await;
    assert_eq!(uncertain["link"], "uncertain");
    assert_eq!(uncertain["parent_run_id"], ids[1]);
    assert_eq!(resume(&ids[5], 2).await.unwrap().status(), 409);
    assert_eq!(resume(&ids[4], 2).await.unwrap().status(), 409);
    assert_eq!(
        wait_state(&alice, &base, &ids[4], "needs_review").await["revision"],
        2
    );
    assert_eq!(resume(&ids[1], 3).await.unwrap().status(), 409);
    assert_eq!(resume(&ids[3], 1).await.unwrap().status(), 409);
    assert_eq!(resume(&ids[3], 2).await.unwrap().status(), 202);
    assert_eq!(resume(&ids[3], 2).await.unwrap().status(), 202);
    assert_eq!(resume(&ids[3], 3).await.unwrap().status(), 409);
    assert_eq!(
        wait_state(&alice, &base, &ids[3], "needs_review").await["revision"],
        5
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("dispatches")).unwrap(),
        "first\nsecond\nsecond\n"
    );
}

async fn decision(client: &Client, base: &str, sid: &str, id: &str) -> u16 {
    client.post(format!("{base}/sessions/{sid}/submit")).json(&json!({
        "id":uuid::Uuid::new_v4().to_string(),"session_id":sid,"op":{"type":"approval_decision","approval_id":id,"decision":{"kind":"approve_once"}}
    })).send().await.unwrap().status().as_u16()
}

#[tokio::test]
async fn restart_at_approval_tool_and_outbox() {
    if let Some(dir) = std::env::var_os(ENV) {
        let dir = PathBuf::from(dir);
        let mode = std::fs::read_to_string(dir.join("strict")).unwrap();
        let (base, alice, bob) = start(&dir, true).await;
        let session: SessionMeta = alice
            .post(format!("{base}/agents/agt_team_sec_fixer/sessions"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let sid = &session.session_id;
        let run = submit(
            &alice,
            &base,
            sid,
            "patch",
            if mode == "tool" {
                "patch once never replay"
            } else {
                "patch once"
            },
        )
        .await
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        wait_state(&alice, &base, &run, "waiting_approval").await;
        let db = rusqlite::Connection::open(dir.join("enterprise_agent.db")).unwrap();
        let id: String = db
            .query_row(
                "SELECT approval_id FROM approval_requests WHERE status='pending'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        std::fs::write(
            dir.join("ids"),
            serde_json::to_vec(&json!([sid, run, id, session.cwd])).unwrap(),
        )
        .unwrap();
        assert_eq!(decision(&bob, &base, sid, &id).await, 403);
        if mode == "expired" {
            db.execute("UPDATE approval_requests SET deadline=0", [])
                .unwrap();
            assert_eq!(decision(&alice, &base, sid, &id).await, 403);
        } else if mode != "waiting" {
            let (a, b) = tokio::join!(
                decision(&alice, &base, sid, &id),
                decision(&alice, &base, sid, &id)
            );
            assert!(matches!((a, b), (200, 403) | (403, 200)), "{a} {b}");
            if mode == "tool" {
                tokio::time::timeout(Duration::from_secs(5), async {
                    while !dir.join("dispatches").exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
            } else {
                wait_state(&alice, &base, &run, "needs_review").await;
            }
        }
        std::process::exit(73)
    }
    for mode in ["waiting", "expired", "tool", "outbox"] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("strict"), mode).unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "restart_at_approval_tool_and_outbox",
                "--nocapture",
            ])
            .env(ENV, dir.path())
            .output()
            .unwrap();
        assert_eq!(
            result.status.code(),
            Some(73),
            "{mode} {} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        let ids: Vec<String> =
            serde_json::from_slice(&std::fs::read(dir.path().join("ids")).unwrap()).unwrap();
        let (base, alice, _) = start(dir.path(), false).await;
        let state = wait_state(&alice, &base, &ids[1], "needs_review").await;
        assert_eq!(
            state["result"]["turn_finished"].as_bool() == Some(true),
            mode == "outbox"
        );
        if mode == "outbox" {
            let tool = &state["result"]["tools"][0];
            assert_eq!(tool["tool"], "apply_patch");
            assert_eq!(tool["input_digest"].as_str().unwrap().len(), 64);
            assert_eq!(tool["output_digest"].as_str().unwrap().len(), 64);
            assert!(!state.to_string().contains("proof.txt"));
        }
        assert_eq!(decision(&alice, &base, &ids[0], &ids[2]).await, 403);
        let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
        let status: String = db
            .query_row("SELECT status FROM approval_requests", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            status,
            match mode {
                "waiting" => "invalidated",
                "expired" => "expired",
                _ => "approved",
            }
        );
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM delivery_outbox WHERE state='pending'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        let path = Path::new(&ids[3]).join("proof.txt");
        if status == "approved" {
            assert_eq!(std::fs::read_to_string(path).unwrap(), "once\n");
            assert_eq!(
                std::fs::read_to_string(dir.path().join("dispatches"))
                    .unwrap()
                    .lines()
                    .count(),
                1
            );
        } else {
            assert!(!path.exists());
        }
    }
}

#[tokio::test]
async fn external_acceptance_before_receipt() {
    use ea_protocol::{ExecutionContext, McpServerRecord, McpTransportSpec};
    let child = std::env::var_os(ENV);
    let tmp = tempfile::tempdir().unwrap();
    let dir = child.as_deref().map(Path::new).unwrap_or(tmp.path());
    if child.is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "external_acceptance_before_receipt",
                "--nocapture",
            ])
            .env(ENV, dir)
            .output()
            .unwrap();
        assert_eq!(
            result.status.code(),
            Some(73),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let state = GatewayState::initialize(dir.into(), None).unwrap();
    let path = dir.join("enterprise_agent.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    if child.is_some() {
        db.execute_batch("INSERT INTO departments(id,name,owner_principal_id,created_at_ms,updated_at_ms) VALUES('eng','Engineering','usr_alice',1,1);
        INSERT INTO department_members(department_id,principal_id,role) VALUES('eng','usr_alice','admin'),('eng','usr_bob','member');
        INSERT INTO department_bots(agent_id,department_id,job_code) VALUES('agt_team_sec_fixer','eng','dev');
        UPDATE departments SET leader_agent_id='agt_team_sec_fixer',status='active' WHERE id='eng';
        INSERT INTO projects VALUES('p','eng','usr_alice','repo1','active');
        INSERT INTO project_members VALUES('p','usr_bob','editor');").unwrap();
        ea_mcp::store::McpStore::open(&path)
            .unwrap()
            .save(&McpServerRecord {
                id: "dept_mock".into(),
                owner_agent_id: None,
                owner_department_id: Some("eng".into()),
                preset_id: Some("test".into()),
                account_identity: Some("service_ref".into()),
                name: "Mock".into(),
                enabled: true,
                spec: McpTransportSpec::Http {
                    url: "https://mock.invalid".into(),
                    headers: Default::default(),
                },
                created_at_ms: 1,
            })
            .unwrap();
        db.execute_batch("INSERT INTO service_identities(identity_id,department_id,provider,external_ref,display_label) VALUES('service','eng','test','service_ref','Service');
        INSERT INTO department_connectors(connector_id,identity_id,department_id,mcp_server_id) VALUES('conn','service','eng','dept_mock');
        INSERT INTO connector_ceiling VALUES('conn','update','repo1',1);
        INSERT INTO connector_grants(grant_id,connector_id,agent_id,action,resource_scope,approval_policy,expires_at_ms)
        VALUES('grant1','conn','agt_team_sec_fixer','update','repo1','required',9223372036854775807);").unwrap();
    }
    let headers = |who: &str| {
        let mut h = axum::http::HeaderMap::new();
        let token = state
            .agent_store
            .create_auth_session(who, false, "test")
            .unwrap()
            .session_token;
        h.insert("x-ea-session-token", token.parse().unwrap());
        h
    };
    let (alice, bob) = (headers("usr_alice"), headers("usr_bob"));
    let ctx = ExecutionContext {
        request_id: "effect1".into(),
        agent_id: "agt_team_sec_fixer".into(),
        task_id: "task1".into(),
        project_id: "p".into(),
        source: "human".into(),
        delegation_id: None,
        grant_id: "grant1".into(),
        action: "update".into(),
        resource: "repo1".into(),
        department_id: "eng".into(),
        connector_id: "conn".into(),
    };
    let args = json!({"value":"once"});
    let approval = state
        .approve_connector_action(&bob, &alice, &ctx, &args)
        .unwrap();
    let result = state
        .execute_connector_action(&bob, &ctx, args, Some(&approval), |_, _, _| async {
            use std::io::Write;
            writeln!(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join("external"))
                    .unwrap(),
                "accepted"
            )
            .unwrap();
            std::process::exit(73)
        })
        .await;
    assert!(result.is_err());
    assert_eq!(
        db.query_row(
            "SELECT status FROM connector_receipts WHERE request_id='effect1'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "unknown"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("external")).unwrap(),
        "accepted\n"
    );
}

#[tokio::test]
async fn expired_lease_fences_late_completion_and_unblocks_fifo() {
    let dir = tempfile::tempdir().unwrap();
    let (base, alice, _) = start(dir.path(), true).await;
    let session: SessionMeta = alice
        .post(format!("{base}/agents/agt_team_sec_fixer/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let first = submit(&alice, &base, &session.session_id, "a", "never replay")
        .await
        .json::<Value>()
        .await
        .unwrap();
    let id = first["run_id"].as_str().unwrap();
    wait_state(&alice, &base, id, "running").await;
    let next = submit(&alice, &base, &session.session_id, "b", "resume once")
        .await
        .json::<Value>()
        .await
        .unwrap();
    let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE queue_entries SET lease_until=0 WHERE run_id=? AND lease_owner IS NOT NULL",
            [id]
        )
        .unwrap(),
        1
    );
    wait_state(&alice, &base, id, "needs_review").await;
    wait_state(
        &alice,
        &base,
        next["run_id"].as_str().unwrap(),
        "needs_review",
    )
    .await;
    let state = wait_state(&alice, &base, id, "needs_review").await;
    assert_eq!(
        std::fs::read_to_string(dir.path().join("dispatches")).unwrap(),
        "first\nsecond\n"
    );
    assert!(state["result"].is_null());
    assert_eq!(state["revision"], 3);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM delivery_outbox WHERE run_id=?",
            [id],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}

async fn steer(
    client: &Client,
    base: &str,
    sid: &str,
    key: &str,
    text: &str,
    direct: bool,
) -> reqwest::Response {
    let op = if direct {
        json!({"type":"steer","message":text})
    } else {
        json!({"type":"user_turn","client_turn_id":key,"prompt":text,"delivery_mode":"steer"})
    };
    client
        .post(format!("{base}/sessions/{sid}/submit"))
        .json(&json!({
            "id":key,"session_id":sid,"op":op
        }))
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn steer_receipt_tracks_consumed_and_promoted_inputs() {
    for consumed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        if consumed {
            std::fs::write(dir.path().join("strict"), "approval").unwrap();
        }
        let (base, alice, bob) = start(dir.path(), true).await;
        let session: SessionMeta = alice
            .post(format!("{base}/agents/agt_team_sec_fixer/sessions"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let sid = &session.session_id;
        let parent = submit(
            &alice,
            &base,
            sid,
            "parent",
            if consumed {
                "patch once"
            } else {
                "hold until released"
            },
        )
        .await
        .json::<Value>()
        .await
        .unwrap();
        let id = parent["run_id"].as_str().unwrap();
        if consumed {
            wait_state(&alice, &base, id, "waiting_approval").await;
        } else {
            tokio::time::timeout(Duration::from_secs(6), async {
                while !dir.path().join("dispatches").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            submit(&alice, &base, sid, "ordinary", "ordinary queued")
                .await
                .error_for_status()
                .unwrap();
        }
        let note = steer(&alice, &base, sid, "note", "resume once", consumed)
            .await
            .error_for_status()
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        let child = note["run_id"].as_str().unwrap();
        assert_ne!(id, child);
        assert_eq!(
            wait_state(&alice, &base, child, "accepted").await["parent_run_id"],
            id
        );
        assert_eq!(
            bob.get(format!("{base}/runs/{child}"))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
        assert_eq!(
            steer(&alice, &base, sid, "note", "resume once", consumed)
                .await
                .json::<Value>()
                .await
                .unwrap(),
            note
        );
        assert_eq!(
            steer(&alice, &base, sid, "note", "changed", consumed)
                .await
                .status(),
            409
        );
        if consumed {
            let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
            let approval: String = db
                .query_row(
                    "SELECT approval_id FROM approval_requests WHERE status='pending'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(decision(&alice, &base, sid, &approval).await, 200);
        } else {
            std::fs::write(dir.path().join("release"), "").unwrap();
        }
        let settled = wait_state(&alice, &base, child, "needs_review").await;
        let original = wait_state(&alice, &base, id, "needs_review").await;
        assert_eq!(
            settled["link"],
            if consumed { "interjected" } else { "fallback" }
        );
        assert_eq!(
            settled["result"]["turn_id"] == original["result"]["turn_id"],
            consumed
        );
        assert_eq!(
            steer(&alice, &base, sid, "note", "resume once", consumed)
                .await
                .json::<Value>()
                .await
                .unwrap(),
            note
        );
        if !consumed {
            tokio::time::timeout(Duration::from_secs(4), async {
                while !std::fs::read_to_string(dir.path().join("dispatches"))
                    .unwrap()
                    .contains("ordinary")
                {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(dir.path().join("dispatches")).unwrap(),
            if consumed {
                "second\n"
            } else {
                "hold\nsecond\nordinary\n"
            }
        );
    }
}

#[tokio::test]
async fn task_thread_projects_durable_work_and_private_history() {
    let dir = tempfile::tempdir().unwrap();
    let (base, alice, bob) = start(dir.path(), true).await;
    let tasks = format!("{base}/agents/agt_team_sec_fixer/tasks");
    let task: Value = alice
        .post(&tasks)
        .json(&json!({"title":"Run history","initial_prompt":"hold until released"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(task["runtime_state"], "in_progress");
    let sid = task["thread_session_id"].as_str().unwrap();
    let history = format!("{base}/sessions/{sid}/runs");
    let read = |url: String| alice.get(url).send();
    let initial: Vec<Value> = read(history.clone())
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(initial.len(), 1);
    assert_eq!(initial[0]["task_id"], task["task_id"]);
    let first = initial[0]["run_id"].as_str().unwrap();
    wait_state(&alice, &base, first, "running").await;
    let second = submit(&alice, &base, sid, "two", "resume once")
        .await
        .json::<Value>()
        .await
        .unwrap();
    let id = second["run_id"].as_str().unwrap();
    let rows: Vec<Value> = read(history.clone()).await.unwrap().json().await.unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["run_id"], id);
    assert_eq!(rows[0]["state"], "queued");
    assert!(!json!(rows).to_string().contains("resume once"));
    let prev: Vec<Value> = read(format!("{history}?before={id}"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(prev.len(), 1);
    assert_eq!(prev[0]["run_id"], first);
    assert_eq!(bob.get(&history).send().await.unwrap().status(), 404);
    std::fs::write(dir.path().join("release"), "").unwrap();
    wait_state(&alice, &base, id, "needs_review").await;
    let open: Vec<Value> = read(tasks.clone()).await.unwrap().json().await.unwrap();
    assert_eq!(open[0]["status"], "open");
    assert_eq!(open[0]["runtime_state"], "blocked");
    let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    db.execute(
        "DELETE FROM department_members WHERE principal_id='usr_alice'",
        [],
    )
    .unwrap();
    assert_eq!(read(history).await.unwrap().status(), 404);
    assert_eq!(
        read(format!("{base}/runs/{id}")).await.unwrap().status(),
        404
    );
}

// A single-thread runtime cannot schedule the admission driver between the
// synchronous submission and process exit. No test-only production hooks.
#[tokio::test(flavor = "current_thread")]
async fn exit_after_admission_before_first_dispatch() {
    if let Some(dir) = std::env::var_os(ENV) {
        let dir = PathBuf::from(dir);
        let state = setup(&dir, true);
        let meta = state
            .create_session_for_agent(
                None,
                None,
                None,
                None,
                None,
                Some("agt_team_sec_fixer".into()),
                Some("usr_alice".into()),
                None,
            )
            .await
            .unwrap();
        let sid = &meta.session_id;
        let handle = state.sessions.get(sid).unwrap().clone();
        state.submit_with_rbac(&handle,"usr_alice",serde_json::from_value(json!({
            "session_id":sid,"id":"receipt","op":{"type":"user_turn","client_turn_id":"receipt","prompt":"resume once"}
        })).unwrap()).unwrap();
        let db = rusqlite::Connection::open(dir.join("enterprise_agent.db")).unwrap();
        let id:String=db.query_row("SELECT run_id FROM task_runs JOIN queue_entries USING(run_id) WHERE state='queued' AND lease_epoch=0",[],|r|r.get(0)).unwrap();
        std::fs::write(
            dir.join("ids"),
            serde_json::to_vec(&json!([sid, id])).unwrap(),
        )
        .unwrap();
        std::process::exit(73)
    }
    let dir = tempfile::tempdir().unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "exit_after_admission_before_first_dispatch",
            "--nocapture",
        ])
        .env(ENV, dir.path())
        .output()
        .unwrap();
    assert_eq!(
        result.status.code(),
        Some(73),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!dir.path().join("dispatches").exists());
    let ids: Vec<String> =
        serde_json::from_slice(&std::fs::read(dir.path().join("ids")).unwrap()).unwrap();
    let (base, alice, _) = start(dir.path(), false).await;
    wait_state(&alice, &base, &ids[1], "needs_review").await;
    let duplicate = submit(&alice, &base, &ids[0], "receipt", "resume once")
        .await
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(duplicate["run_id"], ids[1]);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("dispatches")).unwrap(),
        "second\n"
    );
}

#[tokio::test]
async fn terminal_race_and_budget_errors_have_one_delivery_each() {
    let dir = tempfile::tempdir().unwrap();
    let (base, alice, _) = start(dir.path(), true).await;
    let session: SessionMeta = alice
        .post(format!("{base}/agents/agt_team_sec_fixer/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let sid = &session.session_id;
    let first = submit(&alice, &base, sid, "hold", "hold until released")
        .await
        .json::<Value>()
        .await
        .unwrap();
    let id = first["run_id"].as_str().unwrap();
    wait_state(&alice, &base, id, "running").await;
    let cancel = || {
        alice
            .post(format!("{base}/runs/{id}/cancel"))
            .json(&json!({"request_key":"cancel-one","expected_revision":2}))
            .send()
    };
    let (response, release) =
        tokio::join!(cancel(), tokio::fs::write(dir.path().join("release"), ""));
    release.unwrap();
    let status = response.unwrap().status().as_u16();
    assert!(matches!(status, 204 | 409));
    assert_eq!(cancel().await.unwrap().status(), status);
    let expected = if status == 204 {
        "cancelled"
    } else {
        "needs_review"
    };
    assert_eq!(wait_state(&alice, &base, id, expected).await["revision"], 3);
    for (prompt, state, failure) in [
        ("exhaust quota", "budget_exceeded", "budget_exceeded"),
        ("bad response", "failed", "turn_failed"),
    ] {
        let res = submit(&alice, &base, sid, state, prompt)
            .await
            .json::<Value>()
            .await
            .unwrap();
        let run = wait_state(&alice, &base, res["run_id"].as_str().unwrap(), state).await;
        assert_eq!(run["result"]["verified"], false);
        assert_eq!(run["result"]["failure"], failure);
    }
    assert_eq!(wait_state(&alice, &base, id, expected).await["revision"], 3);
    let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    let counts: (i64, i64) = db
        .query_row(
            "SELECT count(*),count(DISTINCT run_id) FROM delivery_outbox",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(counts, (3, 3));
}

#[tokio::test]
async fn callbacks_require_a_live_delivery_and_parent() {
    use ea_core::{BotBusyPolicy, BotPromptMode, BotRouter, BotSendPromptRequest};
    let sender = "agt_team_sec_fixer";
    let target = "agt_team_release_steward";
    for mode in ["cancel", "expired", "normal"] {
        let dir = tempfile::tempdir().unwrap();
        let state = setup(dir.path(), true);
        let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
        db.execute(
            "INSERT INTO department_bots(agent_id,department_id,job_code) VALUES(?,'eng','qa')",
            [target],
        )
        .unwrap();
        let (base, alice, _) = serve(state.clone()).await;
        let session: SessionMeta = alice
            .post(format!("{base}/agents/{sender}/sessions"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let sid = &session.session_id;
        let res = submit(&alice, &base, sid, "parent", "hold until released")
            .await
            .json::<Value>()
            .await
            .unwrap();
        let parent = res["run_id"].as_str().unwrap();
        wait_state(&alice, &base, parent, "running").await;
        // Enter the same trusted run scope that the core tool would inherit.
        let mut scope = ea_llm::Run::new(ea_llm::Purpose::Main);
        scope.context.run_id = parent.parse().unwrap();
        scope.context.root_run_id = scope.context.run_id;
        scope.context.session_id = Some(sid.clone());
        scope.context.principal_id = Some("usr_alice".into());
        let request = BotSendPromptRequest {
            sender_session_id: sid.clone(),
            sender_agent_id: Some(sender.into()),
            sender_attempt_id: "attempt".into(),
            caller_principal_id: "usr_alice".into(),
            sender_workspace_cwd: session.cwd.clone(),
            target_agent: target.into(),
            prompt: "hold until released".into(),
            mode: BotPromptMode::Async,
            on_busy: BotBusyPolicy::Queue,
            paths: vec![],
            timeout_secs: 60,
            room_session_id: None,
            root_run_id: None,
            parent_step_key: None,
            audience_scope: None,
            expected_job_code: None,
        };
        let delivery = scope
            .scope(state.bot_router.send_prompt(request.clone()))
            .await
            .unwrap();
        let child: String = db
            .query_row(
                "SELECT child_run_id FROM run_deliveries WHERE delivery_id=? AND parent_run_id=?",
                rusqlite::params![delivery.delivery_id, parent],
                |r| r.get(0),
            )
            .unwrap();
        wait_state(&alice, &base, &child, "running").await;
        if mode == "normal" {
            let duplicate = scope
                .scope(state.bot_router.send_prompt(request.clone()))
                .await
                .unwrap_err();
            assert!(
                duplicate
                    .to_string()
                    .contains("Duplicate active delegation"),
                "{duplicate}"
            );
            let mut reverse = request;
            reverse.sender_agent_id = Some(target.into());
            reverse.target_agent = sender.into();
            reverse.sender_session_id = delivery.target_session_id.clone();
            reverse.sender_workspace_cwd = state
                .session_store
                .get(&delivery.target_session_id)
                .unwrap()
                .unwrap()
                .cwd;
            let mut nested = scope.clone();
            nested.context.session_id = Some(delivery.target_session_id.clone());
            nested.context.run_id = child.parse().unwrap();
            let cycle = nested
                .scope(state.bot_router.send_prompt(reverse))
                .await
                .unwrap_err();
            assert!(cycle.to_string().contains("Delegation cycle"), "{cycle}");
            assert_eq!(
                db.query_row("SELECT count(*) FROM run_deliveries", [], |r| r
                    .get::<_, i64>(0))
                    .unwrap(),
                1
            );
            assert_eq!(
                db.query_row("SELECT count(*) FROM task_runs", [], |r| r.get::<_, i64>(0))
                    .unwrap(),
                2
            );
        }
        if mode == "cancel" {
            assert_eq!(
                alice
                    .post(format!("{base}/runs/{parent}/cancel"))
                    .json(&json!({"expected_revision":2}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                204
            );
        } else if mode == "expired" {
            db.execute("UPDATE run_deliveries SET deadline=0", [])
                .unwrap();
        }
        std::fs::write(dir.path().join("release"), "").unwrap();
        let mut wrong = scope.clone();
        wrong.context.principal_id = Some("usr_bob".into());
        assert!(
            wrong
                .scope(
                    state
                        .bot_router
                        .await_turn(sender, &delivery.delivery_id, 1)
                )
                .await
                .is_err()
        );
        assert!(
            scope
                .scope(
                    state
                        .bot_router
                        .await_turn(target, &delivery.delivery_id, 1)
                )
                .await
                .is_err()
        );
        let result = scope
            .scope(
                state
                    .bot_router
                    .await_turn(sender, &delivery.delivery_id, 6),
            )
            .await
            .unwrap();
        if mode == "normal" {
            assert_eq!(result.status, "completed");
            tokio::time::timeout(Duration::from_secs(6),async{
                loop{
                    let consumed:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM run_deliveries d JOIN task_runs c ON c.run_id=d.callback_run_id
                        WHERE d.status='consumed' AND c.source='callback' AND c.state='needs_review')",[],|r|r.get(0)).unwrap();
                    if consumed{break;}
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await.unwrap();
        } else {
            assert_eq!(result.status, "interrupted");
            assert!(result.reply.unwrap_or_default().is_empty());
        }
        let count: i64 = db
            .query_row(
                "SELECT count(*) FROM task_runs WHERE source='callback'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, if mode == "normal" { 1 } else { 0 });
    }
}

#[tokio::test]
async fn reconstructible_approval_metadata_and_baseline_drift() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("strict"), "drift").unwrap();
    let (base, alice, _) = start(dir.path(), true).await;
    let session: SessionMeta = alice
        .post(format!("{base}/agents/agt_team_sec_fixer/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let sid = &session.session_id;
    let run = submit(&alice, &base, sid, "patch-drift", "patch once")
        .await
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_state(&alice, &base, &run, "waiting_approval").await;

    let approvals_text = alice
        .get(format!("{base}/runs/{run}/approvals"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!approvals_text.contains("proof.txt"));
    let approvals: Vec<Value> = serde_json::from_str(&approvals_text).unwrap();
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0]["status"], "pending");
    assert_eq!(approvals[0]["reconstructible"], true);
    assert_eq!(approvals[0]["baseline_changed"], false);
    assert!(!approvals[0]["baseline_digest"].as_str().unwrap().is_empty());
    let approval_id = approvals[0]["approval_id"].as_str().unwrap().to_owned();

    std::fs::write(session.cwd.join("external_drift.txt"), "mutated baseline").unwrap();
    let drifted: Vec<Value> = alice
        .get(format!("{base}/runs/{run}/approvals"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(drifted[0]["baseline_changed"], true);

    assert_eq!(decision(&alice, &base, sid, &approval_id).await, 403);
    let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    let status: String = db
        .query_row(
            "SELECT status FROM approval_requests WHERE approval_id=?",
            [&approval_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "invalidated");
}

#[tokio::test]
async fn engineering_and_office_verifiers_and_truncation_guard() {
    let dir = tempfile::tempdir().unwrap();
    let (base, alice, _) = start(dir.path(), true).await;
    let session: SessionMeta = alice
        .post(format!("{base}/agents/agt_team_sec_fixer/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let sid = &session.session_id;

    let eng = submit(&alice, &base, sid, "eng-pass", "eng verify pass")
        .await
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let eng_state = wait_state(&alice, &base, &eng, "completed").await;
    assert_eq!(eng_state["result"]["verified"], true);
    assert_eq!(eng_state["result"]["verification"]["kind"], "engineering");
    assert_eq!(eng_state["result"]["verification"]["passed"], true);
    let eng_steps: Vec<Value> = alice
        .get(format!("{base}/runs/{eng}/steps"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let states: Vec<&str> = eng_steps
        .iter()
        .map(|s| s["state"].as_str().unwrap())
        .collect();
    assert_eq!(states, vec!["queued", "running", "verifying", "completed"]);

    let office = submit(&alice, &base, sid, "office-only", "office write only")
        .await
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let office_state = wait_state(&alice, &base, &office, "needs_review").await;
    assert_eq!(office_state["result"]["verified"], false);
    assert_eq!(office_state["result"]["verification"]["kind"], "office");
    assert_eq!(office_state["result"]["verification"]["passed"], false);
    let checks: Vec<&str> = office_state["result"]["verification"]["unexecuted_checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(checks.contains(&"reconciliation_check"));
    assert!(checks.contains(&"artifact_version"));

    let trunc = submit(&alice, &base, sid, "trunc", "truncated output")
        .await
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let trunc_state = wait_state(&alice, &base, &trunc, "needs_review").await;
    assert_eq!(trunc_state["result"]["verified"], false);
    assert_eq!(trunc_state["result"]["truncated"], true);
    assert_eq!(trunc_state["result"]["failure"], "output_truncated");
}

#[tokio::test]
async fn readonly_plan_work_progresses_during_shared_write_approval() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("strict"), "plan-ro").unwrap();
    let (base, alice, _) = start(dir.path(), true).await;
    let write_sess: SessionMeta = alice
        .post(format!("{base}/agents/agt_team_sec_fixer/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let write_run = submit(&alice, &base, &write_sess.session_id, "write-paused", "patch once")
        .await
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_state(&alice, &base, &write_run, "waiting_approval").await;

    let plan_sess: SessionMeta = alice
        .post(format!("{base}/agents/agt_team_sec_fixer/sessions"))
        .json(&json!({"mode": "plan"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let plan_run = submit(
        &alice,
        &base,
        &plan_sess.session_id,
        "ro-query",
        "ordinary queued",
    )
    .await
    .error_for_status()
    .unwrap()
    .json::<Value>()
    .await
    .unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let plan_done = wait_state(&alice, &base, &plan_run, "needs_review").await;
    assert_eq!(plan_done["result"]["turn_finished"], true);
    let write_still_paused = wait_state(&alice, &base, &write_run, "waiting_approval").await;
    assert_eq!(write_still_paused["state"], "waiting_approval");
}

#[tokio::test]
async fn channel_idempotency_and_routine_status_sync() {
    use ea_protocol::{AgentMode, RoutineTrigger};
    use ea_scheduler::RoutineExecutor;

    let dir = tempfile::tempdir().unwrap();
    let state = setup(dir.path(), true);
    state
        .channels
        .connect(
            "agt_team_sec_fixer",
            "slack",
            "T_ENG",
            "Engineering",
            "connected",
            None,
            None,
            "usr_alice",
        )
        .unwrap();
    state
        .channels
        .upsert_identity("slack", "U_ALICE", "usr_alice")
        .unwrap();
    let (base, alice, _) = serve(state.clone()).await;

    let first = alice
        .post(format!("{base}/channels/slack/agt_team_sec_fixer/events"))
        .json(&json!({
            "event_id": "evt_1001",
            "workspace_id": "T_ENG",
            "external_user_id": "U_ALICE",
            "channel_type": "dm",
            "text": "ordinary queued"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let retry = alice
        .post(format!("{base}/channels/slack/agt_team_sec_fixer/events"))
        .json(&json!({
            "event_id": "evt_1001",
            "workspace_id": "T_ENG",
            "external_user_id": "U_ALICE",
            "channel_type": "dm",
            "text": "ordinary queued"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(first["run_id"], retry["run_id"]);
    assert!(!first["run_id"].as_str().unwrap().is_empty());

    let conflict = alice
        .post(format!("{base}/channels/slack/agt_team_sec_fixer/events"))
        .json(&json!({
            "event_id": "evt_1001",
            "workspace_id": "T_ENG",
            "external_user_id": "U_ALICE",
            "channel_type": "dm",
            "text": "mutated text"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), 409);

    let routine = state
        .scheduler
        .create_full(
            "Nightly Check".into(),
            dir.path().to_path_buf(),
            "ordinary queued".into(),
            AgentMode::Execute,
            RoutineTrigger::Interval { seconds: 3600 },
            true,
            Some("agt_team_sec_fixer".into()),
            Some("usr_alice".into()),
            None,
            true,
        )
        .unwrap();
    state
        .execute_routine(routine.clone(), None, "manual")
        .await
        .unwrap();

    tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let current = state.scheduler.get(&routine.id).unwrap().unwrap();
            if current.last_status.as_deref() == Some("needs_review") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();

    let notifs = alice
        .get(format!("{base}/notifications"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    let routine_notif = notifs["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["routine_id"].as_str() == Some(routine.id.as_str()))
        .expect("routine notification");
    assert_eq!(routine_notif["priority"], "warning");
}
