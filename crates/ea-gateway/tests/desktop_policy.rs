use ea_gateway::desktop_policy::*;
use ea_policy::computer::*;
use rusqlite::Connection;
fn fixture() -> (Connection, Change, Vec<String>) {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../src/execution.sql"))
        .unwrap();
    db.execute_batch(SCHEMA).unwrap();
    let keys: Vec<String> = [
        "enterprise",
        "host:h",
        "department:d",
        "job:d:j",
        "bot:b",
        "project:p",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let rules = keys
        .iter()
        .map(|s| Rule {
            scope: s.clone(),
            enabled: true,
            mode: Mode::DedicatedAuto,
            host: "h".into(),
            target: "report".into(),
            resource: "https://reports.example.test".into(),
            identity: "reader".into(),
            actions: vec!["read".into(), "send".into()],
            expires_ms: i64::MAX,
            max_steps: 4,
        })
        .collect();
    (
        db,
        Change {
            expected_revision: 0,
            operation: "first".into(),
            reason: "fixture".into(),
            rules,
        },
        keys,
    )
}
#[test]
fn inherited_legacy_never_grants_desktop() {
    let (db, _, keys) = fixture();
    assert_eq!(
        resolve(&db, &keys, "report", "read", true, 0)
            .unwrap()
            .verdict,
        Verdict::Deny
    );
    for def in ea_core::context::computer_definitions() {
        assert!(ea_core::context::requires_explicit_capability(&def.name));
        assert!(ea_core::context::select_tool_definitions(Some(&[def.name])).is_empty());
    }
    assert!(
        serde_json::from_str::<ea_computer::Intent>(
            r#"{"target":"report","op":"read","approved":true}"#
        )
        .is_err()
    );
}
#[test]
fn cas_scope_revoke_corrupt() {
    let (mut db, mut v, mut keys) = fixture();
    assert_eq!(publish(&mut db, "admin", &v).unwrap(), 1);
    assert_eq!(publish(&mut db, "admin", &v).unwrap(), 1);
    assert!(publish(&mut db, "other", &v).is_err());
    for (op, allowed, steps, result) in [
        ("read", true, 1, Verdict::Allow),
        ("read", false, 0, Verdict::Deny),
        ("read", true, 4, Verdict::Deny),
        ("send", true, 0, Verdict::Ask),
    ] {
        assert_eq!(
            resolve(&db, &keys, "report", op, allowed, steps)
                .unwrap()
                .verdict,
            result
        )
    }
    keys[2] = "department:other".into();
    assert_eq!(
        resolve(&db, &keys, "report", "read", true, 0)
            .unwrap()
            .verdict,
        Verdict::Deny
    );
    keys[2] = "department:d".into();
    v.rules[4].enabled = false;
    v.operation = "revoke".into();
    v.expected_revision = 1;
    publish(&mut db, "admin", &v).unwrap();
    assert_eq!(
        resolve(&db, &keys, "report", "read", true, 0)
            .unwrap()
            .verdict,
        Verdict::Deny
    );
    db.execute("UPDATE computer_policy_bindings SET rule='invalid'", [])
        .unwrap();
    assert!(resolve(&db, &keys, "report", "read", true, 0).is_err());
}
#[test]
fn delegation_requires_independent_authority() {
    let (_, v, k) = fixture();
    let ctx = Context {
        authorized: true,
        delegated: true,
        delegation_valid: false,
        now: 1,
        steps: 0,
        required: &k,
        rules: &v.rules,
        revision: "r".into(),
    };
    assert_eq!(
        evaluate_computer_action(&ctx, "report", "read").verdict,
        Verdict::Deny
    );
}

#[test]
fn simultaneous_edits_have_one_winner_and_history_cannot_be_changed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("policy.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(include_str!("../src/execution.sql"))
        .unwrap();
    db.execute_batch(SCHEMA).unwrap();
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let tasks = ["owner", "it"].map(|actor| {
        let fence = barrier.clone();
        let mut conn = Connection::open(&path).unwrap();
        std::thread::spawn(move || {
            let (_, change, _) = fixture();
            fence.wait();
            publish(&mut conn, actor, &change).is_ok()
        })
    });
    assert_eq!(
        tasks
            .map(|h| h.join().unwrap())
            .into_iter()
            .filter(|x| *x)
            .count(),
        1
    );
    assert_eq!(revision(&db).unwrap(), 1);
    assert!(
        db.execute("DELETE FROM computer_policy_revisions", [])
            .is_err()
    );
    assert!(
        db.execute("UPDATE computer_policy_revisions SET reason='changed'", [])
            .is_err()
    );
}

#[test]
fn delegated_edits_never_drop_confirmation_or_expand_grants() {
    let (_, v, _) = fixture();
    let mut base = v.rules[2].clone();
    base.mode = Mode::Confirm;
    let mut new = base.clone();
    new.actions.clear();
    assert!(new.restricts(&base));
    new.mode = Mode::Observe;
    assert!(!new.restricts(&base));
    new.mode = Mode::Confirm;
    new.resource.push_str("/another");
    assert!(!new.restricts(&base));
    new = base.clone();
    new.max_steps += 1;
    assert!(!new.restricts(&base));
    new = base.clone();
    base.enabled = false;
    assert!(!new.restricts(&base));
}
