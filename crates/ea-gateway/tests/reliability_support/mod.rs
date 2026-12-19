//! HTTP/SSE against the real session actor, scheduler and file tool. No external model.
use axum::{Json, Router, routing::post};
use ea_gateway::GatewayState;
pub use ea_protocol::TurnEndStatus;
use ea_protocol::{AgentMode, ProviderConfig, SecurityPreset};
pub use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

pub async fn probe(
    prompt: &str,
    file_size: usize,
    script: impl Fn(usize, &Value) -> String + Send + Sync + 'static,
) -> (TurnEndStatus, Vec<Value>) {
    series(prompt, file_size, 1, script).await
}
pub async fn series(
    prompt: &str,
    file_size: usize,
    turns: usize,
    script: impl Fn(usize, &Value) -> String + Send + Sync + 'static,
) -> (TurnEndStatus, Vec<Value>) {
    run_series(prompt, file_size, turns, 1, script).await
}
pub async fn run_series(
    prompt: &str,
    file_size: usize,
    turns: usize,
    segments: u32,
    script: impl Fn(usize, &Value) -> String + Send + Sync + 'static,
) -> (TurnEndStatus, Vec<Value>) {
    with_policy(prompt, file_size, turns, ea_protocol::InferenceConfig {
        max_task_segments: segments,
        ..Default::default()
    }, script).await
}

pub async fn with_policy(
    prompt: &str,
    file_size: usize,
    turns: usize,
    limits: ea_protocol::InferenceConfig,
    script: impl Fn(usize, &Value) -> String + Send + Sync + 'static,
) -> (TurnEndStatus, Vec<Value>) {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let observed = requests.clone();
    let script = Arc::new(script);
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<Value>| {
            let mut all = observed.lock().unwrap();
            let reply = script(all.len(), &body);
            all.push(body);
            async move { reply }
        }),
    );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider = ProviderConfig {
        base_url: format!("http://{}/v1", socket.local_addr().unwrap()),
        model: "context-test".into(),
        context_window: 128000,
        max_output_tokens: 8192,
        ..ProviderConfig::mac_studio_qwen_template()
    };
    let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let data = tempfile::tempdir().unwrap();
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("status.txt"), "v".repeat(file_size)).unwrap();
    let state = GatewayState::initialize(data.path().into(), None).unwrap();
    let segments = limits.max_task_segments;
    state.inference_scheduler.configure(limits);
    if file_size <= 8000 {
        for n in 0..100 {
            std::fs::write(
                ws.path().join(format!("item{n}.txt")),
                format!("item{n} {}", "v".repeat(file_size)),
            )
            .unwrap();
        }
    }
    let m = state
        .create_session_internal(
            None,
            ws.path().into(),
            AgentMode::Execute,
            Some(provider),
            Some(SecurityPreset::AutoSafe),
        )
        .await
        .unwrap();
    let h = state.sessions.get(&m.session_id).unwrap().clone();
    let mut outcome = TurnEndStatus::Completed;
    for i in 0..turns {
        let prompt = if turns == 1 {
            prompt.to_owned()
        } else {
            format!("turn-{i:03} {prompt}")
        };
        let sub = serde_json::from_value(
        json!({"id":format!("test-{i}"),"session_id":m.session_id,"op":{"type":"user_turn","prompt":prompt}}),
    )
    .unwrap();
        let end =
            tokio::time::timeout(Duration::from_secs(60), h.submit_tracked_turn(sub).unwrap())
                .await
                .unwrap()
                .unwrap();
        outcome = end;
        if outcome != TurnEndStatus::Completed {
            break;
        }
    }
    let end = outcome;
    if matches!(&end, TurnEndStatus::Failed { error } if error.contains("output_truncated")) {
        let log = data.path().join("sessions").join(&m.session_id).join("rollout.jsonl");
        let events = std::fs::read_to_string(log).unwrap();
        let types: Vec<_> = events.lines().map(|line| {
            let event: Value = serde_json::from_str(line).unwrap();
            event["msg"]["type"].as_str().unwrap().to_owned()
        }).collect();
        assert!(!types.iter().any(|t| t == "error"));
        assert_eq!(types.iter().filter(|t| *t == "turn_completed").count(), turns);
    }
    if segments > 1 && end == TurnEndStatus::Completed {
        let dir = data
            .path()
            .join("sessions")
            .join(&m.session_id)
            .join("task-progress");
        let path = std::fs::read_dir(dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let v: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(v["budget"]["segment"].as_u64().unwrap() >= 3);
        assert!(v["budget"]["generated"].as_u64().unwrap() > 65536);
        assert_eq!(v["state"], "completed");
    }
    h.shutdown();
    server.abort();
    (end, std::mem::take(&mut *requests.lock().unwrap()))
}
pub fn frame(delta: Value, reason: Option<&str>, usage: bool) -> String {
    let mut v = json!({"choices":[{"delta":delta,"finish_reason":reason}]});
    if usage {
        v["usage"] =
            json!({"prompt_tokens":10,"completion_tokens":if reason==Some("length"){4096}else{10}})
    }
    format!("data: {v}\n\ndata: [DONE]\n\n")
}
pub fn read(n: usize, usage: bool) -> String {
    frame(
        json!({"tool_calls":[{"index":0,"id":format!("read{n}"),"type":"function","function":{"name":"read_file","arguments":"{\"path\":\"status.txt\"}"}}]}),
        Some("tool_calls"),
        usage,
    )
}

pub fn next_file(n: usize, usage: bool) -> String {
    read(n, usage).replace("status.txt", &format!("item{n}.txt"))
}
