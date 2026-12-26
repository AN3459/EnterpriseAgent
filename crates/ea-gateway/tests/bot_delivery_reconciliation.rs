//! Phase 1. Use the actual department bootstrap, signed HTTP routes and SQLite file.
use ea_core::bot_router::{
    BotMessageSendRequest, BotMessageSendResult, BotRouter, BotThreadReadRequest,
};
use ea_gateway::{
    GatewayState, bot_conversations::*, build_router, rd_pipeline::bootstrap_standard_rd_department,
};
use reqwest::{Client, StatusCode};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::Arc;

const DEV: &str = "agt_team_dev_engineer";
const QA: &str = "agt_team_qa_verifier";
const SRE: &str = "agt_team_sre_ops";
const USER: &str = "usr_alice";

struct Fixture {
    state: Arc<GatewayState>,
    db: Connection,
    base: String,
    client: Client,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn open(dir: tempfile::TempDir) -> Self {
        let state = GatewayState::initialize(dir.path().into(), None).unwrap();
        let actor = state.agent_store.resolve_principal(USER);
        bootstrap_standard_rd_department(&state, &actor, None).unwrap();
        let db = Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api", listener.local_addr().unwrap());
        let router = build_router(state.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let auth = state
            .agent_store
            .create_auth_session(USER, false, "session_token")
            .unwrap();
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("x-ea-session-token", auth.session_token.parse().unwrap());
        let client = Client::builder()
            .no_proxy()
            .default_headers(headers)
            .build()
            .unwrap();
        Self {
            state,
            db,
            base,
            client,
            _dir: dir,
        }
    }
    async fn new() -> Self {
        Self::open(tempfile::tempdir().unwrap()).await
    }
    fn count(&self, table: &str) -> i64 {
        self.db
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
    async fn send(&self, req: BotMessageSendRequest) -> BotMessageSendResult {
        self.state.bot_router.send_bot_message(req).await.unwrap()
    }
    async fn post(&self, cid: &str, body: &Value) -> reqwest::Response {
        self.client
            .post(format!("{}/bot-conversations/{cid}/messages", self.base))
            .json(body)
            .send()
            .await
            .unwrap()
    }
    async fn detail(&self, cid: &str) -> Value {
        self.client
            .get(format!("{}/bot-conversations/{cid}", self.base))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap()
    }
    async fn retry(&self, did: &str) -> StatusCode {
        self.client
            .post(format!("{}/bot-deliveries/{did}/retry", self.base))
            .send()
            .await
            .unwrap()
            .status()
    }
}

fn request(
    sender: &str,
    target: &str,
    parent: Option<&BotMessageSendResult>,
) -> BotMessageSendRequest {
    serde_json::from_value(json!({
        "sender_session_id":"","sender_agent_id":sender,"sender_attempt_id":"attempt",
        "caller_principal_id":USER,"target":target,"kind":"question","body":"Check the release",
        "conversation_id":parent.map(|m|&m.conversation_id),
        "reply_to_message_id":parent.map(|m|&m.message_id)
    }))
    .unwrap()
}

// 1A-01, 1A-02
#[tokio::test]
async fn exact_sender_depth_and_visibility() {
    let f = Fixture::new().await;
    let first = f.send(request(DEV, QA, None)).await;
    let mut second = request(DEV, SRE, None);
    second.conversation_id = Some(first.conversation_id.clone());
    let second = f.send(second).await;
    let mut third = request(SRE, QA, None);
    third.conversation_id = second.conversation_id.clone().into();
    let third = f.send(third).await;
    let response = f.send(request(QA, "", Some(&third))).await;
    assert_eq!(response.target_agent_id, SRE);
    assert_eq!(
        f.count("bot_deliveries WHERE target_agent_id='agt_team_dev_engineer'"),
        0
    );
    let depth = |id: &str| {
        f.db.query_row(
            "SELECT depth FROM bot_deliveries WHERE delivery_id=?",
            [id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(depth(&response.delivery_id), depth(&third.delivery_id) + 1);
    let visible = f
        .state
        .bot_router
        .read_bot_thread(BotThreadReadRequest {
            session_id: String::new(),
            caller_agent_id: Some(SRE.into()),
            caller_principal_id: USER.into(),
            conversation_id: first.conversation_id.clone(),
            after_seq: None,
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(
        (
            visible.messages.len(),
            visible.deliveries.len(),
            visible.conversation.message_count
        ),
        (3, 3, 3)
    );
    assert_eq!(visible.messages[0].seq, 2);
    let other = f.send(request(DEV, QA, None)).await;
    let mut forged = request(QA, "", Some(&other));
    forged.conversation_id = Some(first.conversation_id.clone());
    for invalid in [
        forged,
        request(SRE, "", Some(&first)),
        request(QA, DEV, Some(&third)),
        request(QA, "", None),
    ] {
        assert!(f.state.bot_router.send_bot_message(invalid).await.is_err());
    }
    assert_eq!(f.count("bot_messages"), 5);
}

// 1A-03
#[tokio::test]
async fn thread_only_reply_and_archived_original() {
    let f = Fixture::new().await;
    let human: BotMessageSendResult = f
        .post(
            "_new",
            &json!({"target":QA,"body":"Check","kind":"question"}),
        )
        .await
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut req = request(QA, "", Some(&human));
    req.request_key = Some("human-reply".into());
    for replay in [false, true] {
        let result = f.send(req.clone()).await;
        assert_eq!(result.deduplicated, replay);
        assert_eq!(json!(result)["destination_kind"], "thread");
        assert!(result.delivery_id.is_empty() && result.target_agent_id.is_empty());
        assert_eq!(result.status, "persisted");
        assert_eq!(result.target_job_code, "human");
    }
    assert_eq!(f.count("bot_deliveries"), 1);
    assert_eq!(f.count("shared_grants"), 0);
    let original = f.send(request(SRE, QA, None)).await;
    f.db.execute(
        "UPDATE department_bots SET status='archived' WHERE agent_id=?",
        [SRE],
    )
    .unwrap();
    f.db.execute(
        "UPDATE department_bots SET job_code='sre' WHERE agent_id=?",
        [DEV],
    )
    .unwrap();
    let result = f.send(request(QA, "", Some(&original))).await;
    assert_eq!(result.target_agent_id, SRE);
    assert_eq!(result.status, "needs_human_review");
    assert_eq!(f.retry(&result.delivery_id).await, StatusCode::CONFLICT);
    f.db.execute(
        "UPDATE department_bots SET status='active' WHERE agent_id=?",
        [SRE],
    )
    .unwrap();
    let (a, b) = tokio::join!(f.retry(&result.delivery_id), f.retry(&result.delivery_id));
    assert!(matches!(
        (a, b),
        (StatusCode::OK, StatusCode::CONFLICT) | (StatusCode::CONFLICT, StatusCode::OK)
    ));
}

// 1B-01, 1B-02, 1B-04
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_first_send_restart_and_downgrade() {
    let f = Fixture::new().await;
    let body = json!({"target":QA,"body":"check","request_key":" one "});
    let (a, b) = tokio::join!(f.post("_new", &body), f.post("_new", &body));
    let a: Value = a.error_for_status().unwrap().json().await.unwrap();
    let b: Value = b.error_for_status().unwrap().json().await.unwrap();
    assert_eq!(a["message_id"], b["message_id"]);
    assert_ne!(a["deduplicated"], b["deduplicated"]);
    let cid = a["conversation_id"].as_str().unwrap();
    let f = Fixture::open(f._dir).await;
    for scope in ["_new", cid] {
        let r: Value = f
            .post(scope, &body)
            .await
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(a["delivery_id"], r["delivery_id"]);
        assert_eq!(r["deduplicated"], true);
    }
    for (t, n) in [
        ("bot_conversations", 1),
        ("bot_messages", 1),
        ("bot_deliveries", 1),
        ("bot_message_requests", 2),
        ("bot_conversations WHERE budget_used=1 AND next_seq=2", 1),
    ] {
        assert_eq!(f.count(t), n);
    }
    let mut changed = body.clone();
    changed["body"] = json!("changed");
    let conflict = f.post("_new", &changed).await;
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert!(
        conflict
            .text()
            .await
            .unwrap()
            .contains("request_key_conflict")
    );
    changed["conversation_id"] = json!(cid);
    assert_eq!(f.post("_new", &changed).await.status(), StatusCode::OK);
    changed["request_version"] = json!(2);
    assert_eq!(
        f.post("_new", &changed).await.status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(f.post(cid, &changed).await.status(), StatusCode::CONFLICT);
    changed["request_key"] = json!("two");
    assert_eq!(f.post(cid, &changed).await.status(), StatusCode::OK);
    changed["request_version"] = json!(1);
    changed["target"] = json!(DEV);
    assert_eq!(f.post(cid, &changed).await.status(), StatusCode::CONFLICT);
    assert_eq!(f.count("bot_messages"), 2);
}

// 1B-03. "Latest" is a request selector, not a license to replace a receipt.
#[tokio::test]
async fn replay_uses_original_version_even_after_close() {
    let f = Fixture::new().await;
    let publish = |version: i64| {
        f.state
            .bot_router
            .shared_publish(ea_core::bot_router::SharedPublishRequest {
                session_id: String::new(),
                agent_id: Some(DEV.into()),
                caller_principal_id: USER.into(),
                root_run_id: None,
                logical_path: "shared/specs/gate.md".into(),
                content: format!("Revision {version}").into_bytes(),
                expected_version: Some(version - 1),
                conversation_id: None,
                task_id: None,
                recipient_agent_ids: vec![],
                commit_sha: None,
            })
    };
    for v in 1..=3 {
        publish(v).await.unwrap();
    }
    let mut req = request(DEV, QA, None);
    req.artifacts.push(serde_json::from_value(json!({"path":"shared/specs/gate.md","version":0,"entry_id":"","digest":"","byte_size":0})).unwrap());
    req.request_key = Some("pin".into());
    let first = f.send(req.clone()).await;
    publish(4).await.unwrap();
    f.db.execute("UPDATE bot_conversations SET status='closed'", [])
        .unwrap();
    assert_eq!(f.send(req.clone()).await.message_id, first.message_id);
    assert_eq!(f.count("message_artifacts WHERE version=3"), 1);
    f.db.execute("UPDATE shared_versions SET revoked=1 WHERE version=3", [])
        .unwrap();
    assert!(f.state.bot_router.send_bot_message(req).await.is_err());
    assert_eq!(f.count("bot_messages"), 1);
}

async fn mock_ack(f: &Fixture) -> Arc<std::sync::atomic::AtomicUsize> {
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    f.state.config.write().provider = ea_protocol::ProviderConfig {
        base_url: format!("http://{}/v1", listener.local_addr().unwrap()),
        ..ea_protocol::ProviderConfig::mac_studio_qwen_template()
    };
    let app=axum::Router::new().route("/v1/chat/completions",axum::routing::post(move || { let n=counter.clone(); async move{
        n.fetch_add(1,std::sync::atomic::Ordering::SeqCst);
        let chunk=json!({"choices":[{"delta":{"content":"received"}}],"usage":{"prompt_tokens":80,"completion_tokens":1,"total_tokens":81}});
        format!("data: {chunk}\n\ndata: [DONE]\n\n")
    }}));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    calls
}

// 1C-01. Use the actual queue and verifier. No test-written run result.
#[tokio::test]
async fn acknowledged_without_evidence_is_not_verified_or_retryable() {
    let f = Fixture::new().await;
    mock_ack(&f).await;
    let mut req = request(DEV, QA, None);
    req.kind = ea_protocol::BotMessageKind::Delegation;
    let sent = f.send(req).await;
    assert_eq!(drain_bot_deliveries_once(&f.state).await, 1);
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while f.count("bot_deliveries WHERE status='completed'") == 0 {
            assert_eq!(drain_bot_deliveries_once(&f.state).await, 0);
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
        }
    })
    .await
    .unwrap();
    for _ in 0..2 {
        let d = &f.detail(&sent.conversation_id).await["deliveries"][0];
        assert_eq!(d["status"], "completed");
        assert_eq!(d["run_state"], "needs_review");
        assert_eq!(d["verification_status"], "needs_review");
        assert_eq!(d["reason_code"], "missing_verification");
        assert_eq!(d["can_retry"], false);
        assert!(d["run_revision"].as_i64().unwrap() > 1);
        assert!(d.get("result_json").is_none());
        assert_eq!(f.retry(&sent.delivery_id).await, StatusCode::CONFLICT);
        // Model a legacy gap and a lost broadcast after the terminal write.
        f.db.execute(
            "UPDATE bot_deliveries SET run_id=NULL,status='processing',lease_until_ms=0",
            [],
        )
        .unwrap();
        recover_bot_deliveries_on_startup(&f.state).unwrap();
    }
    assert_eq!(f.count("task_runs"), 1);
    assert_eq!(f.count("queue_entries"), 1);
}

// 1C-02 and 1C-03. Stop the Tokio executor immediately after durable admission,
// before the spawned in-memory queue can run. Reopen via a second connection.
#[tokio::test]
async fn bound_waits_survive_watcher_window_and_restart() {
    let f = Fixture::new().await;
    mock_ack(&f).await;
    let sent = f.send(request(DEV, QA, None)).await;
    assert_eq!(drain_bot_deliveries_once(&f.state).await, 1);
    let db = &f.db;
    assert_eq!(
        f.count("bot_deliveries JOIN task_runs USING(run_id) JOIN queue_entries USING(run_id)"),
        1
    );
    let run: String = db
        .query_row("SELECT run_id FROM bot_deliveries", [], |r| r.get(0))
        .unwrap();
    // Wall clock leases, unlike Tokio timers, are persisted UTC milliseconds.
    for phase in [
        "waiting_approval",
        "waiting_input",
        "waiting_child",
        "verifying",
        "running",
        "queued",
    ] {
        db.execute("UPDATE task_runs SET state=?,revision=revision+1", [phase])
            .unwrap();
        db.execute(
            "UPDATE bot_deliveries SET lease_until_ms=?1,updated_at_ms=?1",
            [ea_protocol::now_ms() - 301_000],
        )
        .unwrap();
        assert_eq!(drain_bot_deliveries_once(&f.state).await, 0);
        assert_eq!(
            f.count("bot_deliveries WHERE attempts=1 AND status='processing'"),
            1
        );
    }
    let reopened = GatewayState::initialize(f._dir.path().to_owned(), None).unwrap();
    assert_eq!(recover_bot_deliveries_on_startup(&reopened).unwrap(), 0);
    assert_eq!(drain_bot_deliveries_once(&reopened).await, 0);
    assert_eq!(
        db.query_row(
            "SELECT run_id FROM bot_deliveries WHERE delivery_id=?",
            [&sent.delivery_id],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        run
    );
    assert_eq!(f.count("task_runs"), 1);
    assert_eq!(f.count("queue_entries"), 1);
}

// 1C-03. Force a failure after both inserts but before the binding commits.
#[tokio::test]
async fn rejected_binding_rolls_back_run_and_queue() {
    let f = Fixture::new().await;
    mock_ack(&f).await;
    f.send(request(DEV, QA, None)).await;
    f.db.execute_batch(
        "CREATE TRIGGER fail_admission BEFORE UPDATE OF run_id ON bot_deliveries
        WHEN NEW.run_id IS NOT NULL BEGIN SELECT RAISE(ABORT,'lease lost'); END;",
    )
    .unwrap();
    assert_eq!(drain_bot_deliveries_once(&f.state).await, 0);
    assert_eq!(f.count("task_runs"), 0);
    assert_eq!(f.count("queue_entries"), 0);
    assert_eq!(f.count("bot_deliveries WHERE run_id IS NULL"), 1);
}

// 1C-04
#[tokio::test]
async fn transport_only_retry_fences_close_expiry_and_attempt_limit() {
    let f = Fixture::new().await;
    let sent = f.send(request(DEV, QA, None)).await;
    f.db.execute(
        "UPDATE bot_deliveries SET status='failed',last_error='transport_failed',attempts=1",
        [],
    )
    .unwrap();
    assert_eq!(
        f.detail(&sent.conversation_id).await["deliveries"][0]["can_retry"],
        true
    );
    assert_eq!(f.retry(&sent.delivery_id).await, StatusCode::OK);
    assert_eq!(
        f.count("bot_deliveries WHERE attempts=1 AND lease_epoch=1 AND status='queued'"),
        1
    );
    f.db.execute("UPDATE bot_deliveries SET status='failed',last_error='transport_failed',attempts=max_attempts",[]).unwrap();
    assert_eq!(f.retry(&sent.delivery_id).await, StatusCode::CONFLICT);
    f.db.execute("UPDATE bot_deliveries SET attempts=1", [])
        .unwrap();
    f.db.execute("UPDATE bot_messages SET expires_at_ms=1", [])
        .unwrap();
    assert_eq!(f.retry(&sent.delivery_id).await, StatusCode::CONFLICT);
    f.db.execute("UPDATE bot_messages SET expires_at_ms=NULL", [])
        .unwrap();
    let close = f
        .client
        .post(format!(
            "{}/bot-conversations/{}/close",
            f.base, sent.conversation_id
        ))
        .send();
    let (closed, _) = tokio::join!(close, f.retry(&sent.delivery_id));
    closed.unwrap().error_for_status().unwrap();
    assert_eq!(drain_bot_deliveries_once(&f.state).await, 0);
    assert_eq!(f.count("task_runs"), 0);
}

// 1C-01, 1C-03. Force a missing/ambiguous legacy association and verify
// malformed evidence and an unrelated principal cannot grant sign-off.
#[tokio::test]
async fn legacy_conflicts_redaction_and_terminal_evidence() {
    let f = Fixture::new().await;
    mock_ack(&f).await;
    let sent = f.send(request(DEV, QA, None)).await;
    assert_eq!(drain_bot_deliveries_once(&f.state).await, 1);
    let db = &f.db;
    // Do not let a mocked in-memory queue start the accepted job.
    db.execute(
        "UPDATE task_runs SET state='completed',revision=revision+1,result_json='{invalid'",
        [],
    )
    .unwrap();
    assert_eq!(drain_bot_deliveries_once(&f.state).await, 0);
    assert_eq!(
        f.count("bot_deliveries WHERE status='needs_human_review'"),
        1
    );
    assert_eq!(
        f.detail(&sent.conversation_id).await["deliveries"][0]["verification_status"],
        "unknown"
    );
    let mut evidence = json!({
        "turn_finished":true,"verified":true,
        "tools":[{"tool":"run_shell","input_digest":"aaa","output_digest":"bbb","reported_error":false,"modified_files":false,"category_hint":"test_pass"}],
        "verification":{"kind":"engineering","passed":true,"independent_evidence":true}
    });
    for (truncated, failed, verification) in [
        (true, false, "needs_review"),
        (false, true, "needs_review"),
        (false, false, "passed"),
    ] {
        evidence["truncated"] = json!(truncated);
        evidence["tools"][0]["reported_error"] = json!(failed);
        db.execute(
            "UPDATE task_runs SET result_json=?,revision=revision+1",
            [evidence.to_string()],
        )
        .unwrap();
        db.execute("UPDATE bot_deliveries SET status='processing'", [])
            .unwrap();
        assert_eq!(drain_bot_deliveries_once(&f.state).await, 0);
        let detail = f.detail(&sent.conversation_id).await;
        assert_eq!(detail["deliveries"][0]["verification_status"], verification);
        assert_eq!(detail["deliveries"][0]["can_retry"], false);
    }
    let detail = f
        .state
        .bot_router
        .read_bot_thread(BotThreadReadRequest {
            session_id: String::new(),
            caller_agent_id: None,
            caller_principal_id: "usr_bob".into(),
            conversation_id: sent.conversation_id.clone(),
            after_seq: None,
            limit: None,
        })
        .await
        .unwrap();
    assert_eq!(detail.deliveries.len(), 1);
    let restricted = &detail.deliveries[0];
    assert!(
        restricted.run_id.is_none()
            && restricted.run_state.is_none()
            && restricted.verification_status.is_none()
    );
    db.execute_batch("INSERT INTO task_runs(run_id,root_run_id,session_id,requester_id,agent_id,department_id,source,request_key,input_digest,payload_json,state,deadline,created_at_ms,updated_at_ms)
            SELECT 'duplicate',root_run_id,'unrelated',requester_id,agent_id,department_id,source,request_key,input_digest,payload_json,state,deadline,created_at_ms,updated_at_ms FROM task_runs;
            UPDATE bot_deliveries SET run_id=NULL,status='processing',lease_until_ms=0;").unwrap();
    for _ in 0..2 {
        assert_eq!(drain_bot_deliveries_once(&f.state).await, 0);
        assert_eq!(f.count("bot_deliveries WHERE status='needs_human_review' AND last_error='binding_conflict' AND run_id IS NULL"),1);
        assert_eq!(f.retry(&sent.delivery_id).await, StatusCode::CONFLICT);
    }
}

// 1A-02, 1B-02. Invalid selectors must not leave a conversation or a receipt.
#[tokio::test]
async fn malformed_requests_and_failed_first_send_are_atomic() {
    let f = Fixture::new().await;
    for invalid in [
        json!({"target":QA,"body":"test","request_version":3}),
        json!({"target":QA,"body":"test","request_version":2,"request_key":"  "}),
        json!({"target":QA,"body":"test","reply_to_message_id":"invalid"}),
        json!({"target":QA,"body":"test","target_agent_id":DEV}),
        json!({"body":"test"}),
    ] {
        assert_eq!(
            f.post("_new", &invalid).await.status(),
            StatusCode::BAD_REQUEST
        );
    }
    f.db.execute_batch(
        "CREATE TRIGGER fail_delivery_insert BEFORE INSERT ON bot_deliveries
        BEGIN SELECT RAISE(ABORT,'injected failure'); END;",
    )
    .unwrap();
    let body = json!({"target":QA,"body":"test","request_version":2,"request_key":"lost"});
    assert_eq!(
        f.post("_new", &body).await.status(),
        StatusCode::INTERNAL_SERVER_ERROR
    );
    for table in [
        "bot_conversations",
        "bot_conversation_members",
        "bot_messages",
        "bot_message_requests",
        "bot_deliveries",
        "shared_grants",
    ] {
        assert_eq!(f.count(table), 0, "{table}");
    }
    f.db.execute_batch("DROP TRIGGER fail_delivery_insert")
        .unwrap();
    assert_eq!(f.post("_new", &body).await.status(), StatusCode::OK);
    assert_eq!(f.count("bot_message_requests"), 2);
}

// 3A-01. Lost receipt, simultaneous drainers and an explicit v1 upgrade.
#[tokio::test]
async fn informational_messages_never_enter_the_inference_queue() {
    let f = Fixture::new().await;
    f.state
        .inference_scheduler
        .configure(ea_protocol::InferenceConfig {
            max_in_flight: 1,
            ..Default::default()
        });
    let calls = mock_ack(&f).await;
    let mut req = request(DEV, QA, None);
    req.kind = ea_protocol::BotMessageKind::Notice;
    let first = f.send(req).await;
    let mut req = request(QA, DEV, Some(&first));
    req.kind = ea_protocol::BotMessageKind::Result;
    req.body = "é".repeat(800);
    let result = f.send(req).await;
    let raw: String =
        f.db.query_row(
            "SELECT body FROM bot_messages WHERE message_id=?",
            [&result.message_id],
            |r| r.get(0),
        )
        .unwrap();
    let envelope: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(envelope["commentary"].as_str().unwrap().len(), 1024);
    assert_eq!(envelope["raw_signals"]["tool_executions"], json!([]));
    f.db.execute(
        "UPDATE bot_deliveries SET status='processing',lease_until_ms=0 WHERE delivery_id=?",
        [&first.delivery_id],
    )
    .unwrap();
    let (a, b) = tokio::join!(
        drain_bot_deliveries_once(&f.state),
        drain_bot_deliveries_once(&f.state)
    );
    assert_eq!(a + b, 0);
    assert_eq!(f.count("bot_deliveries WHERE status='completed' AND worker_session_id IS NULL AND run_id IS NULL"),2);
    recover_bot_deliveries_on_startup(&f.state).unwrap();
    assert_eq!(drain_bot_deliveries_once(&f.state).await, 0);
    assert_eq!(f.count("task_runs"), 0);
    assert_eq!(f.count("queue_entries"), 0);
    for row in f.detail(&first.conversation_id).await["deliveries"]
        .as_array()
        .unwrap()
    {
        assert_eq!(row["verification_status"], "not_required");
        assert_eq!(row["can_retry"], false);
    }
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    let mut opt = json!({"target":QA,"kind":"notice","body":"check","action_required":true,"request_key":"check","request_version":2});
    assert_eq!(
        f.post(&first.conversation_id, &opt).await.status(),
        StatusCode::BAD_REQUEST
    );
    opt["request_version"] = json!(1);
    assert_eq!(f.post("_new", &opt).await.status(), StatusCode::BAD_REQUEST);
    f.post(&first.conversation_id, &opt)
        .await
        .error_for_status()
        .unwrap();
    assert_eq!(drain_bot_deliveries_once(&f.state).await, 1);
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while calls.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
}

// 3C-02. Stop before fanout, including after restart or a replayed request.
#[tokio::test]
async fn typed_disputes_stop_automatic_forwarding_on_first_turn() {
    let f = Fixture::new().await;
    for kind in [
        ea_protocol::DisputeKind::SpecAmbiguity,
        ea_protocol::DisputeKind::PolicyBlock,
    ] {
        let mut req = request(DEV, QA, None);
        req.dispute_kind = Some(kind);
        req.request_version = Some(2);
        req.request_key = Some(format!("dispute-{kind:?}"));
        let first = f.send(req.clone()).await;
        assert_eq!(first.status, "needs_human_review");
        let again = f.send(req.clone()).await;
        assert!(again.deduplicated);
        req.dispute_kind = None;
        assert!(f.state.bot_router.send_bot_message(req).await.is_err());
    }
    let mut req = request(DEV, QA, None);
    req.dispute_kind = Some(ea_protocol::DisputeKind::EvidenceMismatch);
    assert!(f.state.bot_router.send_bot_message(req).await.is_err());
    assert_eq!(f.count("collab_roots WHERE state='held'"), 2);
    assert_eq!(f.count("collab_escalations"), 2);
    assert_eq!(
        f.count("bot_messages WHERE dispute_kind='spec_ambiguity'"),
        1
    );
    let again = Fixture::open(f._dir).await;
    assert_eq!(drain_bot_deliveries_once(&again.state).await, 0);
    assert_eq!(
        again.count("bot_deliveries WHERE status='needs_human_review'"),
        2
    );
    assert_eq!(again.count("task_runs"), 0);
}

#[tokio::test]
async fn ambiguity_asks_only_the_originating_employee_and_pausing_costs_no_turn() {
    let f = Fixture::new().await;
    let session: ea_protocol::SessionMeta = f
        .client
        .post(format!("{}/agents/{DEV}/sessions", f.base))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let sent:BotMessageSendResult=f.post("_new",&json!({"session_id":session.session_id,"target":QA,
        "body":"Which rollback behavior applies?","kind":"question","dispute_kind":"spec_ambiguity"}))
        .await.error_for_status().unwrap().json().await.unwrap();
    let id = format!("spec_{}", sent.collab_root_id.unwrap());
    let host = f.state.sessions.get(&session.session_id).unwrap().clone();
    let pending = host.find_unresolved_question_from_rollout(&id).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, "spec_ambiguity");
    assert_eq!(pending[0].options.len(), 2);
    let reply = json!({"id":"pause","session_id":session.session_id,
        "op":{"type":"answer_user_question","request_id":id,"response":{"outcome":"submitted",
        "answers":{"spec_ambiguity":{"selected_labels":["Keep paused"]}}}}});
    f.client
        .post(format!("{}/sessions/{}/submit", f.base, session.session_id))
        .json(&reply)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert!(host.find_unresolved_question_from_rollout(&id).is_none());
    assert_eq!(f.count("task_runs"), 0);
    assert_eq!(f.count("collab_roots WHERE state='held'"), 1);
}
