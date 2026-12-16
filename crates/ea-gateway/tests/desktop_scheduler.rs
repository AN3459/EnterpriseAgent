mod desktop_support;
use ea_computer::*;
use ea_gateway::desktop_scheduler::*;
use rusqlite::Connection;
#[test]
fn race_two_schedulers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("race.db");
    let db = Connection::open(&path).unwrap();
    desktop_support::setup(&db);
    for i in 0..20 {
        enqueue(&db, &i.to_string(), "owner", "h", i % 3, "r", 0).unwrap();
    }
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|s| {
        let mut joins = vec![];
        for _ in 0..2 {
            joins.push(s.spawn(|| {
                let mut c = Connection::open(&path).unwrap();
                barrier.wait();
                reserve(&mut c, "h", 1).unwrap()
            }));
        }
        assert_eq!(
            joins.into_iter().filter_map(|j| j.join().unwrap()).count(),
            1
        );
    });
}
#[test]
fn seeded_1000_segments() {
    let mut db = Connection::open_in_memory().unwrap();
    desktop_support::setup(&db);
    let mut seed = 20261216u64;
    for i in 0..20 {
        enqueue(&db, &i.to_string(), "owner", "h", i % 3, "r", 0).unwrap();
    }
    let mut driver = FakeDesktop::default();
    let mut old = None;
    let intent = Intent {
        target: "fixture".into(),
        op: "inspect".into(),
    };
    for t in 1..=1000 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let g = reserve(&mut db, "h", t).unwrap().unwrap();
        ack(&mut db, &g, t).unwrap();
        ack(&mut db, &g, t).unwrap();
        assert!(reserve(&mut db, "h", t).unwrap().is_none());
        driver.active = Some(g.clone());
        if let Some(ref prev) = old {
            assert_eq!(driver.execute(prev, 1, t, &intent), Status::Interrupted);
            assert!(dispatch(&mut db, prev, 1, "x", "r", t).is_err())
        }
        assert_eq!(driver.execute(&g, 1, t, &intent), Status::Verified);
        let run: String = db
            .query_row(
                "SELECT run_id FROM desktop_requests WHERE request_id=?",
                [&g.request],
                |r| r.get(0),
            )
            .unwrap();
        release(&mut db, &g, None, true, t).unwrap();
        old = Some(g);
        enqueue(&db, &run, "owner", "h", (seed % 3) as i64, "r", t).unwrap();
    }
    assert_eq!(driver.calls, 1000);
    sweep(&db, 130000).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(DISTINCT agent_id) FROM desktop_requests WHERE state='completed'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        20
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM desktop_requests WHERE state='queued'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn waiters_cannot_claim_each_other_and_late_calls_cannot_cross_turns() {
    let mut db = Connection::open_in_memory().unwrap();
    desktop_support::setup(&db);
    let a = enqueue(&db, "1", "owner", "h", 0, "rule", 0).unwrap();
    let b = enqueue(&db, "2", "owner", "h", 1, "rule", 1).unwrap();
    assert!(reserve_for(&mut db, "h", 2, Some(&b)).unwrap().is_none());
    let first = reserve_for(&mut db, "h", 3, Some(&a)).unwrap().unwrap();
    ack(&mut db, &first, 4).unwrap();
    release(&mut db, &first, None, true, 5).unwrap();
    let second = reserve_for(&mut db, "h", 6, Some(&b)).unwrap().unwrap();
    ack(&mut db, &second, 7).unwrap();
    let mut driver = FakeDesktop::default();
    driver.active = Some(second.clone());
    let intent = Intent {
        target: "fixture".into(),
        op: "inspect".into(),
    };
    assert_eq!(driver.execute(&first, 1, 8, &intent), Status::Interrupted);
    assert_eq!(driver.calls, 0);
    let action = dispatch(&mut db, &second, 1, "observe", "rule", 8).unwrap();
    assert_eq!(driver.execute(&second, 1, 9, &intent), Status::Verified);
    record_receipt(&mut db, &second, &action, &"b".repeat(64), 10).unwrap();
    release(&mut db, &second, None, true, 11).unwrap();
    assert_eq!(driver.calls, 1);
}
