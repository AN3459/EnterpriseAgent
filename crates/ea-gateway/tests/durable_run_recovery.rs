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
        _: &ProviderConfig,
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
        let key = if prompt.contains("never replay") {
            "first"
        } else if prompt.contains("resume once") {
            "second"
        } else {
            "unexpected"
        };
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
async fn start(dir: &Path, seed: bool) -> (String, Client, Client) {
    let state =
        GatewayState::initialize_with_llm(dir.into(), None, Arc::new(Probe(dir.into()))).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    if seed {
        let c = rusqlite::Connection::open(dir.join("enterprise_agent.db")).unwrap();
        c.execute_batch("INSERT INTO departments(id,name,owner_principal_id,created_at_ms,updated_at_ms)
 VALUES('eng','Engineering','usr_alice',1,1);
 INSERT INTO department_members(department_id,principal_id,role) VALUES('eng','usr_alice','admin'),('eng','usr_bob','member');
 INSERT INTO department_bots(agent_id,department_id,job_code) VALUES('agt_team_sec_fixer','eng','dev');
 UPDATE departments SET leader_agent_id='agt_team_sec_fixer',status='active' WHERE id='eng';").unwrap();
    }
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
    tokio::time::timeout(Duration::from_secs(6), async {
        loop {
            let res: Value = client
                .get(format!("{base}/runs/{run}"))
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            if res["state"] == expected {
                return res;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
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
        std::fs::write(
            dir.join("ids"),
            serde_json::to_vec(&json!([sid, one, two])).unwrap(),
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
            3
        );
    }
}
