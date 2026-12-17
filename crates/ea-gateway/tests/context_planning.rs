//! HTTP/SSE against the real session actor, scheduler and file tool. No external model.
use axum::{Json, Router, routing::post};
use ea_gateway::GatewayState;
use ea_protocol::{AgentMode, ProviderConfig, SecurityPreset, TurnEndStatus};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

async fn probe(
    prompt: &str,
    file_size: usize,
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
    let sub = serde_json::from_value(
        json!({"id":"test","session_id":m.session_id,"op":{"type":"user_turn","prompt":prompt}}),
    )
    .unwrap();
    let end = tokio::time::timeout(Duration::from_secs(60), h.submit_tracked_turn(sub).unwrap())
        .await
        .unwrap()
        .unwrap();
    h.shutdown();
    server.abort();
    (end, std::mem::take(&mut *requests.lock().unwrap()))
}
fn frame(delta: Value, reason: Option<&str>, usage: bool) -> String {
    let mut v = json!({"choices":[{"delta":delta,"finish_reason":reason}]});
    if usage {
        v["usage"] =
            json!({"prompt_tokens":10,"completion_tokens":if reason==Some("length"){4096}else{10}})
    }
    format!("data: {v}\n\ndata: [DONE]\n\n")
}
fn read(n: usize, usage: bool) -> String {
    frame(
        json!({"tool_calls":[{"index":0,"id":format!("read{n}"),"type":"function","function":{"name":"read_file","arguments":"{\"path\":\"status.txt\"}"}}]}),
        Some("tool_calls"),
        usage,
    )
}
#[tokio::test]
async fn eof_is_not_completion() {
    let (end, requests) = probe("report", 1, |_, _| {
        "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n".into()
    })
    .await;
    assert!(matches!(end, TurnEndStatus::Failed { .. }), "{end:?}");
    assert_eq!(requests.len(), 1);
}
#[tokio::test]
async fn length_is_not_completion() {
    let (end, requests) = probe("report", 1, |_, _| {
        frame(json!({"content":"partial"}), Some("length"), true)
    })
    .await;
    assert!(matches!(end, TurnEndStatus::Failed { .. }), "{end:?}");
    assert!((1..=3).contains(&requests.len()));
}
#[tokio::test]
async fn budget_boundaries() {
    for usage in [false, true] {
        let (end, requests) = probe("read status", 5, move |n, _| read(n, usage)).await;
        assert!(
            matches!(end,TurnEndStatus::Failed{ref error} if error.contains("steps")),
            "{end:?} {}",
            requests.len()
        );
        assert_eq!(requests.len(), 32);
    }
}
#[tokio::test]
async fn context_boundary() {
    for (text, size) in [("x".repeat(120000), 0), ("read status".into(), 110000)] {
        let (end, requests) = probe(&text, size, |n, _| read(n, true)).await;
        assert!(
            matches!(end,TurnEndStatus::Failed{ref error} if error.contains("context")),
            "{end:?} {}",
            requests.len()
        );
        assert_eq!(requests.len(), usize::from(size > 0));
    }
}

#[tokio::test]
async fn summary_endpoint_matrix() {
    for summary in ["brief".to_owned(), String::new(), "x".repeat(8000)] {
        let empty = summary.is_empty();
        let (end, requests) = probe("read status", 8000, move |n, body| {
            if body["messages"][0]["content"]
                .as_str()
                .unwrap_or("")
                .contains("Summarize the ongoing")
            {
                frame(json!({"content":summary}), Some("stop"), true)
            } else if n >= 12 {
                frame(json!({"content":"complete"}), Some("stop"), true)
            } else {
                read(n, true)
            }
        })
        .await;
        let summaries = requests
            .iter()
            .filter(|b| {
                b["messages"][0]["content"]
                    .as_str()
                    .unwrap_or("")
                    .contains("Summarize the ongoing")
            })
            .count();
        assert!(summaries > 0 && summaries <= 8, "{end:?}, {summaries}");
        if empty {
            assert!(
                matches!(end,TurnEndStatus::Failed{ref error} if error.contains("context")),
                "{end:?}"
            );
        } else {
            assert_eq!(end, TurnEndStatus::Completed);
        }
    }
}
