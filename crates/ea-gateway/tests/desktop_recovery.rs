mod desktop_support;
use ea_gateway::desktop_scheduler::*;
use rusqlite::Connection;
fn active() -> (Connection, ea_computer::Grant) {
    let mut db = Connection::open_in_memory().unwrap();
    desktop_support::setup(&db);
    enqueue(&db, "1", "owner", "h", 0, "r", 0).unwrap();
    let g = reserve(&mut db, "h", 1).unwrap().unwrap();
    ack(&mut db, &g, 2).unwrap();
    (db, g)
}
#[test]
fn partition_sleep_input_and_lost_receipt() {
    for fault in 0..5 {
        let (mut db, g) = active();
        dispatch(&mut db, &g, 1, "intent", "r", 3).unwrap();
        match fault {
            0 => sweep(&db, 9000).unwrap(),
            1 => sweep(&db, 0).unwrap(),
            2 => {
                db.execute("INSERT INTO session_inputs(principal_id,session_id,client_message_id,server_seq,payload_json,payload_digest,attachments_json,state,created_at_ms,updated_at_ms) VALUES('1','1','msg',1,'{}','','[]','received',4,4)",[]).unwrap();
            }
            3 => release(&mut db, &g, None, false, 5).unwrap(),
            _ => release(&mut db, &g, None, true, 5).unwrap(),
        }
        assert_eq!(
            db.query_row("SELECT state FROM desktop_actions", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "unknown"
        );
        assert!(enqueue(&db, "1", "owner", "other", 1, "r", 6).is_err());
        assert!(reserve(&mut db, "h", 6).unwrap().is_none());
    }
}
#[test]
fn two_hosts_and_model_yield() {
    let (mut db, mut g) = active();
    enqueue(&db, "2", "owner", "other", 1, "r", 3).unwrap();
    assert!(reserve(&mut db, "other", 3).unwrap().is_some());
    heartbeat(&mut db, &mut g, 2000).unwrap();
    let a = dispatch(&mut db, &g, 1, "intent", "r", 2001).unwrap();
    release(&mut db, &g, Some((&a, &"a".repeat(64))), true, 2002).unwrap();
    enqueue(&db, "3", "owner", "h", 0, "r", 2003).unwrap();
    let next = reserve(&mut db, "h", 2004).unwrap().unwrap();
    assert!(next.epoch > g.epoch);
    assert!(dispatch(&mut db, &g, 2, "late", "r", 17002).is_err());
}
#[test]
fn lost_ack_and_unwritable_journal_are_fail_closed() {
    let mut db = Connection::open_in_memory().unwrap();
    desktop_support::setup(&db);
    enqueue(&db, "1", "owner", "h", 0, "r", 0).unwrap();
    let g = reserve(&mut db, "h", 1).unwrap().unwrap();
    assert!(dispatch(&mut db, &g, 1, "late", "r", 2).is_err());
    sweep(&db, 8002).unwrap();
    assert!(ack(&mut db, &g, 8003).is_err());
    let (mut db, g) = active();
    db.pragma_update(None, "query_only", true).unwrap();
    assert!(dispatch(&mut db, &g, 1, "late", "r", 3).is_err());
    db.pragma_update(None, "query_only", false).unwrap();
    db.execute(
        "UPDATE task_runs SET revision=revision+1,state='waiting_approval' WHERE run_id='1'",
        [],
    )
    .unwrap();
    assert!(dispatch(&mut db, &g, 1, "late", "r", 4).is_err());
}

#[test]
fn receipt_replay_is_not_an_action_and_conflicting_proof_is_rejected() {
    let (mut db, mut grant) = active();
    let first = dispatch(&mut db, &grant, 1, "a", "r", 4).unwrap();
    let digest = "a".repeat(64);
    assert!(dispatch(&mut db, &grant, 2, "b", "r", 5).is_err());
    record_receipt(&mut db, &grant, &first, &digest, 6).unwrap();
    assert!(record_receipt(&mut db, &grant, &first, &"b".repeat(64), 6).is_err());
    let old = grant.clone();
    heartbeat(&mut db, &mut grant, 1000).unwrap();
    assert!(dispatch(&mut db, &old, 2, "b", "r", 1001).is_err());
    let second = dispatch(&mut db, &grant, 2, "b", "r", 1002).unwrap();
    release(&mut db, &grant, Some((&second, &digest)), true, 1003).unwrap();
    record_receipt(&mut db, &grant, &first, &digest, 9000).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM desktop_actions WHERE state='verified'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        2
    );
}

#[test]
fn manual_disposition_does_not_repeat_or_reenable_machine() {
    let (mut db, g) = active();
    let id = dispatch(&mut db, &g, 1, "write", "r", 3).unwrap();
    sweep(&db, 10000).unwrap();
    assert!(reconnect(&mut db, "h", "h", "new", 2, true, 10001).is_err());
    let mut input = Review {
        operation: "op".into(),
        disposition: "observed".into(),
        proof_digest: "f".repeat(64),
    };
    review(&mut db, "admin", &id, &input, 10002).unwrap();
    review(&mut db, "admin", &id, &input, 10003).unwrap();
    input.disposition = "not_observed".into();
    assert!(review(&mut db, "admin", &id, &input, 10004).is_err());
    assert!(reserve(&mut db, "h", 10005).unwrap().is_none());
    for (reg, instance, generation, clean) in [
        ("other", "new", 2, true),
        ("h", "instance", 2, true),
        ("h", "new", 1, true),
        ("h", "new", 2, false),
    ] {
        assert!(reconnect(&mut db, "h", reg, instance, generation, clean, 10006).is_err());
    }
    reconnect(&mut db, "h", "h", "new", 2, true, 10007).unwrap();
    assert!(enqueue(&db, "1", "owner", "h", 1, "r", 10008).is_err());
    enqueue(&db, "2", "owner", "h", 1, "r", 10009).unwrap();
    let fresh = reserve(&mut db, "h", 10010).unwrap().unwrap();
    assert!(fresh.epoch > g.epoch);
    assert!(ack(&mut db, &g, 10011).is_err());
    ack(&mut db, &fresh, 10011).unwrap();
}

#[test]
fn restored_console_and_replaced_business_owner_fence_before_dispatch() {
    for event in [
        "UPDATE desktop_hosts SET bridge_instance='replacement',console_generation=2 WHERE host_id='h'",
        "UPDATE queue_entries SET lease_owner='replacement' WHERE run_id='1'",
        "UPDATE queue_entries SET lease_epoch=2 WHERE run_id='1'",
    ] {
        let (mut db, g) = active();
        db.execute(event, []).unwrap();
        assert!(dispatch(&mut db, &g, 1, "late", "r", 3).is_err());
        assert_eq!(
            db.query_row(
                "SELECT state FROM desktop_hosts WHERE host_id='h'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "quarantined"
        );
    }
}

#[test]
fn waiting_for_approval_holds_no_foreground_and_timeout_cannot_restore_grant() {
    let (mut db, g) = active();
    release(&mut db, &g, None, true, 3).unwrap();
    db.execute(
        "UPDATE task_runs SET state='waiting_approval',revision=revision+1 WHERE run_id='1'",
        [],
    )
    .unwrap();
    db.execute("INSERT INTO approval_requests(approval_id,run_id,lease_epoch,action_digest,scope_digest,deadline,category) VALUES('approval','1',1,'effect','policy',100,'computer_action')",[]).unwrap();
    enqueue(&db, "2", "owner", "h", 1, "r", 4).unwrap();
    let next = reserve(&mut db, "h", 5).unwrap().unwrap();
    ack(&mut db, &next, 6).unwrap();
    db.execute("UPDATE task_runs SET state='needs_review',revision=revision+1,updated_at_ms=101 WHERE run_id='1'",[]).unwrap();
    assert_eq!(
        db.query_row("SELECT status FROM approval_requests", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "expired"
    );
    assert!(dispatch(&mut db, &g, 1, "late", "r", 102).is_err());
    assert!(dispatch(&mut db, &next, 1, "current", "r", 103).is_ok());
}

#[test]
fn browser_review_requires_stopped_run_and_preserves_the_original_effect() {
    let mut db = Connection::open_in_memory().unwrap();
    desktop_support::setup(&db);
    let effect = "a".repeat(64);
    let action = format!("browser-{effect}");
    db.execute(
        "INSERT INTO browser_steps VALUES('1',?,'started',NULL)",
        [effect],
    )
    .unwrap();
    let input = Review {
        operation: "op".into(),
        disposition: "not_observed".into(),
        proof_digest: "b".repeat(64),
    };
    assert!(review(&mut db, "admin", &action, &input, 100).is_err());
    db.execute("UPDATE task_runs SET state='needs_review',revision=revision+1,updated_at_ms=101 WHERE run_id='1'",[]).unwrap();
    review(&mut db, "admin", &action, &input, 102).unwrap();
    review(&mut db, "admin", &action, &input, 103).unwrap();
    assert!(review(&mut db, "other", &action, &input, 104).is_err());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM desktop_events WHERE kind='reviewed'",
            [],
            |r| r.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
    assert!(db
        .execute("UPDATE browser_steps SET state='verified'", [])
        .is_err());
    assert!(db.execute("DELETE FROM browser_steps", []).is_err());
    assert!(enqueue(&db, "1", "owner", "h", 0, "r", 105).is_err());
}

#[test]
fn clean_bridge_restart_must_not_replace_a_queued_or_active_epoch() {
    let mut db = Connection::open_in_memory().unwrap();
    desktop_support::setup(&db);
    reconnect(&mut db, "h", "h", "boot2", 2, true, 10).unwrap();
    assert!(reconnect(&mut db, "h", "h", "boot1", 1, true, 11).is_err());
    enqueue(&db, "1", "owner", "h", 0, "r", 12).unwrap();
    assert!(reconnect(&mut db, "h", "h", "boot3", 3, true, 13).is_err());
    assert!(registered_host(&db, "h", Some("d")));
    let g = reserve(&mut db, "h", 14).unwrap().unwrap();
    assert!(registered_host(&db, "h", Some("d")));
    assert!(!registered_host(&db, "h", Some("other")));
    ack(&mut db, &g, 15).unwrap();
    assert!(registered_host(&db, "h", Some("d")));
    assert!(reconnect(&mut db, "h", "h", "boot3", 3, true, 16).is_err());
    assert!(db
        .execute(
            "INSERT INTO browser_steps VALUES('1','b','started',NULL)",
            []
        )
        .is_err());
    db.execute(
        "INSERT INTO browser_steps VALUES('2','b','started',NULL)",
        [],
    )
    .unwrap();
    assert!(db
        .execute(
            "INSERT INTO browser_steps VALUES('2','c','started',NULL)",
            []
        )
        .is_err());
}
