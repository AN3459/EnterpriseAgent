use ea_gateway::{GatewayState, build_router};
use ea_llm::{LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, StreamChunk};
use ea_protocol::{ProviderConfig, SessionMeta};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

struct Hold(Semaphore);
#[async_trait::async_trait]
impl LlmClient for Hold {
    async fn complete_streaming(
        &self,
        _: &ProviderConfig,
        _: &[LlmMessage],
        _: &[ea_llm::ToolDefinition],
        tx: mpsc::UnboundedSender<StreamChunk>,
        cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        tokio::select! {
            p=self.0.acquire()=>p.unwrap().forget(),
            _=cancel.cancelled()=>return Err(LlmError::Cancelled),
        }
        let _ = tx.send(StreamChunk::Text("Done".into()));
        Ok(LlmResponse {
            content: "Done".into(),
            tool_calls: vec![],
            reasoning_content: None,
            usage: LlmUsage::default(),
        })
    }
}

#[tokio::test]
async fn private_directory_queue_and_rollout_are_scoped_before_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let hold = Arc::new(Hold(Semaphore::new(0)));
    let state = GatewayState::initialize_with_llm(dir.path().into(), None, hold.clone()).unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    db.execute_batch("INSERT INTO departments(id,name,owner_principal_id,created_at_ms,updated_at_ms)
        VALUES('eng','Engineering','usr_alice',1,1);
        INSERT INTO department_members(department_id,principal_id,role) VALUES('eng','usr_alice','admin'),('eng','usr_bob','member');
        INSERT INTO department_bots(agent_id,department_id,job_code) VALUES('agt_team_sec_fixer','eng','dev');
        UPDATE departments SET leader_agent_id='agt_team_sec_fixer',status='active' WHERE id='eng';").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    let app = build_router(state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let bot = format!("{base}/agents/agt_team_sec_fixer");
    let client = |id: &str| {
        let token = state
            .agent_store
            .create_auth_session(id, false, "test")
            .unwrap()
            .session_token;
        let mut h = reqwest::header::HeaderMap::new();
        h.insert("x-ea-session-token", token.parse().unwrap());
        reqwest::Client::builder()
            .default_headers(h)
            .build()
            .unwrap()
    };
    let alice = client("usr_alice");
    let bob = client("usr_bob");
    let session = |client: reqwest::Client| {
        let req = client.post(format!("{bot}/sessions")).json(&json!({}));
        async move {
            req.send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<SessionMeta>()
                .await
                .unwrap()
        }
    };
    let a = session(alice.clone()).await;
    let b = session(bob.clone()).await;
    assert_ne!(a.cwd, b.cwd);
    assert_ne!(a.cwd, session(alice.clone()).await.cwd);
    std::fs::write(a.cwd.join("private.txt"), "A_ONLY").unwrap();
    assert!(!b.cwd.join("private.txt").exists());
    let search = format!("{base}/workspaces/files");
    for query in [
        json!({"session_id":a.session_id}),
        json!({"cwd":a.cwd}),
        json!({"q":"private"}),
    ] {
        assert_eq!(
            bob.get(&search)
                .query(&query)
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    for (route, key) in [
        ("repos/active-claims", "repo_cwd"),
        ("memories", "workspace_cwd"),
    ] {
        assert_eq!(
            bob.get(format!("{base}/{route}"))
                .query(&[(key, &a.cwd)])
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
    let own = alice
        .get(&search)
        .query(&[("session_id", a.session_id.as_str()), ("q", "private")])
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(own.contains("private.txt"));
    let uploaded: Value = alice
        .post(format!("{base}/sessions/{}/attachments", a.session_id))
        .json(&json!({"filename":"handoff.txt","data_base64":"aGFuZG9mZg=="}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let publish_url = format!("{base}/sessions/{}/artifacts", a.session_id);
    let mut grant = json!({"attachment_id":uploaded["attachment_id"],"recipient_id":"usr_bob",
        "expires_at_ms":ea_protocol::now_ms()+120000});
    let handoff: Value = alice
        .post(&publish_url)
        .json(&grant)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!handoff.to_string().contains(&a.session_id));
    assert!(handoff.get("storage_path").is_none());
    let artifact = format!(
        "{base}/artifacts/{}/versions",
        handoff["artifact_id"].as_str().unwrap()
    );
    let v1 = format!("{artifact}/1");
    assert_eq!(
        bob.get(&v1)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap(),
        "handoff"
    );
    let carol = client("usr_carol");
    assert_eq!(carol.get(&v1).send().await.unwrap().status(), 404);
    assert_eq!(
        bob.get(format!("{base}/sessions/{}/attachments", a.session_id))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(bob.delete(&v1).send().await.unwrap().status(), 404);
    grant["artifact_id"] = handoff["artifact_id"].clone();
    grant["expected_version"] = json!(1);
    alice
        .post(&publish_url)
        .json(&grant)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        alice
            .post(&publish_url)
            .json(&grant)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    alice
        .delete(&v1)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(bob.get(&v1).send().await.unwrap().status(), 404);
    let v2 = format!("{artifact}/2");
    assert_eq!(bob.get(&v2).send().await.unwrap().status(), 200);
    let source = uploaded["storage_path"].as_str().unwrap();
    std::fs::write(source, "changed").unwrap();
    assert_eq!(bob.get(&v2).send().await.unwrap().status(), 404);
    std::fs::write(source, "handoff").unwrap();
    let submit = |client: &reqwest::Client, s: &SessionMeta, prompt: &str| {
        client.post(format!("{base}/sessions/{}/submit",s.session_id))
        .json(&json!({"id":s.session_id,"session_id":s.session_id,"op":{"type":"user_turn","prompt":prompt}}))
    };
    submit(&alice, &a, "A_ONLY issue #101")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    submit(&bob, &b, "B_ONLY issue #101")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let queue = |client: reqwest::Client| {
        let request = client.get(format!("{bot}/queue"));
        async move {
            request
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        }
    };
    let view = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let view = queue(bob.clone()).await;
            if view["queued"][0]["position"] == 1 {
                break view;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    assert!(view["active"].is_null());
    assert_eq!(view["waiting_count"], 1);
    assert_eq!(view["shared_workspace_cwd"], "");
    assert!(view.to_string().contains("B_ONLY"));
    assert!(!queue(alice.clone()).await.to_string().contains("B_ONLY"));
    let rollout = std::fs::read_to_string(
        dir.path()
            .join("sessions")
            .join(&b.session_id)
            .join("rollout.jsonl"),
    )
    .unwrap();
    for secret in ["A_ONLY", "usr_alice", "E1001", &a.session_id] {
        assert!(!view.to_string().contains(secret));
        assert!(!rollout.contains(secret));
    }
    hold.0.add_permits(4);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let v = queue(bob.clone()).await;
            if v["recent_completed"].is_array() {
                assert!(v.to_string().contains("B_ONLY") && !v.to_string().contains("A_ONLY"));
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .unwrap();
    // Creating a child with an origin enqueues an additional turn. Keep
    // it out of the two-person queue position assertion above.
    let task: Value = alice
        .post(format!("{bot}/tasks"))
        .json(&json!({"parent_session_id":a.session_id,"title":"A_ONLY"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let child = state
        .session_store
        .get(task["thread_session_id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert_ne!(child.cwd, a.cwd);
    assert_eq!(child.department_id, a.department_id);
    assert_eq!(
        bob.post(format!("{bot}/tasks"))
            .json(&json!({"parent_session_id":a.session_id}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    #[cfg(unix)]
    {
        std::fs::rename(&b.cwd, b.cwd.with_extension("saved")).unwrap();
        std::os::unix::fs::symlink(&a.cwd, &b.cwd).unwrap();
        assert_eq!(
            submit(&bob, &b, "redirect").send().await.unwrap().status(),
            403
        );
    }
    db.execute(
        "UPDATE department_members SET status='inactive' WHERE principal_id='usr_bob'",
        [],
    )
    .unwrap();
    assert_eq!(bob.get(&v2).send().await.unwrap().status(), 404);
    for path in ["work", "queue", "tasks"] {
        assert_eq!(
            bob.get(format!("{bot}/{path}"))
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
    }
}

#[tokio::test]
async fn two_jobs_conflict_then_publish_a_reviewed_merge_and_revoke() {
    let data = tempfile::tempdir().unwrap();
    let root = tempfile::tempdir().unwrap();
    let repo = dunce::canonicalize(root.path()).unwrap();
    std::fs::write(repo.join("report.txt"), "base").unwrap();
    std::fs::write(repo.join(".env"), "excluded").unwrap();
    let state = GatewayState::initialize(data.path().into(), None).unwrap();
    state.config.write().workspace_roots = vec![repo.clone()];
    state.config.write().provider = ProviderConfig::mock_default();
    let db = rusqlite::Connection::open(data.path().join("enterprise_agent.db")).unwrap();
    db.execute_batch("INSERT INTO departments(id,name,owner_principal_id,created_at_ms,updated_at_ms)
 VALUES('eng','Engineering','usr_alice',1,1),('ops','Operations','usr_carol',1,1);
 INSERT INTO department_members(department_id,principal_id,role) VALUES('eng','usr_alice','admin'),('eng','usr_bob','member'),('ops','usr_carol','admin');
 INSERT INTO department_bots(agent_id,department_id,job_code) VALUES('agt_team_sec_fixer','eng','dev'),('agt_team_release_steward','eng','qa');
 UPDATE departments SET leader_agent_id='agt_team_sec_fixer',status='active' WHERE id='eng';").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    let app = build_router(state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = |id: &str| {
        let token = state
            .agent_store
            .create_auth_session(id, false, "test")
            .unwrap()
            .session_token;
        let mut h = reqwest::header::HeaderMap::new();
        h.insert("x-ea-session-token", token.parse().unwrap());
        reqwest::Client::builder()
            .default_headers(h)
            .build()
            .unwrap()
    };
    let alice = client("usr_alice");
    let bob = client("usr_bob");
    let carol = client("usr_carol");
    let roots: Value = alice
        .get(format!("{base}/project-roots"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let project: Value = alice
        .post(format!("{base}/departments/eng/projects"))
        .json(&json!({
 "resource_id":roots[0]["resource_id"],"agents":["agt_team_sec_fixer","agt_team_release_steward"],
 "members":[{"principal_id":"usr_alice","role":"owner"}]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let project = project["project_id"].as_str().unwrap();
    let start = |http: &reqwest::Client, agent: &str| {
        http.post(format!("{base}/agents/{agent}/sessions"))
            .json(&json!({"project_id":project}))
    };
    for denied in [&bob, &carol] {
        assert!(
            start(denied, "agt_team_sec_fixer")
                .send()
                .await
                .unwrap()
                .status()
                .is_client_error()
        );
    }
    let a: SessionMeta = start(&alice, "agt_team_sec_fixer")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let b: SessionMeta = start(&alice, "agt_team_release_steward")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        bob.post(format!("{base}/sessions"))
            .json(&json!({"cwd":repo}))
            .send()
            .await
            .unwrap()
            .status()
            .is_client_error()
    );
    let attachment: Value = alice
        .post(format!("{base}/sessions/{}/attachments", a.session_id))
        .json(&json!({"filename":"draft.txt","data_base64":"ZHJhZnQ="}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let share = || {
        alice.post(format!("{base}/sessions/{}/artifacts",a.session_id))
        .json(&json!({"attachment_id":attachment["attachment_id"],"recipient_id":"usr_bob","expires_at_ms":ea_protocol::now_ms()+120000}))
    };
    assert_eq!(share().send().await.unwrap().status(), 404);
    db.execute(
        "INSERT INTO project_members VALUES(?,'usr_bob','viewer')",
        [project],
    )
    .unwrap();
    let artifact: Value = share()
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let download = format!(
        "{base}/artifacts/{}/versions/1",
        artifact["artifact_id"].as_str().unwrap()
    );
    assert_eq!(bob.get(&download).send().await.unwrap().status(), 200);
    let read_only: SessionMeta = start(&bob, "agt_team_sec_fixer")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        bob.put(format!(
            "{base}/sessions/{}/project-file",
            read_only.session_id
        ))
        .json(&json!({"path":"report.txt","expected_source":"","expected_copy":""}))
        .send()
        .await
        .unwrap()
        .status(),
        403
    );
    alice
        .delete(format!("{base}/projects/{project}/members/usr_bob"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(bob.get(&download).send().await.unwrap().status(), 404);
    for (m, text) in [(&a, "one"), (&b, "two")] {
        assert_eq!(
            std::fs::read_to_string(m.cwd.join("report.txt")).unwrap(),
            "base"
        );
        assert!(!m.cwd.join(".env").exists());
        std::fs::write(m.cwd.join("report.txt"), text).unwrap();
    }
    let url = |m: &SessionMeta| format!("{base}/sessions/{}/project-file", m.session_id);
    let preview = |m: &SessionMeta| alice.get(url(m)).query(&[("path", "report.txt")]);
    let prepare = |m: &SessionMeta, v: &Value, merge: bool| {
        alice.put(url(m)).json(&json!({"path":"report.txt","expected_source":v["source"],"expected_copy":v["copy"],"confirm_merge":merge}))
    };
    let va: Value = preview(&a)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let vb: Value = preview(&b)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let (one, two) = tokio::join!(
        prepare(&a, &va, false).send(),
        prepare(&b, &vb, false).send()
    );
    let codes = (
        one.unwrap().status().as_u16(),
        two.unwrap().status().as_u16(),
    );
    assert!(matches!(codes, (200, 409) | (409, 200)), "{codes:?}");
    let loser = if codes.0 == 409 { &a } else { &b };
    let conflict: Value = preview(loser)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(conflict["conflict"], true);
    assert_eq!(
        prepare(loser, &conflict, false)
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_ne!(
        std::fs::read(loser.cwd.join("report.txt")).unwrap(),
        std::fs::read(repo.join("report.txt")).unwrap()
    );
    std::fs::write(loser.cwd.join("report.txt"), "one + two").unwrap();
    let merged: Value = preview(loser).send().await.unwrap().json().await.unwrap();
    prepare(loser, &merged, true)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.join("report.txt")).unwrap(),
        "one + two"
    );
    alice
        .delete(format!("{base}/projects/{project}/members/usr_alice"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(preview(&a).send().await.unwrap().status(), 403);
    assert!(!state.sessions.contains_key(&b.session_id));
}

struct KnowledgeProbe(mpsc::UnboundedSender<String>);
#[async_trait::async_trait]
impl LlmClient for KnowledgeProbe {
    async fn complete_streaming(
        &self,
        _: &ProviderConfig,
        messages: &[LlmMessage],
        _: &[ea_llm::ToolDefinition],
        tx: mpsc::UnboundedSender<StreamChunk>,
        _: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let _ = self.0.send(
            messages
                .iter()
                .filter_map(|m| match m {
                    LlmMessage::User { content, .. } => Some(content.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" "),
        );
        let _ = tx.send(StreamChunk::Text("Done".into()));
        Ok(LlmResponse {
            content: "Done".into(),
            tool_calls: vec![],
            reasoning_content: None,
            usage: LlmUsage::default(),
        })
    }
}

#[tokio::test]
async fn reviewed_knowledge_is_rechecked_on_each_call_without_copying_into_history() {
    let dir = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let state =
        GatewayState::initialize_with_llm(dir.path().into(), None, Arc::new(KnowledgeProbe(tx)))
            .unwrap();
    state.config.write().provider = ProviderConfig::mock_default();
    let db = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
    db.execute_batch("INSERT INTO departments(id,name,owner_principal_id,created_at_ms,updated_at_ms)
 VALUES('eng','Engineering','usr_alice',1,1);
 INSERT INTO department_members(department_id,principal_id,role) VALUES('eng','usr_alice','admin'),('eng','usr_bob','member');
 INSERT INTO department_bots(agent_id,department_id,job_code) VALUES('agt_team_sec_fixer','eng','dev');
 UPDATE departments SET leader_agent_id='agt_team_sec_fixer',status='active' WHERE id='eng';").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    let app = build_router(state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = |id: &str| {
        let token = state
            .agent_store
            .create_auth_session(id, false, "test")
            .unwrap()
            .session_token;
        let mut h = reqwest::header::HeaderMap::new();
        h.insert("x-ea-session-token", token.parse().unwrap());
        reqwest::Client::builder()
            .default_headers(h)
            .build()
            .unwrap()
    };
    let alice = client("usr_alice");
    let bob = client("usr_bob");
    let session = |client: &reqwest::Client| {
        client
            .post(format!("{base}/agents/agt_team_sec_fixer/sessions"))
            .json(&json!({}))
    };
    let a: SessionMeta = session(&alice)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let b: SessionMeta = session(&bob)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let own = format!("{base}/sessions/{}/knowledge", b.session_id);
    let admin = format!("{base}/sessions/{}/knowledge", a.session_id);
    let proposal = |body: &str| {
        bob.post(&own).json(&json!({"topic":"release","content":body,"source_ref":"doc_7","valid_until":ea_protocol::now_ms()+120000}))
    };
    let v: Value = proposal("REFERENCE_V1")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = v["entry_id"].as_str().unwrap();
    let req = json!({"action":"publish","digest":v["digest"]});
    assert_eq!(
        bob.put(format!("{own}/{id}"))
            .json(&req)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        alice
            .put(format!("{admin}/{id}"))
            .json(&json!({"action":"publish","digest":"bad"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        bob.get(&own).send().await.unwrap().text().await.unwrap(),
        "[]"
    );
    assert_eq!(
        bob.get(format!("{own}/reviews"))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert!(
        alice
            .get(format!("{admin}/reviews"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap()
            .contains("REFERENCE_V1")
    );
    alice
        .put(format!("{admin}/{id}"))
        .json(&req)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let submit = |key: &str| {
        bob.post(format!("{base}/sessions/{}/submit", b.session_id))
            .json(
                &json!({"id":key,"session_id":b.session_id,"op":{"type":"user_turn","prompt":key}}),
            )
    };
    submit("first")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(4), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(first.contains("REFERENCE_V1"));
    let v2: Value = proposal("REFERENCE_V2")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let review2 = format!("{admin}/{}", v2["entry_id"].as_str().unwrap());
    alice
        .put(&review2)
        .json(&json!({"action":"publish","digest":v2["digest"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let hits = bob
        .get(format!("{own}?q=release"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(hits.contains("REFERENCE_V2") && !hits.contains("REFERENCE_V1"));
    alice
        .put(&review2)
        .json(&json!({"action":"revoke","digest":v2["digest"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    submit("second")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let next = tokio::time::timeout(Duration::from_secs(4), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(next.contains("second") && !next.contains("REFERENCE_V"));
    let rollout = std::fs::read_to_string(
        dir.path()
            .join("sessions")
            .join(&b.session_id)
            .join("rollout.jsonl"),
    )
    .unwrap();
    assert!(!rollout.contains("REFERENCE_V"));
}
