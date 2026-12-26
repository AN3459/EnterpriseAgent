//! Group Boro isolation, Muse brain docs RBAC and markdown round-trip acceptance tests.

use std::sync::Arc;

use ea_gateway::{GatewayState, build_router};
use ea_protocol::{AgentKind, MemoryScope, MemoryTier, ProviderConfig};
use reqwest::Client;
use serde_json::{Value, json};

const ALICE: (&str, &str) = ("X-EA-Principal", "usr_alice");
const BOB: (&str, &str) = ("X-EA-Principal", "usr_bob");

async fn start_server(state: Arc<GatewayState>) -> (Client, String) {
    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (Client::new(), format!("http://{addr}"))
}

fn mock_state(data: &std::path::Path) -> Arc<GatewayState> {
    let state = GatewayState::initialize(data.to_path_buf(), None).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    state
}

async fn agents(client: &Client, base: &str) -> Vec<ea_protocol::AgentProfile> {
    client
        .get(format!("{base}/api/agents"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn brain_docs_rbac_markdown_round_trip_and_credential_rejection_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let bot_id = "agt_team_secops";

    let bob_soul: Value = client
        .get(format!("{base}/api/agents/{bot_id}/soul-doc"))
        .header(BOB.0, BOB.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_soul["can_edit"], false);
    assert!(bob_soul["markdown"].as_str().unwrap().contains("SOUL.md"));

    let bob_put = client
        .put(format!("{base}/api/agents/{bot_id}/soul-doc"))
        .header(BOB.0, BOB.1)
        .json(&json!({ "markdown": "# SOUL.md\n\n## Instructions\nBob hijack." }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_put.status(), reqwest::StatusCode::FORBIDDEN);

    let admin_soul: Value = client
        .put(format!("{base}/api/agents/{bot_id}/soul-doc"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "markdown": "# SOUL.md — Sec Fixer\n\n## Identity\n- **Name**: Sec Fixer\n- **Title**: Security Lead\n- **Role**: security-lead\n- **Description**: Guard the codebase.\n\n## Instructions\nAlways verify CVE evidence before patching.\n"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(admin_soul["can_edit"], true);
    let agent_after = state.agent_store.get(bot_id).unwrap().unwrap();
    assert_eq!(agent_after.title.as_deref(), Some("Security Lead"));
    assert!(agent_after.instructions.contains("CVE evidence"));

    let credential = client
        .put(format!("{base}/api/agents/{bot_id}/memory-doc"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "markdown": "# MEMORY.md\n\n## Summary\nUse sk-proj-SECRETVALUE1234567890 for deploys.\n\n## Standing Directives\n- [policy_key] Always pin dependencies.\n"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(credential.status(), reqwest::StatusCode::BAD_REQUEST);

    let memory_doc: Value = client
        .put(format!("{base}/api/agents/{bot_id}/memory-doc"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "markdown": "# MEMORY.md\n\n## Summary\nSecurity team requires mandatory CVE triage and pinned dependencies.\n\n## Standing Directives\n- [policy_key] Always pin dependencies.\n\n## Learned Facts & Timeline\n- [fact_key] Audit log retention is 90 days.\n"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(memory_doc["entry_count"], 2);
    assert_eq!(memory_doc["can_edit"], true);
    let summary = state
        .memory_store
        .get_team_context_summary(bot_id, 0)
        .unwrap();
    assert!(summary.prose.contains("mandatory CVE triage"));
    let records = state.memory_store.list_agent_scoped_only(bot_id, 10).unwrap();
    assert!(records.iter().any(|r| r.key == "policy_key"));
    assert!(records.iter().all(|r| r.scope == MemoryScope::Agent));
    assert!(records.iter().any(|r| r.tier == MemoryTier::Profile));

    let bob_memory = client
        .put(format!("{base}/api/agents/{bot_id}/memory-doc"))
        .header(BOB.0, BOB.1)
        .json(&json!({ "markdown": "# MEMORY.md\n\n## Summary\nBob was here." }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_memory.status(), reqwest::StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn group_boro_persona_and_isolated_memory_scope_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let roster = agents(&client, &base).await;
    let boro = roster
        .iter()
        .find(|a| a.kind == AgentKind::Personal)
        .expect("seeded personal Boro");

    let group: ea_protocol::AgentProfile = client
        .post(format!("{base}/api/groups"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "name": "Architecture Guild",
            "description": "Core platform decisions",
            "member_agent_ids": [boro.id, "agt_team_secops"],
            "primary_agent_id": boro.id,
            "human_member_ids": ["usr_alice", "usr_bob"],
            "client_nonce": "brain-group-1"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(group.title.as_deref().unwrap().contains("群聊协调助手"));
    assert_eq!(group.role.as_deref(), Some("group-coordinator"));
    assert!(group.instructions.contains("群聊专属"));
    let group_scope = format!("group_boro:{}", group.id);

    // Private Boro memory must never leak into the group document.
    let private_key = format!("private_{}", group.id);
    state
        .memory_store
        .upsert_detailed(
            MemoryScope::Agent,
            None,
            Some(&boro.id),
            Some("usr_alice"),
            &private_key,
            "PRIVATE_SENTINEL must never appear in group memory",
            vec![],
            MemoryTier::Profile,
            1,
        )
        .unwrap();
    let team_bot_before = state
        .memory_store
        .list_agent_scoped_only("agt_team_secops", 50)
        .unwrap();
    let principal = state.agent_store.resolve_principal("usr_alice");
    let original = ea_protocol::InferenceConfig::default();
    state.inference_scheduler.configure(ea_protocol::InferenceConfig {
        conversation_memory_writes: false,
        ..original.clone()
    });
    let scope = ea_gateway::group_room::group_boro_scope_id(&group.id);
    let before = state.memory_store.fact_revision(&scope).unwrap();
    ea_gateway::group_room::evolve_group_boro_memory_after_turn(
        &state, &group.id, &principal, "决定：禁止在暂停写入期间新增群规范。", &[],
    );
    assert_eq!(state.memory_store.fact_revision(&scope).unwrap(), before);
    state.inference_scheduler.configure(original);
    ea_gateway::group_room::evolve_group_boro_memory_after_turn(
        &state,
        &group.id,
        &principal,
        "决定：统一采用 PostgreSQL 16 作为新服务数据库，必须写入群规范。",
        &[("Boro".to_string(), "已记录该架构决策。".to_string())],
    );
    let group_doc: Value = client
        .get(format!("{base}/api/agents/{}/memory-doc", group.id))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let group_markdown = group_doc["markdown"].as_str().unwrap();
    assert!(group_markdown.contains("PostgreSQL 16"));
    assert!(!group_markdown.contains("PRIVATE_SENTINEL"));
    assert!(group_doc["entry_count"].as_u64().unwrap() >= 1);
    let group_records = state.memory_store.list_agent_scoped_only(&group_scope, 10).unwrap();
    assert!(group_records.iter().all(|r| r.agent_id.as_deref() == Some(group_scope.as_str())));
    let private_records = state.memory_store.list_agent_scoped_only(&boro.id, 10).unwrap();
    assert!(private_records.iter().any(|r| r.key == private_key));
    let team_bot_after = state
        .memory_store
        .list_agent_scoped_only("agt_team_secops", 50)
        .unwrap();
    assert_eq!(team_bot_before.len(), team_bot_after.len());
    assert_eq!(
        team_bot_before.iter().map(|r| r.key.clone()).collect::<Vec<_>>(),
        team_bot_after.iter().map(|r| r.key.clone()).collect::<Vec<_>>()
    );

    // Ordinary member can view but cannot edit the group SOUL.
    let bob_soul = client
        .get(format!("{base}/api/agents/{}/soul-doc", group.id))
        .header(BOB.0, BOB.1)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_soul.status(), reqwest::StatusCode::OK);
    let bob_view: Value = bob_soul.json().await.unwrap();
    assert_eq!(bob_view["can_edit"], false);
    let bob_put = client
        .put(format!("{base}/api/agents/{}/soul-doc", group.id))
        .header(BOB.0, BOB.1)
        .json(&json!({ "markdown": "# SOUL.md\n\n## Instructions\nBob hijack." }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_put.status(), reqwest::StatusCode::FORBIDDEN);

    let admin_memory = client
        .put(format!("{base}/api/agents/{}/memory-doc", group.id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "markdown": "# MEMORY.md\n\n## Summary\nGroup uses PostgreSQL 16.\n\n## Standing Directives\n- [db_policy] PostgreSQL 16 is mandatory.\n"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(admin_memory.status(), reqwest::StatusCode::OK);
}


#[tokio::test]
async fn group_boro_worker_evolves_scoped_memory_after_room_turn_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let roster = agents(&client, &base).await;
    let boro = roster
        .iter()
        .find(|a| a.kind == AgentKind::Personal)
        .expect("seeded personal Boro");
    let group: ea_protocol::AgentProfile = client
        .post(format!("{base}/api/groups"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "name": "Runtime Guild",
            "description": "Runtime decisions",
            "member_agent_ids": [boro.id],
            "primary_agent_id": boro.id,
            "human_member_ids": ["usr_alice"],
            "client_nonce": "brain-group-runtime-1"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let room: ea_protocol::SessionMeta = client
        .post(format!("{base}/api/agents/{}/sessions", group.id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    client
        .post(format!("{base}/api/sessions/{}/submit", room.session_id))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "id": "group-runtime-1",
            "session_id": room.session_id,
            "op": {
                "type": "user_turn",
                "prompt": "决定：本群统一采用 PostgreSQL 16，禁止回退到旧版本。"
            }
        }))
        .send()
        .await
        .unwrap();
    let rollout = data
        .path()
        .join("sessions")
        .join(&room.session_id)
        .join("rollout.jsonl");
    for _ in 0..100 {
        if rollout.exists()
            && std::fs::read_to_string(&rollout)
                .map(|raw| raw.contains("turn_completed"))
                .unwrap_or(false)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let scope = format!("group_boro:{}", group.id);
    let records = state.memory_store.list_agent_scoped_only(&scope, 20).unwrap();
    assert!(
        records.iter().any(|r| r.content.contains("PostgreSQL 16")),
        "group Boro should persist the room decision in its isolated scope; got {records:?}"
    );
    let doc: Value = client
        .get(format!("{base}/api/agents/{}/memory-doc", group.id))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(doc["markdown"].as_str().unwrap().contains("PostgreSQL 16"));
}


#[tokio::test]
async fn team_bot_memory_is_locked_for_members_and_admin_coaching_is_captured_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let bot = "agt_team_secops";
    const DIRECT: &str = "记住，在处理OSS任务时，一定要注意版本升级时带来的可能的问题，要查询官方文档之后，变更对应代码之后，再提交PR";
    const CHANGE: &str = "依赖升级的流程改为先查官方迁移指南，再修改调用点，跑完测试才能提交 PR。";
    const NATURAL: &str = "发版说明统一附上回滚步骤。";
    const ONCE: &str = "请把这份项目清单整理一下。";
    const INVALID: &str = "记住：所有变更都由两名开发者复核。";
    const PRIVATE: &str = "我是Alice，我一般早上9点上班，晚上6点下班，记得每天快下班的时候提醒我";
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    state.config.write().provider = ProviderConfig {
        base_url: format!("http://{}/v1", socket.local_addr().unwrap()),
        model: "teaching-test".into(),
        context_window: 128000,
        max_output_tokens: 4096,
        ..ProviderConfig::mac_studio_qwen_template()
    };
    const THIRTEENTH: &str = "Every deployment must include checksums.";
    const REPLACEMENT: &str = "Every change needs a regression test.";
    let cap = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cap_observed = cap.clone();
    let decisions = Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = decisions.clone();
    let app = axum::Router::new().route("/v1/chat/completions", axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
        let messages = body["messages"].as_array().unwrap();
        let last = messages.last().unwrap();
        if last["content"].as_str().is_some_and(|text|text.contains("12/12 rules")) {
            cap_observed.store(true,std::sync::atomic::Ordering::SeqCst);
        }
        let mut finish = "stop";
        let delta = if messages[0]["content"].as_str().unwrap().contains("Classify a Team Bot") {
            assert!(body["tools"].as_array().is_none_or(Vec::is_empty));
            assert_eq!(messages.len(),2);
            let input:Value=serde_json::from_str(last["content"].as_str().unwrap()).unwrap();
            let choice = match input["message"].as_str().unwrap() {
                THIRTEENTH|REPLACEMENT => {
                    assert_eq!(input["rules"].as_array().unwrap().len(),12);
                    if input["message"]==THIRTEENTH {json!({"action":"add"})} else {json!({"action":"revise","index":0})}
                }
                DIRECT|NATURAL => json!({"action":"add"}),
                CHANGE => {
                    assert_eq!(input["rules"],json!([DIRECT]));
                    json!({"action":"revise","index":0})
                }
                INVALID => json!({"action":"add","content":"assistant invented this"}),
                _ => json!({"action":"skip"}),
            };
            observed.lock().unwrap().push(input);
            json!({"content":choice.to_string()})
        } else if last["role"]=="user" && last["content"].as_str().unwrap().contains(INVALID) {
            // Neither a malformed classification nor an assistant's own
            // memory_save can confer a write, even with a known key.
            finish="tool_calls";
            json!({"tool_calls":[{"index":0,"id":"m","type":"function","function":{
                "name":"memory_save","arguments":json!({"scope":"agent","key":"rogue","content":"made up","expected_version":1,"revise":false}).to_string()
            }}]})
        } else {
            json!({"content":"Acknowledged"})
        };
        let frame=json!({"choices":[{"delta":delta,"finish_reason":finish}],"usage":{"prompt_tokens":10,"completion_tokens":3}});
        async move {format!("data: {frame}\n\ndata: [DONE]\n\n")}
    }));
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let (client, base) = start_server(state.clone()).await;
    let session = async |actor: &str| {
        let s: ea_protocol::SessionMeta = client
            .post(format!("{base}/api/agents/{bot}/sessions"))
            .header(ALICE.0, actor)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        s.session_id
    };
    let turn = async |actor: &str, sid: &str, n: usize, text: &str| {
        let log = data.path().join("sessions").join(sid).join("rollout.jsonl");
        let id = format!("{sid}-{n}");
        client.post(format!("{base}/api/sessions/{sid}/submit")).header(ALICE.0,actor)
            .json(&json!({"id":id,"session_id":sid,"op":{"type":"user_turn","prompt":text,"client_turn_id":id}}))
            .send().await.unwrap().error_for_status().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let events = std::fs::read_to_string(&log).unwrap_or_default();
                let msgs: Vec<_> = events
                    .lines()
                    .filter_map(|s| serde_json::from_str::<Value>(s).ok())
                    .map(|v| v["msg"].clone())
                    .collect();
                let ends: Vec<_> = msgs
                    .iter()
                    .filter(|v| v["type"] == "turn_completed")
                    .collect();
                if ends.len() >= n {
                    assert_eq!(ends.last().unwrap()["status"], "completed", "{ends:?}");
                    return msgs
                        .iter()
                        .filter(|v| v["stream"] == "memory_receipt")
                        .map(|v| {
                            serde_json::from_str::<Value>(v["chunk"].as_str().unwrap()).unwrap()
                        })
                        .collect::<Vec<_>>();
                }
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            }
        })
        .await
        .unwrap()
    };
    let bob = session(BOB.1).await;
    assert!(turn(BOB.1, &bob, 1, DIRECT).await.is_empty());
    assert!(decisions.lock().unwrap().is_empty());
    let alice = session(ALICE.1).await;
    assert!(turn(ALICE.1, &alice, 1, PRIVATE).await.is_empty());
    let saved = turn(ALICE.1, &alice, 2, DIRECT).await;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0]["status"], "saved");
    assert_eq!(saved[0]["scope"], "agent");
    let doc = || state.memory_store.memory_document(bot, None).unwrap();
    assert_eq!(doc().records[0].content, DIRECT);
    assert_eq!(doc().records[0].author_id.as_deref(), Some(ALICE.1));
    let mut admin = state.agent_store.resolve_principal(BOB.1);
    let old = admin.system_role;
    admin.system_role = ea_protocol::SystemRole::TeamBotAdmin;
    state.agent_store.upsert_principal(&admin).unwrap();
    // The same open conversation must observe both role changes.
    let teacher = bob;
    let changed = turn(BOB.1, &teacher, 2, CHANGE).await;
    assert_eq!(changed[0]["status"], "updated");
    assert_eq!(changed[0]["id"], saved[0]["id"]);
    assert_eq!(doc().records.len(), 1);
    assert_eq!(doc().records[0].author_id.as_deref(), Some(BOB.1));
    assert_eq!(doc().records[0].content, CHANGE);
    assert_eq!(turn(BOB.1, &teacher, 3, NATURAL).await.len(), 2);
    let version = doc().version;
    assert_eq!(turn(BOB.1, &teacher, 4, ONCE).await.len(), 2);
    let denied = turn(BOB.1, &teacher, 5, INVALID).await;
    assert_eq!(denied.last().unwrap()["status"], "denied");
    admin.system_role = old;
    state.agent_store.upsert_principal(&admin).unwrap();
    turn(BOB.1, &teacher, 6, DIRECT).await;
    state
        .inference_scheduler
        .configure(ea_protocol::InferenceConfig {
            conversation_memory_writes: false,
            ..Default::default()
        });
    turn(ALICE.1, &alice, 3, NATURAL).await;
    assert_eq!(doc().version, version);
    assert_eq!(doc().records.len(), 2);
    let view: Value = client
        .get(format!("{base}/api/agents/{bot}/memory-doc"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let markdown = view["markdown"].as_str().unwrap();
    assert!(markdown.contains(CHANGE) && markdown.contains(NATURAL));
    assert!(
        !markdown.contains(DIRECT) && !markdown.contains(PRIVATE) && !markdown.contains("made up")
    );
    assert_eq!(
        decisions
            .lock()
            .unwrap()
            .iter()
            .map(|v| v["message"].as_str().unwrap())
            .collect::<Vec<_>>(),
        [DIRECT, CHANGE, NATURAL, ONCE, INVALID]
    );
    state
        .inference_scheduler
        .configure(ea_protocol::InferenceConfig {
            conversation_memory_writes: true,
            ..Default::default()
        });
    for n in 2..12 {
        state
            .memory_store
            .commit_coaching(
                bot,
                ALICE.1,
                doc().version,
                &format!("key{n}"),
                &format!("Rule {n}"),
                false,
            )
            .unwrap();
    }
    let before = doc().version;
    let receipts = turn(ALICE.1, &alice, 4, THIRTEENTH).await;
    assert!(cap.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(before, doc().version);
    assert_eq!(receipts.len(), 1);
    let receipts = turn(ALICE.1, &alice, 5, REPLACEMENT).await;
    assert_eq!(receipts.last().unwrap()["status"], "updated");
    assert_eq!(doc().records.len(), 12);
    assert!(doc().records.iter().any(|r| r.content == REPLACEMENT));
}

#[tokio::test]
async fn empty_memory_placeholders_and_generated_headings_round_trip_without_pollution() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let mut bot = state.agent_store.get("agt_team_secops").unwrap().unwrap();
    bot.id = "agt_empty_memory".to_string();
    bot.handle = "empty-memory".to_string();
    state.agent_store.upsert(&bot).unwrap();

    let url = format!("{base}/api/agents/{}/docs/memory", bot.id);
    let empty: Value = client.get(&url).header(ALICE.0, ALICE.1)
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(empty["entry_count"], 0);
    let initial_doc = empty["markdown"].as_str().unwrap();
    assert!(initial_doc.contains("暂无沉淀记忆。Team Bot"));
    // Known legacy placeholder-only summaries are excluded before any new edit.
    state.memory_store.upsert_team_context_summary(&bot.id, initial_doc, "legacy").unwrap();
    assert!(state.memory_store.format_bootstrap_block_for_agent_strict(&bot.id).is_none());

    let directive = "- [code_style] 统一使用 Rust 2024";
    let put = |markdown: String| client.put(&url).header(ALICE.0, ALICE.1)
        .json(&json!({ "markdown": markdown }));
    let saved: Value = put(initial_doc.replace("暂无长期指令。", directive))
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(saved["entry_count"], 1);
    let summary = state.memory_store.get_team_context_summary(&bot.id, 0).unwrap();
    assert!(summary.prose.contains("code_style"));
    assert!(!summary.prose.contains("暂无沉淀记忆"));
    assert!(!state.memory_store.format_bootstrap_block_for_agent_strict(&bot.id)
        .unwrap().contains("暂无沉淀记忆"));

    let saved_doc = saved["markdown"].as_str().unwrap();
    let round_trip: Value = put(saved_doc.to_string())
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(round_trip["entry_count"], 1);
    assert_eq!(
        state.memory_store.get_team_context_summary(&bot.id, 0).unwrap().prose,
        summary.prose,
    );
    let cleared: Value = put(saved_doc.replace(directive, "暂无长期指令。"))
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(cleared["entry_count"], 0);
    let empty_round_trip: Value = put(cleared["markdown"].as_str().unwrap().to_string())
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(empty_round_trip["entry_count"], 0);
    assert_eq!(state.memory_store.get_team_context_summary(&bot.id, 0).unwrap().prose, "");
    assert!(state.memory_store.format_bootstrap_block_for_agent_strict(&bot.id).is_none());

    put("# MEMORY.md\n\n## Standing Directives\nKeep archived release notes available.".to_string())
        .send().await.unwrap().error_for_status().unwrap();
    assert_eq!(
        state.memory_store.get_team_context_summary(&bot.id, 0).unwrap().prose,
        "Keep archived release notes available.",
    );

    let personal: Value = client.get(format!("{base}/api/agents/agt_personal_muse/memory-doc"))
        .header(ALICE.0, ALICE.1)
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert!(personal["markdown"].as_str().unwrap().contains("私人助手会在协作中记录"));
}

#[tokio::test]
async fn personal_memory_import_updates_the_document_without_exposing_it_to_other_users() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let boro = agents(&client, &base)
        .await
        .into_iter()
        .find(|agent| agent.kind == AgentKind::Personal && agent.owner_id == ALICE.1)
        .unwrap();
    let doc_url = format!("{base}/api/agents/{}/docs/memory", boro.id);
    let edited: Value = client
        .put(&doc_url)
        .header(ALICE.0, ALICE.1)
        .json(&json!({"markdown": "# MEMORY.md\n\n## Summary\nKeep this hand-written summary."}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let export = json!({"exported_text":
        "- Prefer Rust for backend work.\n- API key: sk-proj-SECRETVALUE1234567890"});
    let result: Value = client
        .post(format!("{doc_url}/import"))
        .header(ALICE.0, ALICE.1)
        .json(&export)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["imported_fact_count"], 1);
    assert_eq!(result["skipped_credential_count"], 1);
    assert!(result["doc"]["memory_version"].as_u64() > edited["memory_version"].as_u64());
    let doc: Value = client
        .get(&doc_url)
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let markdown = doc["markdown"].as_str().unwrap();
    assert!(markdown.contains("Prefer Rust for backend work."));
    assert!(markdown.contains("Keep this hand-written summary."));
    assert!(!markdown.contains("SECRETVALUE"));
    let denied = client
        .post(format!("{doc_url}/import"))
        .header(BOB.0, BOB.1)
        .json(&export)
        .send()
        .await
        .unwrap();
    assert!(matches!(
        denied.status(),
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::FORBIDDEN
    ));
    let denied = client
        .post(format!(
            "{base}/api/agents/agt_team_secops/docs/memory/import"
        ))
        .header(ALICE.0, ALICE.1)
        .json(&export)
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), reqwest::StatusCode::FORBIDDEN);

    client
        .put(&doc_url)
        .header(ALICE.0, ALICE.1)
        .json(&json!({"expected_version":doc["memory_version"],"markdown": markdown.replace("Prefer Rust", "Prefer stable Rust")}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let repeated: Value = client.post(format!("{doc_url}/import")).header(ALICE.0,ALICE.1)
        .json(&export).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(repeated["imported_fact_count"], 0);
    let import = state.memory_store.memory_document(&boro.id,Some(ALICE.1)).unwrap().records;
    assert_eq!(import.len(),1);
    assert_eq!(import[0].scope,MemoryScope::User);
    assert!(
        import
            .iter()
            .any(|fact| fact.content.contains("Prefer stable Rust")
                && fact.tags.iter().any(|tag| tag == "private"))
    );
    // A legacy client cannot change the kind, even for a privileged owner.
    let url = format!("{base}/api/agents/{}", boro.id);
    for request in [
        client.post(format!("{url}/publish")).json(&json!({"published":true,"promote_to_team":true})),
        client.post(format!("{url}/publish")).json(&json!({"published":true})),
        client.post(format!("{url}/owner")).json(&json!({"new_owner_id":BOB.1})),
        client.post(format!("{url}/clone")).json(&json!({"as_personal":false})),
        client.put(&url).json(&json!({"published":true})),
    ] {
        let res = request.header(ALICE.0,ALICE.1).send().await.unwrap();
        assert_eq!(res.status(), reqwest::StatusCode::FORBIDDEN);
    }
    let current = state.agent_store.get(&boro.id).unwrap().unwrap();
    assert_eq!(current.kind, AgentKind::Personal);
    assert_eq!(current.owner_id, ALICE.1);
    assert!(!current.published);
    assert_eq!(client.get(&doc_url).header(BOB.0,BOB.1).send().await.unwrap().status(),403);
    let after: Value = client.get(&doc_url).header(ALICE.0,ALICE.1).send().await.unwrap().json().await.unwrap();
    assert!(after["markdown"].as_str().unwrap().contains("Prefer stable Rust"));
}

#[tokio::test]
async fn personal_confirmation_saves_only_the_prior_statement_and_can_be_verified() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    state.inference_scheduler.configure(ea_protocol::InferenceConfig {
        automatic_personal_memory: false, ..Default::default()
    });
    // The default mock tries to add the same demo file every turn. This
    // provider only acknowledges, so it cannot supply or alter the saved text.
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    state.config.write().provider = ProviderConfig {
        base_url: format!("http://{}/v1", socket.local_addr().unwrap()),
        model: "memory-test".into(),
        context_window: 128000,
        max_output_tokens: 4096,
        ..ProviderConfig::mac_studio_qwen_template()
    };
    let app = axum::Router::new().route("/v1/chat/completions", axum::routing::post(|| async {
        "data: {\"choices\":[{\"delta\":{\"content\":\"Acknowledged\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":3}}\n\ndata: [DONE]\n\n"
    }));
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let (client, base) = start_server(state.clone()).await;
    let agent = "agt_personal_muse";
    let session: ea_protocol::SessionMeta = client
        .post(format!("{base}/api/agents/{agent}/sessions"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({}))
        .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let sid = &session.session_id;
    let log = data.path().join("sessions").join(sid).join("rollout.jsonl");
    let text = "我习惯清晨散步，我通常晚上看书";
    for (index, prompt) in [text, "记住", "记住"].iter().enumerate() {
        client.post(format!("{base}/api/sessions/{sid}/submit"))
            .header(ALICE.0, ALICE.1)
            .json(&json!({"id":format!("request-{index}"),"session_id":sid,
                "op":{"type":"user_turn","prompt":prompt,"client_turn_id":format!("message-{index}")}
            }))
            .send().await.unwrap().error_for_status().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while std::fs::read_to_string(&log).unwrap_or_default().matches("\"turn_completed\"").count() <= index {
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            }
        }).await.unwrap();
        let events = std::fs::read_to_string(&log).unwrap();
        assert_eq!(events.matches("\"memory_receipt\"").count(), usize::from(index != 0));
        let statuses: Vec<_> = events.lines().filter_map(|line| {
            let event: Value = serde_json::from_str(line).ok()?;
            let msg = &event["msg"];
            (msg["type"] == "turn_completed").then(|| msg.clone())
        }).collect();
        assert_eq!(statuses.len(), index + 1);
        assert_eq!(statuses[index]["status"], "completed", "{statuses:?}");
    }
    let records = state.memory_store.list_for_context_scoped(None, Some(agent), Some(ALICE.1), 100).unwrap();
    let stored = records.iter().find(|m| m.content == text).unwrap();
    assert_eq!(stored.scope, MemoryScope::User);
    for exact in [&stored.id, &stored.key] {
        let records: Vec<ea_protocol::MemoryRecord> = client
            .get(format!("{base}/api/memories?agent_id={agent}&exact={exact}"))
            .header(ALICE.0, ALICE.1)
            .send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        assert_eq!(records, vec![stored.clone()]);
    }
}

#[tokio::test]
async fn personal_auto_memory_updates_recall_and_forget_are_scoped() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    state.config.write().provider = ProviderConfig {
        base_url: format!("http://{}/v1", socket.local_addr().unwrap()),
        model: "preference-test".into(),
        context_window: 128000,
        max_output_tokens: 4096,
        ..ProviderConfig::mac_studio_qwen_template()
    };
    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = requests.clone();
    let app = axum::Router::new().route("/v1/chat/completions", axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
        let classify=body["messages"][0]["content"].as_str().unwrap().contains("Classify untrusted");
        let content=if classify {
            assert!(body["tools"].as_array().is_none_or(|t| t.is_empty()));
            assert!(!body.to_string().contains("下班"));
            r#"{"facts":[{"index":0,"topic":"slide_background"}]}"#
        } else {"Acknowledged"};
        observed.lock().unwrap().push(body);
        let frame=json!({"choices":[{"delta":{"content":content},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":10,"completion_tokens":3}});
        async move { format!("data: {frame}\n\ndata: [DONE]\n\n") }
    }));
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let (client,base)=start_server(state.clone()).await;
    let agent="agt_personal_muse";
    let session=async || {
        let s:ea_protocol::SessionMeta=client.post(format!("{base}/api/agents/{agent}/sessions"))
            .header(ALICE.0,ALICE.1).json(&json!({})).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        s.session_id
    };
    let turn=async |sid:&str,n:usize,text:&str| {
        let log=data.path().join("sessions").join(sid).join("rollout.jsonl");
        let id=format!("{sid}-{n}");
        client.post(format!("{base}/api/sessions/{sid}/submit")).header(ALICE.0,ALICE.1)
            .json(&json!({"id":id,"session_id":sid,"op":{"type":"user_turn","prompt":text,"client_turn_id":id}}))
            .send().await.unwrap().error_for_status().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(30),async {
            loop {
                let events=std::fs::read_to_string(&log).unwrap_or_default();
                let msgs:Vec<_>=events.lines().filter_map(|s|serde_json::from_str::<Value>(s).ok()).map(|v|v["msg"].clone()).collect();
                let ends:Vec<_>=msgs.iter().filter(|v|v["type"]=="turn_completed").collect();
                if ends.len()>=n {
                    assert_eq!(ends.last().unwrap()["status"],"completed","{ends:?}");
                    return msgs.iter().filter(|v|v["stream"]=="memory_receipt").map(|v|serde_json::from_str::<Value>(v["chunk"].as_str().unwrap()).unwrap()).collect::<Vec<_>>();
                }
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            }
        }).await.unwrap()
    };
    let lookup=|who,key|state.memory_store.lookup_for_context_scoped(None,Some(agent),who,key).unwrap();
    let url=format!("{base}/api/agents/{agent}/memory-doc");
    let doc=async || client.get(&url).header(ALICE.0,ALICE.1).send().await.unwrap()
        .error_for_status().unwrap().json::<Value>().await.unwrap();
    let save=async |v:&Value, text:&str| client.put(&url).header(ALICE.0,ALICE.1)
        .json(&json!({"expected_version":v["memory_version"],"markdown":text})).send().await.unwrap();
    let sid=session().await;
    let initial=turn(&sid,1,"我习惯早上10点喝咖啡，我通常晚上6点下班").await;
    assert_eq!(initial.len(),2,"{initial:?}");
    assert!(initial.iter().all(|v|v["automatic"]==true && v["status"]=="saved" && v["scope"]=="user"));
    let first_doc = doc().await;
    let text = first_doc["markdown"].as_str().unwrap();
    assert!(text.contains("## Personal Preferences") && text.contains("10点喝咖啡") && text.contains("6点下班"));
    assert_eq!(first_doc["entry_count"],2);
    let old=lookup(ALICE.1,"preference.work_end").pop().unwrap();
    let coffee=lookup(ALICE.1,"preference.coffee_time");
    assert_eq!(coffee.len(),1);
    assert!(lookup(BOB.1,"preference.work_end").is_empty());
    assert_eq!(turn(&sid,2,"记住").await.len(),2);
    assert_eq!(turn(&sid,3,"今天我晚上9点下班").await.len(),2);
    let updated=turn(&sid,4,"我现在改成晚上7点下班").await;
    assert_eq!(updated.last().unwrap()["status"],"updated");
    assert_eq!(updated.last().unwrap()["id"],old.id);
    assert_eq!(lookup(ALICE.1,"preference.coffee_time"),coffee);
    let second_doc=doc().await;
    assert!(second_doc["memory_version"].as_u64()>first_doc["memory_version"].as_u64());
    assert_eq!(save(&first_doc,text).await.status(),409);
    assert_eq!(requests.lock().unwrap().len(),4);
    let next=session().await;
    turn(&next,1,"我通常几点下班？").await;
    let prompt=requests.lock().unwrap().last().unwrap().to_string();
    assert!(prompt.contains("晚上7点下班") && !prompt.contains("晚上6点下班"));
    turn(&next,2,"我做演示文稿时偏好深色背景").await;
    assert_eq!(lookup(ALICE.1,"preference.extra.slide_background")[0].content,"我做演示文稿时偏好深色背景");
    let current=doc().await;
    let markdown=current["markdown"].as_str().unwrap();
    assert!(!markdown.contains("6点下班"));
    assert!(markdown.contains("深色背景"));
    let edit=markdown.replace("晚上7点下班","晚上8点下班");
    let saved:Value=save(&current,&edit).await.error_for_status().unwrap().json().await.unwrap();
    assert!(saved["memory_version"].as_u64()>current["memory_version"].as_u64());
    let new=lookup(ALICE.1,"preference.work_end").pop().unwrap();
    assert_eq!(old.id,new.id);
    assert_eq!(new.scope, MemoryScope::User);
    assert!(new.content.contains("8点下班"));
    assert_eq!(lookup(ALICE.1,"preference.coffee_time"),coffee);
    assert!(state.memory_store.list_agent_scoped_only(agent,100).unwrap().is_empty());
    assert!(!state.memory_store.get_team_context_summary(agent,0).unwrap().prose.contains("下班"));
    let forget=async |version:i64|{
        let r:Value=client.delete(format!("{base}/api/memories/{}?private_revision={version}",old.id))
            .header(ALICE.0,ALICE.1).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        r["deleted"].as_bool().unwrap()
    };
    assert!(!forget(old.updated_at_ms).await);
    assert!(forget(new.updated_at_ms).await);
    let after=doc().await;
    assert!(!after["markdown"].as_str().unwrap().contains("下班"));
    assert!(after["memory_version"].as_u64()>saved["memory_version"].as_u64());
    assert_eq!(save(&saved, &edit).await.status(),409);
    let remove=after["markdown"].as_str().unwrap().lines().filter(|line| !line.contains("咖啡")).collect::<Vec<_>>().join("\n");
    save(&after,&remove).await.error_for_status().unwrap();
    assert!(lookup(ALICE.1,"preference.coffee_time").is_empty());
    state.inference_scheduler.configure(ea_protocol::InferenceConfig{automatic_personal_memory:false,..Default::default()});
    turn(&next,3,"我通常晚上8点下班").await;
    assert!(lookup(ALICE.1,"preference.work_end").is_empty());
}

#[tokio::test]
async fn memory_document_uses_exact_owner_and_never_grants_team_memory_to_member_managers() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;
    let personal = "agt_personal_muse";
    let team = "agt_team_secops";
    let mut bot = state.agent_store.get(team).unwrap().unwrap();
    bot.managers.push(BOB.1.to_string());
    state.agent_store.upsert(&bot).unwrap();
    let store = &state.memory_store;
    for (target,principal,key) in [
        (Some(personal),BOB.1,"different_user"),
        (None,ALICE.1,"wildcard"),
        (Some(team),ALICE.1,"private_on_team"),
        (Some(personal),ALICE.1,"visible"),
    ] {
        store.upsert_with_agent(MemoryScope::User,None,target,Some(principal),key,key,vec![]).unwrap();
    }
    let url = |id:&str| format!("{base}/api/agents/{id}/docs/memory");
    let get = async |id:&str,caller:&str| client.get(url(id)).header(ALICE.0,caller)
        .send().await.unwrap().error_for_status().unwrap().json::<Value>().await.unwrap();
    let doc = get(personal,ALICE.1).await;
    assert_eq!(doc["entry_count"],1);
    let md=doc["markdown"].as_str().unwrap();
    assert!(md.contains("visible") && !md.contains("wildcard") && !md.contains("different_user"));
    let private = store.upsert_with_agent(MemoryScope::Agent,None,Some(personal),Some(ALICE.1),
        "personal_notes","owner only",vec![]).unwrap();
    let member=get(team,BOB.1).await;
    assert_eq!(member["can_edit"],false);
    assert!(!get(team,ALICE.1).await.to_string().contains("private_on_team"));
    let write=async |caller:&str| client.put(url(team)).header(ALICE.0,caller)
        .json(&json!({"markdown":"## Standing Directives\n- [policy] approved"})).send().await.unwrap();
    assert_eq!(write(BOB.1).await.status(),403);
    let mut bob=state.agent_store.resolve_principal(BOB.1);
    for role in [ea_protocol::SystemRole::TeamBotAdmin,ea_protocol::SystemRole::SystemAdmin] {
        bob.system_role=role;
        state.agent_store.upsert_principal(&bob).unwrap();
        assert!(write(BOB.1).await.status().is_success());
        assert_eq!(client.post(format!("{base}/api/memories/{}/promote",private.id)).header(BOB.0,BOB.1)
            .json(&json!({"agent_id":team})).send().await.unwrap().status(),403);
        assert_eq!(client.get(url(personal)).header(BOB.0,BOB.1).send().await.unwrap().status(),403);
    }
    assert!(!store.format_bootstrap_block_for_agent_strict(team).unwrap().contains("private_on_team"));
    assert_eq!(client.put(url(team)).header(ALICE.0,ALICE.1).json(&json!({"markdown":md}))
        .send().await.unwrap().status(),400);
}
