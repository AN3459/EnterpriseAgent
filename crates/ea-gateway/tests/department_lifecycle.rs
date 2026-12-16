use ea_gateway::{GatewayState, build_router};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use std::sync::Arc;

fn client(state: &GatewayState, id: &str) -> Client {
    let auth = state
        .agent_store
        .create_auth_session(id, false, "session_token")
        .unwrap();
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-ea-session-token", auth.session_token.parse().unwrap());
    Client::builder().default_headers(headers).build().unwrap()
}
async fn serve(state: Arc<GatewayState>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api/departments", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
    url
}

#[tokio::test]
async fn organization_changes_are_scoped_and_revision_checked() {
    let dir = tempfile::tempdir().unwrap();
    let init = || GatewayState::initialize(dir.path().into(), None).unwrap();
    drop(init());
    let state = init();
    let sys = client(&state, "usr_alice");
    let owner = client(&state, "usr_carol");
    let bob = client(&state, "usr_bob");
    let url = serve(state).await;
    assert_eq!(
        Client::new()
            .get(&url)
            .header("x-ea-principal", "usr_alice")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let mut ids = vec![];
    for (name, user) in [
        ("研发部", "usr_carol"),
        ("财务部", "usr_alice"),
        ("研发部", "usr_alice"),
    ] {
        let view: Value = sys
            .post(&url)
            .json(&json!({"name":name,"owner_principal_id":user}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        ids.push(format!("{}/{}", url, view["id"].as_str().unwrap()));
    }
    let dept = &ids[0];
    let list: Vec<Value> = owner.get(&url).send().await.unwrap().json().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        owner.get(&ids[1]).send().await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        bob.get(dept).send().await.unwrap().status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        sys.patch(dept)
            .json(&json!({"expected_revision":1,"status":"active"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        sys.put(format!("{dept}/bots/agt_personal_muse"))
            .json(&json!({"expected_revision":1,"job_code":"bad"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    let agents = ["agt_team_sec_fixer", "agt_team_release_steward"];
    for (i, agent) in agents.iter().enumerate() {
        sys.put(format!("{dept}/bots/{agent}"))
            .json(&json!({"expected_revision":i+1,"job_code":agent}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
    }
    let assign = |agent: &str| {
        owner
            .put(format!("{dept}/leader"))
            .json(&json!({"expected_revision":3,"agent_id":agent,"reason":"rotation"}))
            .send()
    };
    let (a, b) = tokio::join!(assign(agents[0]), assign(agents[1]));
    let mut codes = [a.unwrap().status(), b.unwrap().status()];
    codes.sort();
    assert_eq!(codes, [StatusCode::OK, StatusCode::CONFLICT]);
    let view: Value = sys
        .patch(dept)
        .json(&json!({"expected_revision":4,"status":"active"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        view["bots"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|b| b["is_leader"] == true)
            .count(),
        1
    );
    for (revision, active) in [(5, true), (6, false)] {
        owner.put(format!("{dept}/members/usr_bob")).json(&json!({"expected_revision":revision,"role":"member","active":active,"is_primary":true})).send().await.unwrap().error_for_status().unwrap();
        assert_eq!(
            bob.get(dept).send().await.unwrap().status(),
            if active {
                StatusCode::OK
            } else {
                StatusCode::NOT_FOUND
            }
        );
    }
}

#[tokio::test]
async fn department_manager_can_replace_a_private_job_without_external_identity() {
    let dir = tempfile::tempdir().unwrap();
    let state = GatewayState::initialize(dir.path().into(), None).unwrap();
    let sys = client(&state, "usr_alice");
    let owner = client(&state, "usr_bob");
    let url = serve(state.clone()).await;
    let base = url.strip_suffix("/departments").unwrap();
    let view: Value = sys
        .post(&url)
        .json(&json!({"name":"Research","owner_principal_id":"usr_bob"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = view["id"].as_str().unwrap();
    let preview = || sys.get(format!("{url}/migration-preview")).send();
    let first: Value = preview()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        first,
        preview().await.unwrap().json::<Value>().await.unwrap()
    );
    let create = |revision: i64| {
        owner.post(format!("{base}/agents")).json(&json!({
        "kind":"team_bot","name":"QA","handle":"qa-research",
        "placement":{"department_id":id,"job_code":"qa","workspace_policy":"isolated","expected_revision":revision}
    })).send()
    };
    let job: Value = create(1)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let agent = job["id"].as_str().unwrap();
    assert!(job["service_account_label"].is_null());
    assert_eq!(job["published"], false);
    let retire = |rev: i64| {
        owner
            .post(format!("{base}/agents/{agent}/retire"))
            .json(&json!({"department_id":id,"expected_revision":rev,"reason":"reorganize"}))
            .send()
    };
    retire(2).await.unwrap().error_for_status().unwrap();
    assert!(state.agent_store.get(agent).unwrap().is_none());
    let other: Value = create(3)
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(job["id"], other["id"]);
    owner
        .put(format!("{url}/{id}/leader"))
        .json(&json!({"agent_id":other["id"],"expected_revision":4,"reason":"appoint"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        owner
            .post(format!(
                "{base}/agents/{}/retire",
                other["id"].as_str().unwrap()
            ))
            .json(&json!({"department_id":id,"expected_revision":5,"reason":"test"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn personal_off_preserves_directory_and_team_bots_across_login_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let config = include_str!("../../../deploy/enterprise.example.toml")
        .replace("mode = \"enterprise\"", "mode = \"legacy\"");
    std::fs::write(dir.path().join("config.toml"), config).unwrap();
    for _ in 0..2 {
        let state = GatewayState::initialize(dir.path().into(), None).unwrap();
        let base = serve(state.clone()).await;
        let api = base.strip_suffix("/departments").unwrap();
        let http = Client::new();
        let auth: Value = http
            .post(format!("{api}/auth/login"))
            .json(&json!({"employee_id":"E1003","password":"123456","remember_me":false}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(auth["session_token"].is_string());
        let alice = client(&state, "usr_alice");
        let list: Vec<Value> = alice
            .get(format!("{api}/agents"))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(list.iter().any(|a| a["kind"] == "team_bot"));
        assert!(list.iter().all(|a| a["kind"] != "personal"));
        assert_eq!(
            alice
                .post(format!("{api}/agents"))
                .json(&json!({"kind":"personal","name":"blocked"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        let c = rusqlite::Connection::open(dir.path().join("enterprise_agent.db")).unwrap();
        assert_eq!(
            c.query_row(
                "SELECT count(*) FROM agents WHERE kind='personal'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        assert_eq!(
            c.query_row("SELECT count(*) FROM org_schema WHERE version=1", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}

#[tokio::test]
async fn existing_room_keeps_boro_seat_when_personal_is_off() {
    let dir = tempfile::tempdir().unwrap();
    let config = include_str!("../../../deploy/enterprise.example.toml")
        .replace("mode = \"enterprise\"", "mode = \"legacy\"");
    let path = dir.path().join("config.toml");
    let mut initial: ea_protocol::DaemonConfig = toml::from_str(&config).unwrap();
    assert!(!initial.desktop.enabled && !initial.browser.enabled);
    initial.enterprise.personal_agent_enabled = true;
    initial.enterprise.personal_routines_enabled = true;
    initial.enterprise.personal_connectors_enabled = true;
    std::fs::write(&path, toml::to_string(&initial).unwrap()).unwrap();
    let init = || GatewayState::initialize(dir.path().into(), None).unwrap();
    let group = {
        let state = init();
        let mut boro = state.agent_store.get("agt_personal_muse").unwrap().unwrap();
        boro.instructions = "PRIVATE_SENTINEL".into();
        state.agent_store.upsert(&boro).unwrap();
        let url = serve(state.clone()).await;
        let alice = client(&state, "usr_alice");
        let group:Value=alice.post(format!("{}/groups",url.strip_suffix("/departments").unwrap()))
            .json(&json!({"name":"Engineering","member_agent_ids":[boro.id],"primary_agent_id":boro.id,"human_member_ids":["usr_alice"]})).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
        group["id"].as_str().unwrap().to_owned()
    };
    std::fs::write(&path, config).unwrap();
    let state = init();
    assert!(
        state
            .agent_store
            .get("agt_personal_muse")
            .unwrap()
            .is_none()
    );
    let url = serve(state.clone()).await;
    let api = url.strip_suffix("/departments").unwrap();
    let alice = client(&state, "usr_alice");
    let room: Value = alice
        .post(format!("{api}/agents/{group}/sessions"))
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let sid = room["session_id"].as_str().unwrap();
    alice.post(format!("{api}/sessions/{sid}/submit")).json(&json!({"id":"legacy-room","session_id":sid,"op":{"type":"user_turn","prompt":"Record the project update"}})).send().await.unwrap().error_for_status().unwrap();
    let rollout = dir.path().join("sessions").join(sid).join("rollout.jsonl");
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let text = std::fs::read_to_string(&rollout).unwrap_or_default();
            if text.contains("turn_completed") {
                assert!(!text.contains("PRIVATE_SENTINEL"));
                assert!(!text.contains("\"failed\""));
                assert!(text.contains("agt_personal_muse"));
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
    })
    .await
    .unwrap();
}
