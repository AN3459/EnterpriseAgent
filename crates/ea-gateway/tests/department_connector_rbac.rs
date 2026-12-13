use ea_mcp::store::McpStore;
use ea_protocol::{ConnectorOwner, McpServerRecord, McpTransportSpec};

#[test]
fn department_servers_cannot_be_resolved_as_agent_or_global() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scope.db");
    let store = McpStore::open(&path).unwrap();
    let spec = McpTransportSpec::Http {
        url: "https://mock.invalid".to_string(),
        headers: Default::default(),
    };
    let mut global = McpServerRecord {
        id: "global".into(),
        owner_agent_id: None,
        owner_department_id: None,
        preset_id: None,
        account_identity: None,
        name: "Mail".into(),
        enabled: false,
        spec: spec.clone(),
        created_at_ms: 0,
    };
    store.save(&global).unwrap();
    global.id = "agent".into();
    global.owner_agent_id = Some("engineering".into());
    store.save(&global).unwrap();
    global.owner_department_id = Some("engineering".into());
    assert!(store.save(&global).is_err());
    global.owner_agent_id = None;
    assert!(store.save(&global).is_err());
    for dept in ["engineering", "finance"] {
        global.id = dept.into();
        global.owner_department_id = Some(dept.into());
        store.save(&global).unwrap();
    }
    let mut unsafe_server = global.clone();
    unsafe_server.id = "unsafe".into();
    unsafe_server.name = "Inline".into();
    unsafe_server.spec = McpTransportSpec::Http {
        url: "https://example.invalid".into(),
        headers: [("Authorization".to_string(), "Bearer mock_only".to_string())].into(),
    };
    assert!(store.save(&unsafe_server).is_err());
    assert!(
        store
            .department_record("finance", "unsafe")
            .unwrap()
            .is_none()
    );
    drop(store);
    let store = McpStore::open(&path).unwrap();
    assert_eq!(store.list().unwrap().len(), 2);
    for dept in ["engineering", "finance"] {
        let row = store.department_record(dept, dept).unwrap().unwrap();
        assert_eq!(row.owner(), Some(ConnectorOwner::Department(dept.into())));
        assert!(store.get(dept).unwrap().is_none());
        assert!(!store.delete(dept, None).unwrap());
        assert!(!store.delete(dept, Some(dept)).unwrap());
        assert!(!store.update_spec(dept, &spec, &spec).unwrap());
    }
    assert!(
        store
            .department_record("engineering", "finance")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.get("global").unwrap().unwrap().owner(),
        Some(ConnectorOwner::Global)
    );
    assert_eq!(
        store.get("agent").unwrap().unwrap().owner(),
        Some(ConnectorOwner::Agent("engineering".into()))
    );
}

#[test]
fn legacy_agent_ownership_cannot_be_upgraded_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute_batch("CREATE TABLE mcp_servers(id TEXT PRIMARY KEY,owner_agent_id TEXT,name TEXT,preset_id TEXT,account_identity TEXT,
        enabled INTEGER,spec_json TEXT,created_at_ms INTEGER,UNIQUE(owner_agent_id,name));").unwrap();
    let spec = McpTransportSpec::Http {
        url: "https://mock.invalid".to_string(),
        headers: Default::default(),
    };
    for (id, owner) in [("one", ""), ("two", "dept_engineering")] {
        c.execute(
            "INSERT INTO mcp_servers VALUES(?,?,'Mail','','',0,?,1)",
            rusqlite::params![id, owner, serde_json::to_string(&spec).unwrap()],
        )
        .unwrap();
    }
    drop(c);
    for _ in 0..2 {
        let store = McpStore::open(&path).unwrap();
        assert_eq!(store.list().unwrap().len(), 2);
        assert_eq!(
            store.get("two").unwrap().unwrap().owner(),
            Some(ConnectorOwner::Agent("dept_engineering".into()))
        );
        assert_eq!(
            store.get("one").unwrap().unwrap().owner(),
            Some(ConnectorOwner::Global)
        );
        assert!(
            store
                .department_record("dept_engineering", "two")
                .unwrap()
                .is_none()
        );
    }
}

#[tokio::test]
async fn reauthorize_at_dispatch_and_bind_approval_to_exact_request() {
    use axum::http::HeaderMap;
    use ea_gateway::{GatewayState, build_router};
    use ea_protocol::{ExecutionContext, now_ms};
    use serde_json::{Value, json};
    use std::sync::atomic::{AtomicUsize, Ordering};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("enterprise_agent.db");
    let state = GatewayState::initialize(dir.path().into(), None).unwrap();
    let headers = |who: &str| {
        let mut h = HeaderMap::new();
        let token = state
            .agent_store
            .create_auth_session(who, false, "session_token")
            .unwrap()
            .session_token;
        h.insert("x-ea-session-token", token.parse().unwrap());
        h
    };
    let alice = headers("usr_alice");
    let bob = headers("usr_bob");
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute_batch("INSERT INTO departments(id,name,owner_principal_id,created_at_ms,updated_at_ms) VALUES('eng','Engineering','usr_alice',1,1),('finance','Finance','usr_alice',1,1);
        INSERT INTO department_members(department_id,principal_id,role) VALUES('eng','usr_alice','admin'),('eng','usr_bob','member');
        INSERT INTO department_bots(agent_id,department_id,job_code) VALUES('agt_team_sec_fixer','eng','dev'),('agt_team_release_steward','eng','qa');
        UPDATE departments SET leader_agent_id='agt_team_sec_fixer',status='active' WHERE id='eng';
        INSERT INTO projects VALUES('p','eng','usr_alice','repo1','active');
        INSERT INTO project_members VALUES('p','usr_bob','viewer');").unwrap();
    McpStore::open(&path)
        .unwrap()
        .save(&McpServerRecord {
            id: "dept_mock".into(),
            owner_agent_id: None,
            owner_department_id: Some("eng".into()),
            preset_id: Some("test".into()),
            account_identity: Some("service_ref".into()),
            name: "Mock".into(),
            enabled: true,
            spec: McpTransportSpec::Http {
                url: "https://mock.invalid".into(),
                headers: Default::default(),
            },
            created_at_ms: 1,
        })
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api/departments", listener.local_addr().unwrap());
    let app = build_router(state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let http = reqwest::Client::new();
    let admin = reqwest::Client::builder()
        .default_headers(alice.clone())
        .build()
        .unwrap();
    assert_eq!(
        http.get(format!("{url}/eng/identities"))
            .header("x-ea-principal", "usr_alice")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let identity: Value = admin
        .post(format!("{url}/eng/identities"))
        .json(&json!({"external_ref":"service_ref","provider":"test","display_label":"Service"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let bind = json!({"identity_id":identity["identity_id"],"mcp_server_id":"dept_mock","ceiling":[{"action":"update","resource":"repo1","may_write":true}]});
    assert_eq!(
        admin
            .post(format!("{url}/finance/connectors"))
            .json(&bind)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let connector: Value = admin
        .post(format!("{url}/eng/connectors"))
        .json(&bind)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let cid = connector["connector_id"].as_str().unwrap();
    // None of these cases may initiate service discovery or change a binding.
    for (who, revision, account, expiry) in [
        (&bob, 1, "service_ref", now_ms() + 60_000),
        (&alice, 2, "service_ref", now_ms() + 60_000),
        (&alice, 1, "wrong_account", now_ms() + 60_000),
        (&alice, 1, "service_ref", 0),
    ] {
        assert!(
            state
                .rotate_department_http(
                    who,
                    "eng",
                    cid,
                    revision,
                    account,
                    "mock_only".into(),
                    expiry
                )
                .await
                .is_err()
        );
    }
    assert_eq!(
        c.query_row(
            "SELECT revision FROM department_connectors WHERE connector_id=?",
            [cid],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    let grants = format!("{url}/eng/connectors/{cid}/grants");
    let grant:Value=admin.post(&grants).json(&json!({"agent_id":"agt_team_sec_fixer","action":"update","resource":"repo1","leader_only":true,"expires_at_ms":now_ms()+120000})).send().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    let gid = grant["grant_id"].as_str().unwrap();
    let ctx = ExecutionContext {
        request_id: "request1".into(),
        agent_id: "agt_team_sec_fixer".into(),
        task_id: "task1".into(),
        project_id: "p".into(),
        source: "human".into(),
        delegation_id: None,
        grant_id: gid.into(),
        action: "update".into(),
        resource: "repo1".into(),
        department_id: "eng".into(),
        connector_id: cid.into(),
    };
    let count = AtomicUsize::new(0);
    let dispatch = |server: String, action: String, args: Value| {
        count.fetch_add(1, Ordering::SeqCst);
        assert_eq!(server, "dept_mock");
        assert_eq!(action, "update");
        assert_eq!(args, json!({"value":"original"}));
        async { Ok("external-receipt".to_string()) }
    };
    let args = json!({"value":"original"});
    assert!(
        state
            .execute_department_http(&bob, &ctx, args.clone(), None)
            .await
            .is_err()
    );
    assert!(
        state
            .approve_connector_action(&bob, &alice, &ctx, &args)
            .is_err()
    );
    c.execute("UPDATE project_members SET role='editor'", [])
        .unwrap();
    assert!(
        state
            .execute_connector_action(&HeaderMap::new(), &ctx, args.clone(), None, dispatch)
            .await
            .is_err()
    );
    assert!(
        state
            .execute_connector_action(&bob, &ctx, args.clone(), None, dispatch)
            .await
            .is_err()
    );
    let mut wrong = ctx.clone();
    wrong.department_id = "finance".into();
    assert!(
        state
            .approve_connector_action(&bob, &alice, &wrong, &args)
            .is_err()
    );
    let mut child = ctx.clone();
    child.source = "routine".into();
    child.delegation_id = Some("delegated".into());
    c.execute("INSERT INTO delegation_grants(delegation_id,grant_id,principal_id,approver_id,task_id,trigger_source,expires_at_ms)
        VALUES('delegated',?,'usr_bob','usr_alice','task1','routine',0)",[gid]).unwrap();
    assert!(
        state
            .approve_connector_action(&bob, &alice, &child, &args)
            .is_err()
    );
    c.execute(
        "UPDATE delegation_grants SET expires_at_ms=?",
        [now_ms() + 120000],
    )
    .unwrap();
    child.resource = "repo2".into();
    assert!(
        state
            .approve_connector_action(&bob, &alice, &child, &args)
            .is_err()
    );
    let approval = state
        .approve_connector_action(&bob, &alice, &ctx, &args)
        .unwrap();
    assert!(
        state
            .execute_connector_action(
                &bob,
                &ctx,
                json!({"value":"changed"}),
                Some(&approval),
                dispatch
            )
            .await
            .is_err()
    );
    c.execute("UPDATE mcp_servers SET spec_json=replace(spec_json,'mock.invalid','changed.invalid') WHERE id='dept_mock'",[]).unwrap();
    assert!(
        state
            .execute_connector_action(&bob, &ctx, args.clone(), Some(&approval), dispatch)
            .await
            .is_err()
    );
    c.execute("UPDATE mcp_servers SET spec_json=replace(spec_json,'changed.invalid','mock.invalid') WHERE id='dept_mock'",[]).unwrap();
    c.execute(
        "UPDATE mcp_servers SET account_identity='different' WHERE id='dept_mock'",
        [],
    )
    .unwrap();
    assert!(
        state
            .approve_connector_action(&bob, &alice, &ctx, &args)
            .is_err()
    );
    c.execute(
        "UPDATE mcp_servers SET account_identity='service_ref' WHERE id='dept_mock'",
        [],
    )
    .unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 0);
    state
        .execute_connector_action(&bob, &ctx, args.clone(), Some(&approval), dispatch)
        .await
        .unwrap();
    assert!(
        state
            .execute_connector_action(&bob, &ctx, args.clone(), Some(&approval), dispatch)
            .await
            .is_err()
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let audit:String=c.query_row("SELECT status FROM connector_receipts WHERE principal_id='usr_bob' AND approval_id=? AND receipt_hash IS NOT NULL",[approval],|r|r.get(0)).unwrap();
    assert_eq!(audit, "completed");
    let audit_url = format!("{}/audit", url.strip_suffix("/departments").unwrap());
    assert_eq!(
        http.get(&audit_url)
            .headers(bob.clone())
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    let log = admin
        .get(&audit_url)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(log.contains("department_connector") && log.contains("request1"));
    assert!(!log.contains("original") && !log.contains("external-receipt"));
    c.execute("UPDATE departments SET leader_agent_id='agt_team_release_steward',revision=revision+1 WHERE id='eng'",[]).unwrap();
    assert!(
        state
            .approve_connector_action(&bob, &alice, &ctx, &args)
            .is_err()
    );
    assert_eq!(
        admin
            .get(format!("{url}/eng/identities"))
            .send()
            .await
            .unwrap()
            .json::<Vec<Value>>()
            .await
            .unwrap()
            .len(),
        1
    );
    c.execute("UPDATE departments SET leader_agent_id='agt_team_sec_fixer',revision=revision+1 WHERE id='eng'",[]).unwrap();
    let mut next = ctx.clone();
    next.request_id = "second".into();
    let outstanding = state
        .approve_connector_action(&bob, &alice, &next, &args)
        .unwrap();
    admin
        .delete(format!("{grants}/{gid}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    assert!(
        state
            .execute_connector_action(&bob, &next, args, Some(&outstanding), dispatch)
            .await
            .is_err()
    );
    assert_eq!(count.load(Ordering::SeqCst), 1);
    let iid = identity["identity_id"].as_str().unwrap();
    admin
        .delete(format!("{url}/eng/identities/{iid}"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(
        c.query_row(
            "SELECT status FROM department_connectors WHERE connector_id=?",
            [cid],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "disabled"
    );
}
