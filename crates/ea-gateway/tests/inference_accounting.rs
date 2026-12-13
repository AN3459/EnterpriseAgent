use axum::{Json, Router, routing::post};
use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmMessage, Purpose, Run};
use ea_protocol::{
    AgentMode, DaemonConfig, DeploymentMode, EventMsg, ProviderConfig, SecurityPreset,
    TurnEndStatus,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

const SAMPLE: &str = include_str!("fixtures/inference-p0.json");

async fn scripted(Json(body): Json<Value>) -> String {
    let f: Value = serde_json::from_str(SAMPLE).unwrap();
    let messages = body["messages"].as_array().unwrap();
    let last = messages.last().unwrap();
    let second = last["role"] == "tool";
    let delta = if second {
        assert!(
            last["content"]
                .as_str()
                .unwrap()
                .contains(f["file"].as_str().unwrap())
        );
        json!({"content":f["answer"]})
    } else {
        assert!(
            last["content"]
                .to_string()
                .contains(f["prompt"].as_str().unwrap())
        );
        json!({"tool_calls":[{"index":0,"id":"read","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"status.txt\"}"}}]})
    };
    let data = json!({"choices":[{"delta":delta}],"usage": f["steps"][usize::from(second)]});
    format!("data: {data}\n\ndata: [DONE]\n\n")
}

#[tokio::test]
async fn inference_accounting_tool_baseline() {
    let f: Value = serde_json::from_str(SAMPLE).unwrap();
    let base = serve(Router::new().route("/v1/chat/completions", post(scripted))).await;
    let provider = ProviderConfig {
        base_url: format!("{base}/v1"),
        model: f["model"].as_str().unwrap().into(),
        context_window: f["context_window"].as_u64().unwrap(),
        max_output_tokens: f["max_output_tokens"].as_u64().unwrap() as u32,
        ..ProviderConfig::mac_studio_qwen_template()
    };
    let data = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    std::fs::write(
        workspace.path().join("status.txt"),
        f["file"].as_str().unwrap(),
    )
    .unwrap();
    let state = GatewayState::initialize(data.path().into(), None).unwrap();
    let mut times = Vec::new();
    let n = f["samples"].as_u64().unwrap() as usize;
    for _ in 0..n {
        let meta = state
            .create_session_internal(
                None,
                workspace.path().into(),
                AgentMode::Execute,
                Some(provider.clone()),
                Some(SecurityPreset::AutoSafe),
            )
            .await
            .unwrap();
        let handle = state.sessions.get(&meta.session_id).unwrap().clone();
        let mut events = handle.subscribe();
        let sub=serde_json::from_value(json!({"id":"sample","session_id":meta.session_id,"op":{"type":"user_turn","prompt":f["prompt"]}})).unwrap();
        let start = Instant::now();
        let end = tokio::time::timeout(
            Duration::from_secs(15),
            handle.submit_tracked_turn(sub).unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
        times.push(start.elapsed().as_micros());
        assert_eq!(end, TurnEndStatus::Completed);
        let mut answer = String::new();
        loop {
            match events.try_recv().unwrap().msg {
                EventMsg::TextDelta { delta, .. } => answer.push_str(&delta),
                EventMsg::TurnCompleted { usage, .. } => {
                    assert_eq!(usage.calls, 2);
                    assert_eq!(
                        (
                            usage.prompt_tokens,
                            usage.cached_tokens,
                            usage.completion_tokens
                        ),
                        (340, 110, 60)
                    );
                    assert_eq!(
                        (usage.missing_usage_calls, usage.missing_cache_calls),
                        (0, 0)
                    );
                    assert_eq!(usage.last_step.unwrap().prompt_tokens, 240);
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(answer, f["answer"]);
        handle.shutdown();
    }
    println!("scripted successful={n}/{n} raw_us={times:?}");
    times.sort_unstable();
    println!(
        "nearest rank p50_us={} p95_us={}",
        times[n.div_ceil(2) - 1],
        times[(95 * n).div_ceil(100) - 1]
    );
}

#[tokio::test]
async fn inference_accounting_compression_branch_and_cancellation() {
    let run = Run::new(Purpose::Main);
    let mut cfg = ProviderConfig::mock_default();
    cfg.context_window = 8192;
    let llm = ea_llm::RouterLlmClient::new();
    let mut history = vec![LlmMessage::user("earlier turn ".repeat(500)); 16];
    run.scope(ea_core::context::maybe_compact_history(
        true,
        "",
        &mut history,
        &cfg,
        &llm,
        CancellationToken::new(),
    ))
    .await
    .unwrap();
    let child = run.enter(|| Run::child(Purpose::Delegation));
    let (tx, _) = tokio::sync::mpsc::unbounded_channel();
    child
        .scope(llm.metered(
            Purpose::Subagent,
            &cfg,
            &[LlmMessage::user("hello")],
            &[],
            tx,
            CancellationToken::new(),
        ))
        .await
        .unwrap();
    assert_eq!(child.usage().calls, 1);
    assert_eq!(run.usage().calls, 1);
    assert_eq!(run.total().calls, 2);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let (tx, _) = tokio::sync::mpsc::unbounded_channel();
    let result = run
        .scope(llm.metered(
            Purpose::Main,
            &ProviderConfig::mac_studio_qwen_template(),
            &[],
            &[],
            tx,
            cancel,
        ))
        .await;
    assert!(matches!(result, Err(ea_llm::LlmError::Cancelled)));
    assert_eq!(run.total().calls, 3);
    assert_eq!(run.total().missing_usage_calls, 1);
}

#[tokio::test]
async fn inference_accounting_legacy_replay_negotiation_and_projection() {
    let data = tempfile::tempdir().unwrap();
    let file = data.path().join("config.toml");
    let old = r#"security="auto_safe"
notification_webhook_url="https://private.test/token"
[provider]
kind="open_ai_compat"
base_url="https://old.test/v1"
model="sample"
api_key="test-secret"
context_window=8192
max_output_tokens=1024
"#;
    std::fs::write(&file, old).unwrap();
    let state = GatewayState::initialize(data.path().into(), Some("test".into())).unwrap();
    assert_eq!(state.config.read().enterprise.mode, DeploymentMode::Legacy);
    state.config.write().inference.max_pending = 17;
    let base = serve(build_router(state.clone())).await;
    let http = reqwest::Client::new();
    let health = http
        .get(format!("{base}/api/health"))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert!(health.get("default_provider").is_none() && health.get("pid").is_none());
    let caps = format!("{base}/api/capabilities");
    assert_eq!(
        http.get(&caps)
            .bearer_auth("test")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    for employee in ["E1003", "E1001"] {
        let auth = http
            .post(format!("{base}/api/auth/login"))
            .bearer_auth("test")
            .json(&json!({"employee_id":employee,"password":"123456"}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        let token = auth["session_token"].as_str().unwrap();
        let get = |url: &str| {
            http.get(url)
                .bearer_auth("test")
                .header("x-ea-session-token", token)
        };
        for v in [1, 2] {
            let negotiated = get(&caps)
                .header("x-ea-protocol-version", v.to_string())
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap();
            assert_eq!(negotiated["negotiated_version"], v);
            assert_eq!(negotiated["capabilities"], auth["capabilities"]);
        }
        assert_eq!(
            get(&caps)
                .header("x-ea-protocol-version", "0")
                .send()
                .await
                .unwrap()
                .status(),
            426
        );
        let url = format!("{base}/api/config");
        let mut cfg = get(&url)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        if employee == "E1003" {
            assert!(
                cfg.get("inference").is_none() && cfg.get("notification_webhook_url").is_none()
            );
            assert!(cfg["provider"].get("api_key").is_none());
            assert_eq!(cfg["provider"]["base_url"], "");
            continue;
        }
        cfg.as_object_mut().unwrap().remove("inference");
        cfg.as_object_mut().unwrap().remove("enterprise");
        cfg["provider"]["base_url"] = json!("https://new.test/v1");
        http.put(&url)
            .bearer_auth("test")
            .header("x-ea-session-token", token)
            .json(&cfg)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let persisted: DaemonConfig =
            toml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(persisted.inference.max_pending, 17);
        assert!(persisted.provider.api_key.is_none());
    }
    let rollout = data.path().join("rollout.jsonl");
    std::fs::write(&rollout,r#"{"seq":1,"timestamp_ms":1,"session_id":"s","msg":{"type":"turn_completed","turn_id":"t","status":"completed","usage":{"prompt_tokens":10,"completion_tokens":4,"cached_tokens":2,"estimated_context_pct":1}}}"#).unwrap();
    let legacy = ea_core::read_rollout_events_after(&rollout, 0);
    assert!(
        matches!(&legacy[0].msg,EventMsg::TurnCompleted{usage,..} if usage.last_step.is_none() && usage.prompt_tokens==10)
    );
    let staging = tempfile::tempdir().unwrap();
    std::fs::write(
        staging.path().join("config.toml"),
        include_str!("../../../deploy/enterprise.example.toml"),
    )
    .unwrap();
    assert!(
        GatewayState::initialize(staging.path().into(), None)
            .err()
            .unwrap()
            .to_string()
            .contains("authorization")
    );
}
