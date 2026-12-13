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
