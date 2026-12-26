//! 3B-02. Storage invariants survive concurrent administrators, expiry and restart.
use ea_extensions::memory::{DocumentEdit, MemoryStore, PreferenceResult, temporary_rule};
use ea_protocol::{MemoryScope, MemoryTier};
use rusqlite::Connection;

#[test]
fn active_rulebook_caps_do_not_block_revision_or_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("enterprise_agent.db");
    let store = MemoryStore::open(&path).unwrap();
    let db = Connection::open(&path).unwrap();
    let version = || store.memory_document("team", None).unwrap().version;
    for i in 0..12 {
        let content = if i == 0 {
            "Temporarily freeze releases".into()
        } else {
            format!("Run check {i}")
        };
        assert!(matches!(
            store
                .commit_coaching_with_ttl(
                    "team",
                    "admin",
                    version(),
                    &format!("k{i}"),
                    &content,
                    false,
                    (i == 0).then_some(7)
                )
                .unwrap(),
            PreferenceResult::Created(_)
        ));
    }
    let original = version();
    let err = store
        .commit_coaching("team", "admin", original, "extra", "Report coverage", false)
        .unwrap_err();
    assert!(err.to_string().contains("coaching_cap_reached"));
    assert_eq!(version(), original);
    assert!(matches!(
        store
            .commit_coaching("team", "admin", original, "k2", "Updated check", true)
            .unwrap(),
        PreferenceResult::Updated(_)
    ));
    let summary = store.get_team_context_summary("team", 0).unwrap();
    assert!(summary.prose.contains("Updated check") && !summary.prose.contains("Run check 2"));
    assert!(summary.prose.contains("freeze releases"));
    assert_eq!(
        db.query_row(
            "SELECT expires_at_ms-learned_at_ms FROM memories WHERE key='k0'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap()
            / 3600000,
        168
    );
    db.execute("UPDATE memories SET expires_at_ms=1 WHERE key='k0'", [])
        .unwrap();
    let reopened = MemoryStore::open(&path).unwrap();
    let current = reopened.get_team_context_summary("team", 0).unwrap();
    assert!(current.memory_version > summary.memory_version);
    assert!(!current.prose.contains("freeze releases"));
    assert_eq!(current.approved_fact_count, 11);
    assert!(
        !store
            .format_bootstrap_block_for_agent_strict("team")
            .unwrap()
            .contains("freeze releases")
    );
    assert_eq!(reopened.expire_rules("team").unwrap(), 0);
    let doc = store.memory_document("team", None).unwrap();
    let edited = store
        .sync_memory_document(DocumentEdit {
            agent: "team",
            actor: "admin",
            expected_version: Some(doc.version),
            summary: &doc.summary,
            entries: &[],
            private_entries: None,
        })
        .unwrap()
        .unwrap();
    assert!(edited.records.is_empty());
    assert!(!edited.summary.contains("Updated check"));
    assert!(matches!(
        store
            .commit_coaching("team", "admin", doc.version, "k2", "Stale", true)
            .unwrap(),
        PreferenceResult::Skipped
    ));
}

#[test]
fn temporary_markers_are_required_and_the_byte_cap_is_utf8() {
    let dir = tempfile::tempdir().unwrap();
    let store = MemoryStore::open(&dir.path().join("memory.db")).unwrap();
    let version = || store.memory_document("team", None).unwrap().version;
    for text in [
        "until Friday",
        "for this sprint",
        "temporarily",
        "\u{672c}\u{5468}",
        "\u{6682}\u{65f6}",
    ] {
        assert!(temporary_rule(text));
    }
    for (text, days) in [
        ("Temporarily freeze", Some(30)),
        ("Permanent rule", Some(14)),
        ("until Friday", None),
    ] {
        assert!(
            store
                .commit_coaching_with_ttl("team", "admin", version(), "invalid", text, false, days)
                .is_err()
        );
    }
    store
        .commit_coaching(
            "team",
            "admin",
            version(),
            "exact",
            &"é".repeat(1600),
            false,
        )
        .unwrap();
    assert!(
        store
            .commit_coaching("team", "admin", version(), "overflow", "a", false)
            .is_err()
    );
    assert!(
        store
            .commit_coaching("team", "admin", version(), "exact", &"é".repeat(1601), true)
            .is_err()
    );
    store
        .commit_coaching_with_ttl(
            "team",
            "admin",
            version(),
            "exact",
            "Temporarily stop releases",
            true,
            Some(14),
        )
        .unwrap();
}

#[test]
fn two_connections_race_for_last_group_rule_and_hypotheses_are_quarantined() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("memory.db");
    let store = MemoryStore::open(&path).unwrap();
    let scope = "group_boro:one";
    let add = |s: &MemoryStore, n: usize| {
        s.upsert_detailed(
            MemoryScope::Agent,
            None,
            Some(scope),
            Some("owner"),
            &format!("group_rule_{n}"),
            "Release process",
            vec!["group_living_memory".into()],
            MemoryTier::Profile,
            0,
        )
    };
    for n in 0..11 {
        add(&store, n).unwrap();
    }
    let barrier = std::sync::Barrier::new(2);
    let wins = std::thread::scope(|threads| {
        let jobs = [11, 12].map(|n| {
            let s = MemoryStore::open(&path).unwrap();
            let barrier = &barrier;
            threads.spawn(move || {
                barrier.wait();
                add(&s, n).is_ok()
            })
        });
        jobs.into_iter()
            .map(|handle| handle.join().unwrap())
            .filter(|ok| *ok)
            .count()
    });
    assert_eq!(wins, 1);
    for n in 0..14 {
        store
            .append_group_hypothesis(scope, &format!("Unconfirmed {n}"))
            .unwrap();
    }
    let records = store.list_agent_scoped_only(scope, 50).unwrap();
    assert_eq!(records.len(), 22);
    assert_eq!(
        records
            .iter()
            .filter(|r| r.tier == MemoryTier::Profile && !r.content.contains("Unconfirmed"))
            .count(),
        12
    );
    assert_eq!(
        records
            .iter()
            .filter(|r| r.tier == MemoryTier::Log && r.content.starts_with("[bot_hypothesis]"))
            .count(),
        10
    );
    assert!(
        store
            .list_agent_scoped_only("group_boro:two", 50)
            .unwrap()
            .is_empty()
    );
    assert!(store.append_group_hypothesis("personal", "test").is_err());
    let db = Connection::open(&path).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE memories SET expires_at_ms=1 WHERE expires_at_ms-learned_at_ms=604800000",
            []
        )
        .unwrap(),
        10
    );
    assert_eq!(store.list_agent_scoped_only(scope, 50).unwrap().len(), 12);
    assert!(
        !store
            .get_team_context_summary(scope, 0)
            .unwrap()
            .prose
            .contains("Unconfirmed")
    );
}

#[test]
fn legacy_overflow_is_archived_once_and_removed_from_existing_summary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("memory.db");
    {
        let store = MemoryStore::open(&path).unwrap();
        let db = Connection::open(&path).unwrap();
        db.execute_batch("DROP TRIGGER memory_active_cap_insert")
            .unwrap();
        for index in 0..13 {
            db.execute(r#"INSERT INTO memories(id,scope,workspace_cwd,agent_id,author_id,key,content,tags_json,updated_at_ms,tier,learned_at_ms)
              VALUES(?1,'agent','agent:team','team','admin',?1,?1,'["admin_coaching"]',?2,'profile',?2)"#,
              rusqlite::params![format!("legacy_{index}"),index+1]).unwrap();
        }
        assert!(
            store
                .bump_team_context_summary("team")
                .unwrap()
                .prose
                .contains("legacy_0")
        );
    }
    for _ in 0..2 {
        let store = MemoryStore::open(&path).unwrap();
        let summary = store.get_team_context_summary("team", 0).unwrap();
        assert_eq!(summary.approved_fact_count, 12);
        assert!(!summary.prose.contains("legacy_0"));
        assert!(summary.prose.contains("legacy_12"));
        let db = Connection::open(&path).unwrap();
        assert_eq!(db.query_row("SELECT count(*) FROM memory_rule_archive WHERE author_id='admin' AND id='legacy_0'",[],|r|r.get::<_,usize>(0)).unwrap(),1);
    }
}
