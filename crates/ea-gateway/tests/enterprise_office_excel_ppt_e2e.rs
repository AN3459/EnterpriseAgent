//! Office tool loop, authenticated templates, WebSocket deliveries, and remote previews.
use std::{path::Path, sync::Arc, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use ea_core::office::{compose, render::RenderRuntime, templates};
use ea_gateway::{GatewayState, build_router};
use ea_llm::{
    LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk, ToolCallSpec,
    ToolDefinition,
};
use ea_protocol::{
    AgentMode, AttachmentRef, Event, EventMsg, Op, ProviderConfig, SecurityPreset, Submission,
};
use futures_util::StreamExt;
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex, mpsc},
    time::timeout,
};
use tokio_util::sync::CancellationToken;

#[path = "../../ea-core/src/office/test_fixture.rs"]
mod test_fixture;

const SCENARIO: &str = "EA_OFFICE_E2E_SCENARIO";
const FLOW: &str = "office_workflow_upload_patch_render_deliver_and_preview";

async fn start(state: Arc<GatewayState>) -> anyhow::Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
    Ok(format!("http://{address}"))
}

async fn login(client: &Client, base: &str, employee: &str) -> anyhow::Result<String> {
    let body: Value = client
        .post(format!("{base}/api/auth/login"))
        .json(&json!({
            "employee_id":employee,"password":"123456",
        }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(body["session_token"].as_str().unwrap().to_owned())
}

#[test]
#[cfg(unix)]
fn mock_and_unavailable_renderers_exercise_the_same_gateway_workflow() -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let fixture = tempfile::tempdir()?;
    let lo = fixture.path().join("soffice");
    let python = fixture.path().join("python3");
    let png = fixture.path().join("frame.png");
    std::fs::write(&png,STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC")?)?;
    std::fs::write(
        &lo,
        br#"#!/bin/sh
case "$1" in -env:UserInstallation=file:*) ;; *) exit 7 ;; esac
printf 'fixture PDF' > "$TMPDIR/source.pdf"
"#,
    )?;
    std::fs::write(
        &python,
        format!(
            "#!/bin/sh\n/bin/cp '{}' \"$5/page_1.png\"\nprintf '1\\n'\n",
            png.display()
        ),
    )?;
    for path in [&lo, &python] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    let run = |case: &str| -> anyhow::Result<()> {
        let output = std::process::Command::new(std::env::current_exe()?)
            .args(["--exact", FLOW, "--nocapture"])
            .env(SCENARIO, case)
            .env("EA_SOFFICE_BIN", &lo)
            .env("PATH", "/usr/bin:/bin")
            .env("EA_OFFICE_PYTHON", &python)
            .output()?;
        assert!(
            output.status.success(),
            "renderer scenario {case}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(())
    };
    run("mock")?;
    std::fs::write(&lo, "#!/bin/sh\nexit 1\n")?;
    run("fallback")?;
    Ok(())
}

struct WorkflowLlm {
    workbook_path: Mutex<Option<String>>,
    calls: Mutex<Vec<Vec<LlmMessage>>>,
    template_id: Mutex<String>,
}

fn call(name: &str, args: Value) -> ToolCallSpec {
    ToolCallSpec {
        id: format!("tool_{name}"),
        name: name.into(),
        arguments: args.to_string(),
    }
}

#[async_trait::async_trait]
impl LlmClient for WorkflowLlm {
    async fn complete_streaming(
        &self,
        _config: &ProviderConfig,
        messages: &[LlmMessage],
        _tools: &[ToolDefinition],
        output: mpsc::UnboundedSender<StreamChunk>,
        _cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let mut calls = self.calls.lock().await;
        let stage = calls.len();
        calls.push(messages.to_vec());
        let input = self.workbook_path.lock().await.clone().unwrap();
        let template = self.template_id.lock().await.clone();
        let tools = match stage {
            0 => vec![call(
                "office_inspect",
                json!({"path":input,"sheet":"Q4","range":"A1:E6"}),
            )],
            1 => vec![
                call(
                    "office_edit",
                    json!({"operation":"excel_patch_cells","path":input,"output_path":"reports/quarter.xlsx","cells":[
                        {"sheet":"Q4","cell":"B3","value":100},{"sheet":1,"cell":"D8","formula":"SUM(B3:B5)"}
                    ]}),
                ),
                ToolCallSpec {
                    id: "tool_compose".into(),
                    ..call(
                        "office_edit",
                        json!({
                            "operation":"ppt_compose_from_template","template_id":template,"output_path":"reports/briefing.pptx","slides":[
                                {"layout":"cover","title":"Quarterly briefing","notes":"Confirm the figures"},
                                {"layout":"kpi_metrics","title":"Revenue rose","metrics":[{"label":"Revenue","value":"128万"}]},
                                {"layout":"data_table","title":"Results","table":{"headers":["Quarter","Value"],"rows":[["Q4",128]]}},
                                {"layout":"closing","title":"Next steps"}
                            ]
                        }),
                    )
                },
            ],
            2 => vec![
                call(
                    "office_render_preview",
                    json!({"path":"reports/briefing.pptx","pages":[1]}),
                ),
                call(
                    "office_inspect",
                    json!({"path":"reports/briefing.pptx","slide_number":1}),
                ),
            ],
            3 => vec![
                call(
                    "deliver_file",
                    json!({"path":"reports/quarter.xlsx","label":"Updated workbook"}),
                ),
                ToolCallSpec {
                    id: "tool_deck_delivery".into(),
                    ..call("deliver_file", json!({"path":"reports/briefing.pptx"}))
                },
            ],
            _ => Vec::new(),
        };
        let content = if tools.is_empty() {
            "Both files are ready."
        } else {
            ""
        };
        if !content.is_empty() {
            let _ = output.send(StreamChunk::Text(content.into()));
        }
        Ok(LlmResponse {
            content: content.into(),
            reasoning_content: None,
            tool_calls: tools,
            usage: LlmUsage::default(),
        })
    }
}

#[tokio::test]
async fn office_workflow_upload_patch_render_deliver_and_preview() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let data = folder.path().join("data");
    let workspace = folder.path().join("workspace");
    std::fs::create_dir_all(&workspace)?;
    let workbook = folder.path().join("source.xlsx");
    test_fixture::write_workbook(&workbook)?;
    let llm = Arc::new(WorkflowLlm {
        workbook_path: Mutex::new(None),
        calls: Mutex::new(vec![]),
        template_id: Mutex::new(String::new()),
    });
    let state = GatewayState::initialize_with_llm(data.clone(), None, llm.clone())?;
    let base = start(state.clone()).await?;
    let client = Client::new();
    let admin = login(&client, &base, "E1001").await?;
    let bot_admin = login(&client, &base, "E1002").await?;
    let member = login(&client, &base, "E1003").await?;
    let api = format!("{base}/api/office/ppt-templates");
    assert_eq!(
        client.get(&api).send().await?.status(),
        StatusCode::UNAUTHORIZED
    );
    let global: Vec<templates::Template> = client
        .get(&api)
        .header("X-EA-Session-Token", &member)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(global.len(), 3);
    let template_path = templates::source(&data, "corporate_cobalt", None).unwrap();
    let brand = folder.path().join("brand.pptx");
    compose::compose(
        &template_path,
        &brand,
        &json!({"slides":[{"layout":"cover","title":"Brand master"}]}),
        Some("corporate_cobalt"),
    )?;
    let upload = json!({"name":"Company Summit","description":"Company template","data_base64":STANDARD.encode(std::fs::read(&brand)?)});
    let put = |token: &str, body: &Value| {
        client
            .post(&api)
            .header("X-EA-Session-Token", token)
            .json(body)
    };
    assert_eq!(
        put(&member, &upload).send().await?.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        put(&admin, &json!({"name":"Invalid","data_base64":"YWJj"}))
            .send()
            .await?
            .status(),
        StatusCode::BAD_REQUEST
    );
    let custom: templates::Template = put(&bot_admin, &upload)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(custom.layouts.len(), 11);
    assert!(
        custom
            .layouts
            .iter()
            .any(|layout| layout.name == "cover" && !layout.slots.is_empty())
    );
    *llm.template_id.lock().await = custom.id.clone();
    assert_eq!(
        client
            .delete(format!("{api}/corporate_cobalt"))
            .header("X-EA-Session-Token", &admin)
            .send()
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );

    let session = state
        .create_session_for_agent(
            None,
            Some(workspace.clone()),
            Some(AgentMode::Execute),
            Some(ProviderConfig::mock_default()),
            Some(SecurityPreset::AutoSafe),
            Some("agt_personal_muse".into()),
            Some("usr_alice".into()),
            Some(false),
        )
        .await?;
    let url = format!("{base}/api/sessions/{}", session.session_id);
    let attachment: AttachmentRef = client
        .post(format!("{url}/attachments"))
        .header("X-EA-Session-Token", &admin)
        .json(
            &json!({"filename":"Q4.xlsx","data_base64":STANDARD.encode(std::fs::read(&workbook)?)}),
        )
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(attachment.office_count, Some(2));
    *llm.workbook_path.lock().await = Some(attachment.storage_path.clone());
    let ws_url = format!(
        "{}/ws?session_id={}&after_seq=0&session_token={admin}",
        base.replace("http:", "ws:"),
        session.session_id
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await?;
    client
        .post(format!("{url}/submit"))
        .header("X-EA-Session-Token", &admin)
        .json(&Submission {
            id: "office-e2e".into(),
            session_id: session.session_id.clone(),
            op: Op::UserTurn {
                prompt: "Update the attached workbook, compose a deck, and deliver both".into(),
                attachments: vec![attachment],
                author: None,
                mentioned_agent_ids: vec![],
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
        .await?
        .error_for_status()?;
    let (deliveries, started) = timeout(Duration::from_secs(100), async {
        let mut deliveries = Vec::new();
        let mut started = 0;
        while let Some(Ok(message)) = socket.next().await {
            let Ok(text) = message.to_text() else {
                continue;
            };
            let Ok(event) = serde_json::from_str::<Event>(text) else {
                continue;
            };
            match event.msg {
                EventMsg::TurnStarted { .. } => started += 1,
                EventMsg::AssistantAttachmentDelivered {
                    attachment, label, ..
                } => deliveries.push((attachment, label)),
                EventMsg::TurnCompleted { .. } => break,
                _ => {}
            }
        }
        (deliveries, started)
    })
    .await?;
    let calls = llm.calls.lock().await;
    assert_eq!(calls.len(), 5, "{calls:#?}");
    let initial = calls[0]
        .iter()
        .find_map(|m| match m {
            LlmMessage::User { content, .. } if content.contains("<office_workbook_map") => {
                Some(content)
            }
            _ => None,
        })
        .unwrap();
    assert!(
        initial.contains("Q4")
            && initial.contains("明细")
            && initial.contains("=SUM(B3:B5)")
            && initial.contains("E2")
    );
    assert!(calls[0].iter().any(|m|matches!(m,LlmMessage::User{content,..} if content.contains("<office_ppt_templates>") && content.contains("Company Summit"))));
    let inspection = calls[1]
        .iter()
        .find_map(|m| match m {
            LlmMessage::Tool { name, content, .. } if name == "office_inspect" => Some(
                serde_json::from_str::<Value>(
                    content.split("\n\n<system-reminder>").next().unwrap(),
                )
                .unwrap(),
            ),
            _ => None,
        })
        .unwrap();
    assert!(
        inspection["sheet"]["cells"]
            .as_array()
            .unwrap()
            .iter()
            .any(|cell| cell["cell"] == "B6"
                && cell["value"] == "60"
                && cell["formula"] == "=SUM(B3:B5)")
    );
    let visual = &calls[3];
    let assistant = visual.iter().rposition(|m|matches!(m,LlmMessage::Assistant{tool_calls,..} if tool_calls.iter().any(|t|t.name=="office_render_preview"))).unwrap();
    let report = match &visual[assistant + 1] {
        LlmMessage::Tool { name, content, .. } if name == "office_render_preview" => {
            serde_json::from_str::<Value>(content)?
        }
        other => panic!("Expected render tool, got {other:?}"),
    };
    assert!(matches!(&visual[assistant+2],LlmMessage::Tool{name,..} if name=="office_inspect"));
    let runtime = RenderRuntime::discover();
    let scenario = std::env::var(SCENARIO).unwrap_or_default();
    let expected_visual = scenario == "mock"
        || (scenario != "fallback"
            && runtime.soffice.is_some()
            && (runtime.pdftoppm.is_some() || runtime.python.is_some()));
    assert_eq!(
        report["visual_renderer_available"], expected_visual,
        "{report}"
    );
    if expected_visual {
        assert!(
            matches!(&visual[assistant+3],LlmMessage::User{content,images} if
            content.starts_with("<visual_inspection_frames>") && images.len()==1 &&
            ea_core::office::render::read_frame(Path::new(&images[0].storage_path),1).is_ok())
        );
    } else {
        assert_eq!(visual.len(), assistant + 3);
        assert_eq!(
            report["static_report"]["slides"].as_array().unwrap().len(),
            4
        );
    }
    drop(calls);
    assert_eq!(started, 1);
    assert_eq!(deliveries.len(), 2);
    for (file, label) in deliveries {
        let leaf = format!("{url}/attachments/{}", file.attachment_id);
        let preview: Value = client
            .get(format!("{leaf}/office-preview"))
            .header("X-EA-Session-Token", &admin)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let bytes = client
            .get(format!("{leaf}/download"))
            .header("X-EA-Session-Token", &admin)
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        assert_eq!(bytes.as_ref(), std::fs::read(&file.storage_path)?);
        assert_eq!(
            client
                .get(format!("{leaf}/office-preview"))
                .header("X-EA-Session-Token", &member)
                .send()
                .await?
                .status(),
            StatusCode::FORBIDDEN
        );
        if file.filename.ends_with(".xlsx") {
            assert_eq!(label.as_deref(), Some("Updated workbook"));
            assert_eq!(preview["sheets"].as_array().unwrap().len(), 2);
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes))?;
            let mut xml = String::new();
            use std::io::Read;
            archive
                .by_name("xl/worksheets/sheet1.xml")?
                .read_to_string(&mut xml)?;
            assert!(
                xml.contains(r#"r="B3" s="3"><v>100"#)
                    && xml.contains("mergeCells")
                    && !xml.contains("<v>60</v>")
            );
            xml.clear();
            archive
                .by_name("xl/workbook.xml")?
                .read_to_string(&mut xml)?;
            assert!(xml.contains(r#"fullCalcOnLoad="1""#));
        } else {
            assert_eq!(preview["deck"]["slides"].as_array().unwrap().len(), 4);
            assert_eq!(preview["deck"]["slides"][0]["notes"], "Confirm the figures");
            let slide: Value = client
                .get(format!("{leaf}/office-preview?page=1"))
                .header("X-EA-Session-Token", &admin)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            assert_eq!(slide["image_data_url"].is_string(), expected_visual);
        }
    }
    let csv: AttachmentRef = client.post(format!("{url}/attachments"))
        .header("X-EA-Session-Token", &admin)
        .json(&json!({"filename":"Revenue.csv","data_base64":STANDARD.encode("Name,Revenue\nSubscriptions,128\n")}))
        .send().await?.error_for_status()?.json().await?;
    let csv_preview: Value = client
        .get(format!(
            "{url}/attachments/{}/office-preview",
            csv.attachment_id
        ))
        .header("X-EA-Session-Token", &admin)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(csv_preview["sheets"][0]["name"], "Revenue");
    assert_eq!(csv_preview["sheets"][0]["cells"][3]["value"], "128");

    let scoped:templates::Template = put(&admin,&json!({
        "agent_id":"agt_personal_muse","name":"Private Brand","data_base64":upload["data_base64"],
    })).send().await?.error_for_status()?.json().await?;
    assert!(templates::source(&data, &scoped.id, Some("agt_personal_muse")).is_some());
    assert!(templates::source(&data, &scoped.id, Some("agt_team_release_steward")).is_none());
    let member_list: Value = client
        .get(&api)
        .header("X-EA-Session-Token", &member)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert!(
        !member_list
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == scoped.id)
    );
    assert_eq!(
        client
            .delete(format!("{api}/{}", scoped.id))
            .header("X-EA-Session-Token", &bot_admin)
            .send()
            .await?
            .status(),
        StatusCode::FORBIDDEN
    );
    assert!(
        client
            .delete(format!("{api}/{}", custom.id))
            .header("X-EA-Session-Token", &bot_admin)
            .send()
            .await?
            .status()
            .is_success()
    );
    Ok(())
}
