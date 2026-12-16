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
