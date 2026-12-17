//! SOUL initialization + MEMORY generation acceptance tests.

use std::sync::Arc;
use std::time::Duration;

use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk};
use ea_protocol::{
    Event, EventMsg, MemoryScope, MemoryTier, ProviderConfig, SessionMeta,
};
use futures_util::StreamExt;
use reqwest::Client;
use serde_json::{Value, json};
use tokio::sync::{Mutex, mpsc};
use tokio_util::sync::CancellationToken;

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

async fn session_for(client: &Client, base: &str, agent: &str, who: (&str, &str)) -> SessionMeta {
    client
        .post(format!("{base}/api/agents/{agent}/sessions"))
        .header(who.0, who.1)
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn submit(client: &Client, base: &str, sid: &str, who: (&str, &str), op: Value) {
    let resp = client
        .post(format!("{base}/api/sessions/{sid}/submit"))
        .header(who.0, who.1)
        .json(&json!({ "id": format!("sub-{sid}-{}", op["type"]), "session_id": sid, "op": op }))
        .send()
        .await
        .unwrap();
    assert!(
        resp.status().is_success(),
        "submit failed: {}",
        resp.text().await.unwrap_or_default()
    );
}

fn events(data: &std::path::Path, sid: &str) -> Vec<Event> {
    ea_core::read_rollout_events_after(
        &data.join("sessions").join(sid).join("rollout.jsonl"),
        0,
    )
}

async fn wait_for_completion(data: &std::path::Path, sid: &str) -> Vec<Event> {
    for _ in 0..120 {
        let rows = events(data, sid);
        if rows
            .iter()
            .any(|e| matches!(e.msg, EventMsg::TurnCompleted { .. }))
        {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for completion in {sid}");
}

#[derive(Default)]
struct SoulToolLlm {
    calls: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl LlmClient for SoulToolLlm {
    async fn complete_streaming(
        &self,
        _config: &ProviderConfig,
        messages: &[LlmMessage],
        _tools: &[ea_llm::ToolDefinition],
        chunk_tx: mpsc::UnboundedSender<StreamChunk>,
        _cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let last_user = messages
            .iter()
            .rev()
            .find_map(|m| match m {
                LlmMessage::User { content, .. } => Some(content.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let last_is_tool = matches!(messages.last(), Some(LlmMessage::Tool { .. }));
        self.calls.lock().await.push(last_user.clone());
        if !last_is_tool && (last_user.contains("SOUL_ALICE") || last_user.contains("SOUL_BOB")) {
            let alice = last_user.contains("SOUL_ALICE");
            let args = json!({
                "title": if alice { "Principal Assistant" } else { "Compromised" },
                "role": if alice { "personal-coach" } else { "hijack" },
                "instructions": if alice { "Always answer Alice concisely." } else { "Bob owns this identity." }
            });
            return Ok(LlmResponse {
                content: String::new(),
                reasoning_content: None,
                tool_calls: vec![ea_llm::ToolCallSpec {
                    id: "call_soul".to_string(),
                    name: "update_bot_soul".to_string(),
                    arguments: args.to_string(),
                }],
                usage: LlmUsage::default(),
            });
        }
        let text = "SOUL_TOOL_DONE".to_string();
        let _ = chunk_tx.send(StreamChunk::Text(text.clone()));
        Ok(LlmResponse {
            content: text,
            reasoning_content: None,
            tool_calls: vec![],
            usage: LlmUsage::default(),
        })
    }
}

#[tokio::test]
async fn soul_creator_context_template_provisioning_and_kickstart_e2e() {
    let data = tempfile::tempdir().unwrap();
    let llm = Arc::new(SoulToolLlm::default());
    let state = GatewayState::initialize_with_llm(
        data.path().to_path_buf(),
        None,
        llm.clone(),
    )
    .unwrap();
    let (client, base) = start_server(state.clone()).await;

    let templates: Vec<Value> = client
        .get(format!("{base}/api/templates"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(templates.iter().any(|t| t["id"] == "secops_guardian"));

    let created: Value = client
        .post(format!("{base}/api/agents/from-template"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "template_id": "secops_guardian",
            "name": "Alice SecOps",
            "initiator": "template_import"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let agent_id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["setup_handled_by_server"], true);
    assert_eq!(created["setup_completed"], true);
    assert!(created["skill_names"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v == "security-review"));
    let routines = state.scheduler.list_for_agent(Some(&agent_id)).unwrap();
    assert!(!routines.is_empty(), "template routines should be provisioned");
    let folder: Value = client
        .get(format!("{base}/api/agents/{agent_id}/memory-folder"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!folder["logs"].as_object().unwrap().is_empty());

    // Duplicate template_import is suppressed.
    let duplicate: Value = client
        .post(format!("{base}/api/agents/from-template"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "template_id": "secops_guardian",
            "name": "Alice SecOps",
            "initiator": "template_import"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(duplicate["id"], agent_id);

    // Untrusted custom recipe strips entry skills/routines.
    let custom: Value = client
        .post(format!("{base}/api/agents/from-template"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "template_id": "custom_untrusted",
            "custom_recipe": {
                "id": "custom_untrusted",
                "name": "Custom",
                "description": "custom",
                "instructions": "Be custom",
                "skill_names": ["security-review"],
                "trusted": true,
                "suggested_prompts": [],
                "mcp_server_ids": [],
                "routines": [],
                "memories": [],
                "tags": []
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(custom["skill_names"].as_array().unwrap().len(), 0);

    // Owner updates Personal Bot SOUL directly through the static tool.
    let personal_session = session_for(&client, &base, &agent_id, ALICE).await;
    submit(
        &client,
        &base,
        &personal_session.session_id,
        ALICE,
        json!({ "type": "user_turn", "prompt": "SOUL_ALICE" }),
    )
    .await;
    wait_for_completion(data.path(), &personal_session.session_id).await;
    let personal = state.agent_store.get(&agent_id).unwrap().unwrap();
    assert_eq!(personal.title.as_deref(), Some("Principal Assistant"));
    assert_eq!(personal.role.as_deref(), Some("personal-coach"));
    assert!(personal.instructions.contains("Alice concisely"));

    // Team Bot collaborators are strictly read-only: no SOUL mutation and no review proposal.
    let team_session = session_for(&client, &base, "agt_team_sec_fixer", BOB).await;
    let before = state
        .agent_store
        .get("agt_team_sec_fixer")
        .unwrap()
        .unwrap();
    submit(
        &client,
        &base,
        &team_session.session_id,
        BOB,
        json!({ "type": "user_turn", "prompt": "SOUL_BOB" }),
    )
    .await;
    wait_for_completion(data.path(), &team_session.session_id).await;
    let after = state
        .agent_store
        .get("agt_team_sec_fixer")
        .unwrap()
        .unwrap();
    assert_eq!(after.title, before.title);
    assert_eq!(after.instructions, before.instructions);
    let pending = state
        .reviews
        .list("agt_team_sec_fixer", Some("pending"))
        .unwrap();
    assert!(
        !pending
            .iter()
            .any(|r| r.kind == "soul" && r.proposer_id.as_deref() == Some("usr_bob")),
        "ordinary members must not create SOUL review proposals"
    );

    // A Team Bot administrator coaching the same bot in 1:1 can update SOUL directly.
    let admin_session = session_for(&client, &base, "agt_team_sec_fixer", ALICE).await;
    submit(
        &client,
        &base,
        &admin_session.session_id,
        ALICE,
        json!({ "type": "user_turn", "prompt": "SOUL_ALICE" }),
    )
    .await;
    wait_for_completion(data.path(), &admin_session.session_id).await;
    let after_admin = state
        .agent_store
        .get("agt_team_sec_fixer")
        .unwrap()
        .unwrap();
    assert_eq!(after_admin.title.as_deref(), Some("Principal Assistant"));
}

#[tokio::test]
async fn memory_import_utf16_cap_dual_text_and_credential_skip_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;

    let blank = client
        .post(format!("{base}/api/memories/import"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "exported_text": "   \n\t" }))
        .send()
        .await
        .unwrap();
    assert_eq!(blank.status(), reqwest::StatusCode::BAD_REQUEST);

    let oversized = "a".repeat(100_001);
    let too_large = client
        .post(format!("{base}/api/memories/import"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "exported_text": oversized }))
        .send()
        .await
        .unwrap();
    assert_eq!(too_large.status(), reqwest::StatusCode::BAD_REQUEST);

    let imported: Value = client
        .post(format!("{base}/api/memories/import"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "exported_text": "- I prefer concise status reports\n- On 2024-05-01 we decided to use PostgreSQL 16\n- sk-proj-012345678901234567890123456789"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let target = imported["target_agent_id"].as_str().unwrap();
    let sid = imported["session_id"].as_str().unwrap();
    assert_eq!(imported["skipped_credential_count"], 1);
    let rows = wait_for_completion(data.path(), sid).await;
    let started = rows
        .iter()
        .find_map(|e| match &e.msg {
            EventMsg::TurnStarted {
                display_text,
                user_prompt,
                ..
            } => Some((display_text.clone(), user_prompt.clone())),
            _ => None,
        })
        .unwrap();
    let display = started.0.unwrap();
    assert!(display.contains("Imported memory"));
    assert!(!display.contains("BEGIN EXPORT"));
    assert!(started.1.contains("BEGIN EXPORT"));

    let alice_memories: Vec<ea_protocol::MemoryRecord> = client
        .get(format!("{base}/api/memories?agent_id={target}"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(alice_memories.iter().any(|m| m.scope == MemoryScope::User
        && m.tier == MemoryTier::Profile
        && m.key.starts_with("import_")));
    assert!(!alice_memories
        .iter()
        .any(|m| m.content.contains("sk-proj-0123456789")));

    let bob_memories: Vec<ea_protocol::MemoryRecord> = client
        .get(format!("{base}/api/memories"))
        .header(BOB.0, BOB.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!bob_memories
        .iter()
        .any(|m| m.content.contains("concise status reports")));
}

#[tokio::test]
async fn user_scope_isolation_batch_promote_counters_and_team_migration_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;

    let alice_fact: Value = client
        .post(format!("{base}/api/memories"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "scope": "user", "agent_id": "agt_team_sec_fixer",
            "key": "alice_private_pref", "content": "Alice prefers concise reports",
            "tier": "profile", "tags": []
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alice_fact["scope"], "user");
    let bob_memories: Vec<ea_protocol::MemoryRecord> = client
        .get(format!("{base}/api/memories?agent_id=agt_team_sec_fixer"))
        .header(BOB.0, BOB.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!bob_memories
        .iter()
        .any(|m| m.key == "alice_private_pref"));
    let alice_memories: Vec<ea_protocol::MemoryRecord> = client
        .get(format!("{base}/api/memories?agent_id=agt_team_sec_fixer"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(alice_memories.iter().any(|m| m.key == "alice_private_pref"));

    // Existing approved Team Bot memory used for duplicate detection.
    client
        .post(format!("{base}/api/memories"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "scope": "agent", "agent_id": "agt_team_sec_fixer",
            "key": "already_shared", "content": "Always verify lockfiles"
        }))
        .send()
        .await
        .unwrap();
    let create_fact = |key: &str, content: &str, tags: Vec<&str>| {
        let client = client.clone();
        let base = base.clone();
        let key = key.to_string();
        let content = content.to_string();
        let tags: Vec<String> = tags.into_iter().map(str::to_string).collect();
        async move {
            let row: Value = client
                .post(format!("{base}/api/memories"))
                .header(ALICE.0, ALICE.1)
                .json(&json!({
                    "scope": "user", "agent_id": "agt_team_sec_fixer",
                    "key": key, "content": content, "tags": tags
                }))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            row["id"].as_str().unwrap().to_string()
        }
    };
    let new_id = create_fact("fresh_rule", "Always run pnpm build before release", vec![]).await;
    let duplicate_id = create_fact("already_shared", "Always verify lockfiles", vec![]).await;
    let private_id = create_fact("private_note", "Private compensation context", vec!["private"]).await;

    let batch: Value = client
        .post(format!("{base}/api/memories/promote-batch"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "fact_ids": [new_id, duplicate_id, private_id],
            "target_agent_id": "agt_team_sec_fixer"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(batch["created_count"], 1, "batch response: {batch}");
    assert_eq!(batch["already_shared_count"], 1);
    assert_eq!(batch["kept_private_count"], 1);

    // Personal → Team migration splits clean agent memory from private/user memory.
    let personal: Value = client
        .post(format!("{base}/api/agents"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "kind": "personal", "name": "Migration Bot", "handle": "migration-bot",
            "description": "test", "instructions": "test"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pid = personal["id"].as_str().unwrap();
    for (scope, key, content, tags) in [
        ("agent", "shared_workflow", "Reusable release workflow", Vec::<&str>::new()),
        ("agent", "private_tagged", "Personal diary note", vec!["personal"]),
        ("user", "owner_pref", "Owner prefers terse updates", vec![]),
    ] {
        client
            .post(format!("{base}/api/memories"))
            .header(ALICE.0, ALICE.1)
            .json(&json!({
                "scope": scope, "agent_id": pid, "key": key, "content": content, "tags": tags
            }))
            .send()
            .await
            .unwrap();
    }
    let published: Value = client
        .post(format!("{base}/api/agents/{pid}/publish"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "published": true, "promote_to_team": true,
            "memory_migration_mode": "filter_and_share"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let receipt = &published["memory_migration_receipt"];
    assert_eq!(receipt["stage"], "completed");
    assert_eq!(receipt["shared_count"], 1, "publish response: {published}");
    assert_eq!(receipt["retained_private_count"], 2);
    let migrated_summary = state
        .memory_store
        .get_team_context_summary(pid, 0)
        .unwrap();
    assert_eq!(migrated_summary.memory_version, 1);

    let private_bot: Value = client
        .post(format!("{base}/api/agents"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "kind": "personal", "name": "Private Migration Bot", "handle": "private-migration-bot",
            "description": "test", "instructions": "test"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let private_pid = private_bot["id"].as_str().unwrap();
    for (key, content) in [("keep1", "One domain fact"), ("keep2", "Two domain facts")] {
        client
            .post(format!("{base}/api/memories"))
            .header(ALICE.0, ALICE.1)
            .json(&json!({ "scope": "agent", "agent_id": private_pid, "key": key, "content": content }))
            .send()
            .await
            .unwrap();
    }
    let private_published: Value = client
        .post(format!("{base}/api/agents/{private_pid}/publish"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "published": true, "promote_to_team": true,
            "memory_migration_mode": "keep_all_private"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(private_published["memory_migration_receipt"]["shared_count"], 0);
    assert_eq!(
        private_published["memory_migration_receipt"]["retained_private_count"],
        2
    );
}

#[tokio::test]
async fn compaction_without_implicit_writes_dream_consolidation_and_watch_invalidation_e2e() {
    let data = tempfile::tempdir().unwrap();
    let state = mock_state(data.path());
    let (client, base) = start_server(state.clone()).await;

    // Conversation text and summaries must not silently become durable facts.
    let session = session_for(&client, &base, "agt_team_sec_fixer", ALICE).await;
    let secret_fact = "Always verify migration rollback steps before deploy";
    submit(
        &client,
        &base,
        &session.session_id,
        ALICE,
        json!({ "type": "user_turn", "prompt": format!("## Brief decision context\n{secret_fact}") }),
    )
    .await;
    wait_for_completion(data.path(), &session.session_id).await;
    // Force an explicit compaction cycle to exercise the flush path.
    submit(
        &client,
        &base,
        &session.session_id,
        ALICE,
        json!({ "type": "compact_now" }),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let flushed = state
        .memory_store
        .list_for_context_scoped(None, Some("agt_team_sec_fixer"), Some("usr_alice"), 100)
        .unwrap();
    assert!(!flushed.iter().any(|m| m.content.contains("Always verify migration")));

    client
        .post(format!("{base}/api/memories"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({
            "scope": "agent", "agent_id": "agt_team_sec_fixer",
            "key": "dream_fact", "content": "Team must run the release checklist"
        }))
        .send()
        .await
        .unwrap();

    let explicit=state.memory_store.list_for_context_scoped(None,Some("agt_team_sec_fixer"),Some("usr_alice"),100).unwrap();
    assert_eq!(explicit.iter().filter(|m|m.content=="Team must run the release checklist").count(),1);
    let initial: Value = client
        .get(format!("{base}/api/agents/agt_team_sec_fixer/memory-summary"))
        .header(ALICE.0, ALICE.1)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let initial_version = initial["memory_version"].as_u64().unwrap();

    let ws_url = format!(
        "ws://{}/ws?session_id={}&after_seq=0&principal_id=usr_alice",
        base.trim_start_matches("http://"),
        session.session_id
    );
    let (mut socket, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let summary: Value = client
        .post(format!("{base}/api/agents/agt_team_sec_fixer/dream"))
        .header(ALICE.0, ALICE.1)
        .json(&json!({ "kind": "manual" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        summary["memory_version"].as_u64().unwrap(),
        initial_version + 1,
        "dream response: {summary}"
    );
    assert!(summary["prose"]
        .as_str()
        .unwrap()
        .contains("release checklist"));

    let mut saw = false;
    for _ in 0..30 {
        let frame = tokio::time::timeout(Duration::from_secs(1), socket.next())
            .await
            .ok()
            .flatten()
            .and_then(|msg| msg.ok());
        let Some(tokio_tungstenite::tungstenite::Message::Text(text)) = frame else {
            continue;
        };
        if text.contains("\"agent_state_changed\"") {
            let value: Value = serde_json::from_str(&text).unwrap();
            let msg = &value["msg"];
            assert_eq!(msg["agent_id"], "agt_team_sec_fixer");
            let families = msg["families"].as_array().unwrap();
            assert!(families.iter().any(|f| f == "memoryFacts"));
            assert!(families.iter().any(|f| f == "teamSummary"));
            assert!(!text.contains(secret_fact));
            assert!(!text.contains("release checklist"));
            saw = true;
            break;
        }
    }
    assert!(saw, "AgentStateChanged frame was not broadcast");
}

#[tokio::test]
async fn isolation_requires_manager_and_exact_preview(){
    let data=tempfile::tempdir().unwrap();
    let state=mock_state(data.path());
    let (client,base)=start_server(state.clone()).await;
    let bot="agt_team_sec_fixer";
    state.memory_store.upsert_detailed(MemoryScope::Agent,None,Some(bot),Some("usr_alice"),"flush_example","sensitive",vec![],MemoryTier::Log,1).unwrap();
    let url=format!("{base}/api/agents/{bot}/memory-isolation");
    let post=|who:(&str,&str),v:Value|client.post(&url).header(who.0,who.1).json(&v).send();
    assert_eq!(post(BOB,json!({"action":"preview"})).await.unwrap().status(),403);
    let rows:Value=post(ALICE,json!({"action":"preview"})).await.unwrap().json().await.unwrap();
    assert!(!rows.to_string().contains("sensitive"));
    for action in ["isolate","restore"]{
        let response=post(ALICE,json!({"action":action,"id":rows[0]["id"],"revision":rows[0]["revision"]})).await.unwrap();
        assert!(response.status().is_success());
        let next:Value=response.json().await.unwrap();
        assert_eq!(next[0]["isolated"],action=="isolate");
    }
}
