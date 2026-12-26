//! Phase 2. Exercise signed ingress, actual queue admission, local SSE and upgrade recovery.
use ea_core::bot_router::{BotMessageSendRequest, BotRouter};
use ea_gateway::{
    GatewayState, bot_conversations::drain_bot_deliveries_once, build_router,
    rd_pipeline::bootstrap_standard_rd_department,
};
use ea_protocol::BudgetMode;
use reqwest::{Client, StatusCode};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const DEV: &str = "agt_team_dev_engineer";
const QA: &str = "agt_team_qa_verifier";

struct Fixture {
    state: Arc<GatewayState>,
    db: Connection,
    url: String,
    dept: String,
    dir: tempfile::TempDir,
}
impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let state = GatewayState::initialize(dir.path().into(), None).unwrap();
        let actor = state.agent_store.resolve_principal("usr_alice");
        let dept = bootstrap_standard_rd_department(&state, &actor, None).unwrap();
        let db = Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/api/departments/{dept}/collab-policies",
            listener.local_addr().unwrap()
        );
        let router = build_router(state.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            state,
            dir,
            db,
            url,
            dept,
        }
    }
    fn client(&self, user: &str) -> Client {
        let auth = self
            .state
            .agent_store
            .create_auth_session(user, false, "session_token")
            .unwrap();
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("x-ea-session-token", auth.session_token.parse().unwrap());
        Client::builder()
            .default_headers(headers)
            .no_proxy()
            .build()
            .unwrap()
    }
    fn request(&self) -> BotMessageSendRequest {
        serde_json::from_value(json!({"sender_session_id":"","sender_agent_id":DEV,"sender_attempt_id":"attempt",
            "caller_principal_id":"usr_alice","target":QA,"kind":"delegation","body":"Check build","request_key":"governance"})).unwrap()
    }
    fn count(&self, table: &str) -> i64 {
        self.db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
}

// 2C-04 / U-02. Concurrent administrators, legacy writes and invalid batches.
#[tokio::test]
async fn versioned_policy_writes_preserve_custom_limits() {
    let f = Fixture::new().await;
    let client = f.client("usr_alice");
    let request = |source: &str, n: i64, cap: i64| {
        json!({"source_job_code":source,"target_job_code":" QA ",
        "allowed":true,"allow_service_trigger":true,"max_depth":0,"max_turns_per_task":16,"max_fanout":n,"max_tokens_per_task":cap})
    };
    let get = || client.get(&f.url).send();
    let put = |items: Value| client.put(&f.url).json(&json!({"policies":items}));
    let first = get().await.unwrap().error_for_status().unwrap();
    let empty = first.headers()["etag"].clone();
    let item = request(" DEV ", 1, 5000);
    let first = put(json!([item]))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let tag = first.headers()["etag"].clone();
    assert_ne!(tag, empty);
    assert_eq!(
        put(json!([request("dev", 4, 200000)]))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        put(json!([item, item]))
            .header("If-Match", &tag)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put(json!([request("sre", 2, 3000), request("dev", 1, 0)]))
            .header("If-Match", &tag)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let response = get().await.unwrap();
    assert_eq!(response.headers()["etag"], tag);
    let rules: Value = response.json().await.unwrap();
    let dev = rules
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["source_job_code"] == "dev" && r["target_job_code"] == "qa")
        .unwrap();
    assert_eq!(dev["max_tokens_per_task"], 5000);
    assert_eq!(dev["max_fanout"], 1);
    assert!(
        !rules
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["source_job_code"] == "sre" && r["target_job_code"] == "qa")
    );
    let save = || {
        put(json!([request("Dev", 1, 6000)]))
            .header("If-Match", &tag)
            .send()
    };
    let (a, b) = tokio::join!(save(), save());
    let mut codes = [a.unwrap().status(), b.unwrap().status()];
    codes.sort();
    assert_eq!(codes, [StatusCode::OK, StatusCode::PRECONDITION_FAILED]);
    let denied = f
        .client("usr_bob")
        .put(&f.url)
        .json(&json!({"policies":[item]}))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        f.db.query_row(
            "SELECT revision FROM collab_policy_revisions WHERE department_id=?",
            [&f.dept],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
}

// 2A-02. Neither a request field nor an invented ambient context conveys authority.
#[tokio::test]
async fn forged_run_rolls_back_message_work_and_delivery() {
    let f = Fixture::new().await;
    let run = ea_llm::Run::new(ea_llm::Purpose::Main);
    let mut req = f.request();
    req.root_run_id = Some(run.context.root_run_id.to_string());
    assert!(
        f.state
            .bot_router
            .send_bot_message(req.clone())
            .await
            .is_err()
    );
    assert!(
        run.scope(f.state.bot_router.send_bot_message(req))
            .await
            .is_err()
    );
    for table in [
        "bot_messages",
        "bot_message_requests",
        "bot_deliveries",
        "collab_roots",
        "collab_work_items",
    ] {
        assert_eq!(f.count(table), 0);
    }
}

// 2A-01 / 2C-03 / U-01. Background admission has no ambient Run. Real HTTP retries are separate attempts.
#[tokio::test]
async fn inbox_restores_root_and_charges_reasoning_once() {
    let f = Fixture::new().await;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let llm = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    {
        let mut c = f.state.config.write();
        c.inference.max_in_flight = 1;
        c.collaboration.work_enabled = true;
        c.collaboration.budget_mode = BudgetMode::Enforce;
        c.provider = ea_protocol::ProviderConfig {
            base_url: format!("http://{}/v1", llm.local_addr().unwrap()),
            max_output_tokens: 512,
            ..ea_protocol::ProviderConfig::mac_studio_qwen_template()
        };
    }
    let app=axum::Router::new().route("/v1/chat/completions",axum::routing::post(move ||{
        let n=count.fetch_add(1,Ordering::SeqCst);
        async move{
            if n==0{return (StatusCode::SERVICE_UNAVAILABLE,String::new())}
            let chunk=json!({"choices":[{"delta":{"reasoning_content":"examine the build","content":"received"}}],
                "usage":{"prompt_tokens":80,"completion_tokens":9,"total_tokens":89}});
            (StatusCode::OK,format!("data: {chunk}\n\ndata: [DONE]\n\n"))
        }
    }));
    tokio::spawn(async move { axum::serve(llm, app).await.unwrap() });
    let sent = f
        .state
        .bot_router
        .send_bot_message(f.request())
        .await
        .unwrap();
    let root = sent.collab_root_id.unwrap();
    let (a, b) = tokio::join!(
        drain_bot_deliveries_once(&f.state),
        drain_bot_deliveries_once(&f.state)
    );
    assert_eq!(a + b, 1);
    tokio::time::timeout(std::time::Duration::from_secs(25), async {
        while f.count("collab_model_attempts WHERE state='settled'") == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(f.count("collab_model_attempts WHERE state='unknown'"), 1);
    assert_eq!(f.count("collab_work_runs WHERE role='executor'"), 1);
    assert_eq!(f.count("run_links"), 0);
    let actual:(String,i64,i64)=f.db.query_row("SELECT root_id,completion_tokens,reasoning_tokens FROM collab_model_attempts WHERE state='settled' AND attempt_no=2 AND pool_wait_ms>=0",[],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(actual.0, root);
    assert_eq!(actual.1, 9);
    assert!(actual.2 > 0);
    let _reopened = GatewayState::initialize(f.dir.path().into(), None).unwrap();
    assert_eq!(f.count("collab_model_attempts"), 2);
    assert_eq!(f.count("pragma_foreign_key_check"), 0);
}

#[tokio::test]
async fn shared_finding_requires_a_visible_host_receipt_and_deduplicates_across_commits() {
    let f = Fixture::new().await;
    let digest = "a".repeat(64);
    let endpoint = f.url.replace("collab-policies", "shared-findings");
    let client = f.client("usr_alice");
    let send = |actor: &Client, sha: &str| {
        actor
            .post(&endpoint)
            .json(&json!({"repo":"org/repo","file_path":"src/test.rs",
        "symptom_digest":"b".repeat(64),"target_commit_sha":sha,"tool_digest":digest}))
            .send()
    };
    let mut prev = None;
    for n in 1..=2 {
        let sha = n.to_string().repeat(40);
        assert!(!send(&client, &sha).await.unwrap().status().is_success());
        let evidence = json!({"verification":{"engineering":{"head_commit":sha}},"tools":[{"output_digest":digest}]});
        f.db.execute("INSERT INTO task_runs(run_id,root_run_id,session_id,requester_id,agent_id,department_id,source,request_key,input_digest,
            payload_json,state,deadline,created_at_ms,updated_at_ms,result_json) VALUES(?1,?1,?1,'usr_alice',?2,?3,'human',?1,'i','{}','completed',0,0,0,?4)",
            rusqlite::params![sha,DEV,f.dept,evidence.to_string()]).unwrap();
        assert!(
            !send(&f.client("usr_bob"), &sha)
                .await
                .unwrap()
                .status()
                .is_success()
        );
        let (a, b) = tokio::join!(send(&client, &sha), send(&client, &sha));
        for res in [a, b] {
            let body = res
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap();
            if let Some(id) = prev.as_ref() {
                assert_eq!(id, &body["finding_id"]);
            }
            prev = Some(body["finding_id"].clone());
        }
    }
    assert_eq!(f.count("shared_findings"), 1);
    assert_eq!(f.count("bot_deliveries"), 0);
}

#[tokio::test]
async fn rotation_claim_is_atomic_and_skips_archived_specialists() {
    use ea_gateway::workflow_host::{RoutineBindingRecord, WorkflowStore};
    let f = Fixture::new().await;
    let host = &f.state.workflows;
    let id = "routine-duty";
    let def = ea_gateway::rd_pipeline::standard_rd_gate_definition_id(&f.dept);
    f.db.execute(
        "UPDATE department_bots SET job_code='dev' WHERE agent_id=?",
        [QA],
    )
    .unwrap();
    let binding = RoutineBindingRecord {
        routine_id: id.into(),
        definition_id: def,
        definition_version: 2,
        department_id: f.dept.clone(),
        agent_id: DEV.into(),
        authority_scope: "department_routine".into(),
        rotation_agent_ids: vec![DEV.into(), QA.into()],
    };
    let mut invalid = binding.clone();
    invalid.rotation_agent_ids.push("other-department".into());
    assert!(host.bind_routine(&invalid).is_err());
    host.bind_routine(&binding).unwrap();
    let db = f.dir.path().join("enterprise_agent.db");
    let other = WorkflowStore::open(&db).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let wins = std::thread::scope(|s| {
        let threads = [host.as_ref(), &other].map(|h| {
            let barrier = &barrier;
            s.spawn(move || {
                barrier.wait();
                h.claim_routine_trigger(id, "week:0").unwrap()
            })
        });
        threads
            .into_iter()
            .filter_map(|j| j.join().unwrap().then_some(()))
            .count()
    });
    assert_eq!(wins, 1);
    let agent = |n: i64| {
        f.db.query_row(
            "SELECT agent_id FROM routine_duty WHERE fire_index=?",
            [n],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
    };
    assert_eq!(agent(0), DEV);
    assert!(other.claim_routine_trigger(id, "week:1").unwrap());
    assert_eq!(agent(1), QA);
    f.db.execute(
        "UPDATE departments SET leader_agent_id='agt_team_secops' WHERE id=?",
        [&f.dept],
    )
    .unwrap();
    f.db.execute(
        "UPDATE department_bots SET status='archived' WHERE agent_id=?",
        [DEV],
    )
    .unwrap();
    assert!(host.claim_routine_trigger(id, "week:2").unwrap());
    assert_eq!(agent(2), QA);
    f.db.execute(
        "UPDATE department_bots SET status='archived' WHERE agent_id=?",
        [QA],
    )
    .unwrap();
    assert!(host.claim_routine_trigger(id, "week:3").is_err());
    assert_eq!(
        f.count("routine_trigger_dedup WHERE routine_id='routine-duty'"),
        3
    );
}
