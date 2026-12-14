//! Upload, turn routing, and vision serialization against a local OpenAI-compatible SSE endpoint.
use std::{path::Path, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::State,
    http::{StatusCode, header},
    response::IntoResponse,
    routing::post,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use ea_core::bot_router::{BotBusyPolicy, BotPromptMode, BotRouter, BotSendPromptRequest};
use ea_gateway::{GatewayState, build_router};
use ea_protocol::{
    AgentProfile, AttachmentRef, EventMsg, Op, ProviderConfig, ProviderKind, SessionMeta,
    Submission,
};
use reqwest::Client;
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::mpsc, time};

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
const RELEASE_BOT: &str = "agt_team_release_steward";
const VISION_REPLY: &str = "Received the red pixel.";
const TEXT_REPLY: &str = "I can respond from the text metadata.";

#[derive(Clone)]
struct Upstream {
    requests: mpsc::UnboundedSender<Value>,
    rejection: Option<StatusCode>,
}

async fn completion(
    State(state): State<Upstream>,
    Json(request): Json<Value>,
) -> impl IntoResponse {
    let has_image = request["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|msg| msg["content"].is_array());
    state.requests.send(request).unwrap();
    if let Some(status) = state.rejection.filter(|_| has_image) {
        return (
            status,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"Images unsupported"}"#.to_string(),
        );
    }
    let content = if has_image { VISION_REPLY } else { TEXT_REPLY };
    let delta = json!({"choices": [{"index": 0, "delta": {"content": content}}]});
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/event-stream")],
        format!("data: {delta}\n\ndata: [DONE]\n\n"),
    )
}

async fn bind(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

async fn setup(
    data: &Path,
    rejection: Option<StatusCode>,
) -> (Arc<GatewayState>, String, mpsc::UnboundedReceiver<Value>) {
    let (requests, rx) = mpsc::unbounded_channel();
    let upstream = bind(
        Router::new()
            .route("/v1/chat/completions", post(completion))
            .with_state(Upstream {
                requests,
                rejection,
            }),
    )
    .await;
    let state = GatewayState::initialize(data.to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig {
        kind: ProviderKind::OpenAiCompat,
        base_url: format!("{upstream}/v1"),
        model: "test-vision".into(),
        ..ProviderConfig::mock_default()
    };
    let gateway = bind(build_router(state.clone())).await;
    (state, gateway, rx)
}

async fn login(client: &Client, gateway: &str) -> String {
    let result: Value = client
        .post(format!("{gateway}/api/auth/login"))
        .json(&json!({"employee_id":"E1001", "password":"123456"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    result["session_token"].as_str().unwrap().to_string()
}

async fn create_session(
    client: &Client,
    gateway: &str,
    token: &str,
    agent_id: &str,
) -> SessionMeta {
    client
        .post(format!("{gateway}/api/agents/{agent_id}/sessions"))
        .header("X-EA-Session-Token", token)
        .json(&json!({"mode":"execute"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn upload(
    client: &Client,
    gateway: &str,
    token: &str,
    session: &SessionMeta,
    filename: &str,
    encoded: &str,
) -> AttachmentRef {
    client
        .post(format!(
            "{gateway}/api/sessions/{}/attachments",
            session.session_id
        ))
        .header("X-EA-Session-Token", token)
        .json(&json!({ "filename": filename, "data_base64": encoded }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn submit(
    client: &Client,
    gateway: &str,
    token: &str,
    session: &SessionMeta,
    attachments: Vec<AttachmentRef>,
    mentions: Vec<String>,
    prompt: &str,
) -> reqwest::Response {
    client
        .post(format!(
            "{gateway}/api/sessions/{}/submit",
            session.session_id
        ))
        .header("X-EA-Session-Token", token)
        .json(&Submission {
            id: uuid::Uuid::new_v4().to_string(),
            session_id: session.session_id.clone(),
            op: Op::UserTurn {
                prompt: prompt.to_string(),
                attachments,
                mentioned_agent_ids: mentions,
                author: None,
                reply_to_seq: None,
                client_turn_id: None,
                display_text: None,
                initiator: None,
                delivery_mode: None,
                in_reply_to_message_id: None,
                client_stream_id: None,
                client_seq: None,
                pending_attachments: Vec::new(),
            },
        })
        .send()
        .await
        .unwrap()
}

async fn next_request(rx: &mut mpsc::UnboundedReceiver<Value>) -> Value {
    time::timeout(Duration::from_secs(15), rx.recv())
        .await
        .expect("upstream request timeout")
        .unwrap()
}

fn assert_received_image(request: &Value) -> &str {
    let messages = request["messages"].as_array().unwrap();
    let content = messages
        .iter()
        .rev()
        .find_map(|msg| msg["content"].as_array())
        .unwrap();
    assert_eq!(content.len(), 2);
    assert_eq!(content[0]["type"], "text");
    assert_eq!(content[1]["type"], "image_url");
    let url = content[1]["image_url"]["url"].as_str().unwrap();
    let encoded = url.strip_prefix("data:image/png;base64,").unwrap();
    assert_eq!(
        STANDARD.decode(encoded).unwrap(),
        STANDARD.decode(PNG).unwrap()
    );
    content[0]["text"].as_str().unwrap()
}

async fn wait_reply(data: &Path, session: &SessionMeta, expected: &str) {
    let path = data
        .join("sessions")
        .join(&session.session_id)
        .join("rollout.jsonl");
    time::timeout(Duration::from_secs(15), async {
        loop {
            let mut content = String::new();
            for event in ea_core::read_rollout_events_after(&path, 0) {
                match event.msg {
                    EventMsg::TextDelta { delta, .. } => content.push_str(&delta),
                    EventMsg::TurnCompleted { .. } if content.contains(expected) => return,
                    _ => {}
                }
            }
            time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("No reply {expected:?} in {}", path.display()));
}

#[tokio::test]
async fn direct_and_group_turns_send_real_pixels_and_history_stores_only_references() {
    let data = tempfile::tempdir().unwrap();
    let (_state, gateway, mut requests) = setup(data.path(), None).await;
    let client = Client::new();
    let token = login(&client, &gateway).await;
    let personal = create_session(&client, &gateway, &token, "agt_personal_muse").await;
    let notes = STANDARD.encode("Uploaded alongside the image.");
    let (image, context) = tokio::join!(
        upload(&client, &gateway, &token, &personal, "pixel.jpg", PNG),
        upload(&client, &gateway, &token, &personal, "context.txt", &notes),
    );

    let mut client_ref = image.clone();
    client_ref.storage_path = "ignored-client-path.jpg".into();
    submit(
        &client,
        &gateway,
        &token,
        &personal,
        vec![client_ref, context],
        vec![],
        "",
    )
    .await
    .error_for_status()
    .unwrap();
    let request = next_request(&mut requests).await;
    let text = assert_received_image(&request);
    assert!(text.contains("Please inspect the attached image(s)/file(s) and respond."));
    assert!(text.contains("<system-reminder>"));
    assert!(text.contains("Uploaded alongside the image."));
    assert!(!text.contains("ignored-client-path.jpg"));
    wait_reply(data.path(), &personal, VISION_REPLY).await;
    let history = std::fs::read_to_string(
        data.path()
            .join("sessions")
            .join(&personal.session_id)
            .join("history.json"),
    )
    .unwrap();
    assert!(history.contains(&image.attachment_id));
    assert!(history.contains("storage_path"));
    assert!(!history.contains(PNG));

    let group: AgentProfile = client
        .post(format!("{gateway}/api/groups"))
        .header("X-EA-Session-Token", &token)
        .json(&json!({
            "name":"Visual review",
            "member_agent_ids":["agt_personal_muse", RELEASE_BOT],
            "primary_agent_id":"agt_personal_muse"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let room = create_session(&client, &gateway, &token, &group.id).await;
    let mentions = vec![RELEASE_BOT.to_string()];
    let cross_session = submit(
        &client,
        &gateway,
        &token,
        &room,
        vec![image],
        mentions.clone(),
        "Inspect image.",
    )
    .await;
    assert_eq!(cross_session.status(), StatusCode::FORBIDDEN);
    let group_image = upload(&client, &gateway, &token, &room, "room.png", PNG).await;
    submit(
        &client,
        &gateway,
        &token,
        &room,
        vec![group_image],
        mentions,
        "Inspect the room image.",
    )
    .await
    .error_for_status()
    .unwrap();
    assert!(
        assert_received_image(&next_request(&mut requests).await)
            .contains("Inspect the room image.")
    );
    wait_reply(data.path(), &room, VISION_REPLY).await;
}

#[tokio::test]
async fn svg_is_passed_as_text_and_delegate_receives_copied_raster() {
    let data = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let (state, gateway, mut requests) = setup(data.path(), None).await;
    let client = Client::new();
    let token = login(&client, &gateway).await;
    let personal = create_session(&client, &gateway, &token, "agt_personal_muse").await;
    let svg = "<svg xmlns='http://www.w3.org/2000/svg'><circle r='5'/></svg>";
    let attachment = upload(
        &client,
        &gateway,
        &token,
        &personal,
        "shape.svg",
        &STANDARD.encode(svg),
    )
    .await;
    submit(
        &client,
        &gateway,
        &token,
        &personal,
        vec![attachment],
        vec![],
        "Inspect SVG.",
    )
    .await
    .error_for_status()
    .unwrap();
    let request = next_request(&mut requests).await;
    let text = request["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_str()
        .unwrap();
    assert!(text.contains("<file_preview name=\"shape.svg\">"));
    assert!(text.contains(svg));
    wait_reply(data.path(), &personal, TEXT_REPLY).await;

    std::fs::write(
        workspace.path().join("delegated.png"),
        STANDARD.decode(PNG).unwrap(),
    )
    .unwrap();
    let result = state
        .bot_router
        .send_prompt(BotSendPromptRequest {
            sender_session_id: "test-sender".to_string(),
            sender_agent_id: None,
            sender_attempt_id: "delegate-vision".to_string(),
            caller_principal_id: "usr_alice".to_string(),
            sender_workspace_cwd: workspace.path().to_path_buf(),
            target_agent: RELEASE_BOT.to_string(),
            prompt: "Review the delegated image.".to_string(),
            mode: BotPromptMode::Blocking,
            on_busy: BotBusyPolicy::Queue,
            paths: vec!["delegated.png".to_string()],
            timeout_secs: 15,
            room_session_id: None,
            root_run_id: None,
            parent_step_key: None,
            audience_scope: None,
            expected_job_code: None,
        })
        .await
        .unwrap();
    assert!(result.finished);
    assert!(assert_received_image(&next_request(&mut requests).await).contains("delegated.png"));
}

#[tokio::test]
async fn deepseek_and_compatible_endpoints_keep_their_model_when_retrying_images_as_text() {
    use ProviderKind::{DeepSeek, OpenAiCompat};
    for (kind, rejection) in [
        (OpenAiCompat, Some(StatusCode::BAD_REQUEST)),
        (OpenAiCompat, Some(StatusCode::UNPROCESSABLE_ENTITY)),
        (DeepSeek, None),
        (DeepSeek, Some(StatusCode::BAD_REQUEST)),
        (DeepSeek, Some(StatusCode::UNPROCESSABLE_ENTITY)),
    ] {
        let data = tempfile::tempdir().unwrap();
        let (state, gateway, mut requests) = setup(data.path(), rejection).await;
        let model = if kind == DeepSeek {
            let mut config = state.config.write();
            config.provider.kind = DeepSeek;
            config.provider.model = "deepseek-flash".into();
            config.provider.api_key = Some("mock-deepseek-key".into());
            "deepseek-flash"
        } else {
            "test-vision"
        };
        let client = Client::new();
        let token = login(&client, &gateway).await;
        let session = create_session(&client, &gateway, &token, "agt_personal_muse").await;
        let image = upload(&client, &gateway, &token, &session, "pixel.png", PNG).await;
        submit(
            &client,
            &gateway,
            &token,
            &session,
            vec![image],
            vec![],
            "Please describe this.",
        )
        .await
        .error_for_status()
        .unwrap();
        let request = next_request(&mut requests).await;
        assert_eq!(request["model"], model);
        assert_received_image(&request);
        if rejection.is_some() {
            let retried = next_request(&mut requests).await;
            assert_eq!(retried["model"], model);
            let messages = retried["messages"].as_array().unwrap();
            assert!(messages.iter().all(|msg| msg["content"].is_string()));
            let text = messages.last().unwrap()["content"].as_str().unwrap();
            assert!(text.contains("model endpoint only accepts text"));
            assert!(text.contains("pixel.png"));
            wait_reply(data.path(), &session, TEXT_REPLY).await;
        } else {
            wait_reply(data.path(), &session, VISION_REPLY).await;
        }
        assert!(requests.try_recv().is_err());
    }
}
