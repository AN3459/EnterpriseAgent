//! Transactions use distinct connections to the real bootstrapped database.
use super::*;
use ea_llm::accounting::{MeterUsage, ModelAttempt};
use ea_protocol::SessionInputState;
use rusqlite::TransactionBehavior::Immediate;

const QA: &str = "agt_team_qa_verifier";
const DEV: &str = "agt_team_dev_engineer";
const ACTOR: &str = "usr_alice";

struct Fixture {
    state: Arc<GatewayState>,
    dir: tempfile::TempDir,
    dept: String,
    parent: CollabBinding,
    limits: Limits,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let state = GatewayState::initialize(dir.path().into(), None).unwrap();
        let dept = crate::rd_pipeline::bootstrap_standard_rd_department(
            &state,
            &state.agent_store.resolve_principal(ACTOR),
            None,
        )
        .unwrap();
        let limits = Limits {
            enabled: true,
            mode: BudgetMode::Enforce,
            active: 1,
            fanout: 1,
            depth: 3,
            turns: 10,
            tokens: 1000,
            revision: 0,
        };
        let parent = CollabBinding {
            root: "root".into(),
            work: "parent".into(),
            revision: 1,
        };
        {
            let mut conn = state.executions.db.lock();
            let tx = conn.transaction_with_behavior(Immediate).unwrap();
            tx.execute("INSERT INTO collab_roots(root_id,origin_key,requester_id,department_id,state,deadline_ms,policy_json)
                VALUES('root','event',?,?,'active',?,?)",params![ACTOR,dept,now_ms()+600000,json!(limits).to_string()]).unwrap();
            tx.execute("INSERT INTO collab_work_items(work_id,root_id,intent_key,input_digest,acceptance_json,eligibility_json,root_revision,state)
                VALUES('parent','root','origin','input','{}','[]',1,'ready')",[]).unwrap();
            insert_run(&tx, "parent_run", DEV, &dept, &state.executions.owner);
            work::try_assign_tx(&tx, &parent, "parent_run", DEV, "origin").unwrap();
            tx.commit().unwrap();
        }
        Self {
            state,
            dir,
            dept,
            parent,
            limits,
        }
    }
    fn db(&self) -> Connection {
        let db = Connection::open(self.dir.path().join("enterprise_agent.db")).unwrap();
        db.execute_batch("PRAGMA foreign_keys=ON").unwrap();
        db
    }
    fn claim(&self) -> CollabBinding {
        let mut db = self.db();
        let tx = db.transaction_with_behavior(Immediate).unwrap();
        let b = work::admit_child(
            &tx,
            &self.parent,
            "a",
            "v3",
            &[QA],
            ("dev", "qa"),
            &self.limits,
            true,
        )
        .unwrap();
        insert_run(&tx, "child", QA, &self.dept, &self.state.executions.owner);
        work::try_assign_tx(&tx, &b, "child", QA, "executor").unwrap();
        tx.commit().unwrap();
        b
    }
    fn hold(&self) {
        let payload = serde_json::from_value(json!({"prompt":"Hold release"})).unwrap();
        for _ in 0..2 {
            self.state
                .executions
                .record_session_input(
                    ACTOR,
                    "parent_run",
                    "revision",
                    None,
                    None,
                    &payload,
                    &[],
                    &[],
                    SessionInputState::Received,
                    Some("parent_run"),
                    None,
                )
                .unwrap();
        }
    }
}
fn insert_run(tx: &Connection, id: &str, agent: &str, dept: &str, owner: &str) {
    tx.execute("INSERT INTO task_runs(run_id,root_run_id,session_id,requester_id,agent_id,department_id,source,request_key,input_digest,
        payload_json,state,deadline,created_at_ms,updated_at_ms) VALUES(?1,?1,?1,?2,?3,?4,'human',?1,'input','{}','running',?5,0,0)",
        params![id,ACTOR,agent,dept,now_ms()+600000]).unwrap();
    tx.execute(
        "INSERT INTO queue_entries(queue_id,run_id,lane_id,lease_owner,lease_epoch,lease_until)
        VALUES(?1,?1,?1,?2,1,?3)",
        params![id, owner, now_ms() + 600000],
    )
    .unwrap();
}

fn count(db: &Connection, table: &str) -> i64 {
    db.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}
fn attempt(limit: u64) -> ModelAttempt {
    ModelAttempt {
        call_id: Uuid::new_v4(),
        attempt_no: 1,
        purpose: ea_llm::Purpose::Compression,
        limit,
        pool_wait_ms: 83,
    }
}

// 2C-03. Only one of two simultaneous requests can use the last 400 tokens.
#[tokio::test]
async fn conservative_attempts_survive_restart_and_race() {
    let f = Fixture::new();
    let owner = &f.state.executions.owner;
    let mut db = f.db();
    let a = attempt(600);
    let tx = db.transaction_with_behavior(Immediate).unwrap();
    budget::reserve_tx(&tx, "parent_run", owner, a, BudgetMode::Enforce).unwrap();
    budget::send_tx(&tx, "parent_run", owner, a, BudgetMode::Enforce).unwrap();
    for _ in 0..2 {
        budget::finish_tx(
            &tx,
            "parent_run",
            a,
            Some(MeterUsage {
                generated: 600,
                reasoning: 500,
                ..Default::default()
            }),
        )
        .unwrap();
    }
    tx.commit().unwrap();
    let barrier = std::sync::Barrier::new(2);
    let winner = std::thread::scope(|scope| {
        let handles = [f.db(), f.db()].map(|mut db| {
            let barrier = &barrier;
            scope.spawn(move || {
                let a = attempt(300);
                barrier.wait();
                let tx = db.transaction_with_behavior(Immediate).unwrap();
                budget::reserve_tx(&tx, "parent_run", owner, a, BudgetMode::Enforce).ok()?;
                budget::send_tx(&tx, "parent_run", owner, a, BudgetMode::Enforce).unwrap();
                tx.commit().unwrap();
                Some(a)
            })
        });
        let winners = handles
            .into_iter()
            .filter_map(|h| h.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(winners.len(), 1);
        winners[0]
    });
    budget::finish_tx(&db, "parent_run", winner, None).unwrap();
    assert!(
        budget::reserve_tx(&db, "parent_run", owner, attempt(300), BudgetMode::Enforce).is_err()
    );
    let observed = attempt(300);
    budget::reserve_tx(&db, "parent_run", owner, observed, BudgetMode::Observe).unwrap();
    assert_eq!(count(&db, "collab_model_attempts WHERE would_reject=1"), 1);
    budget::finish_tx(&db, "parent_run", observed, None).unwrap();
    for _ in 0..2 {
        budget::finish_tx(
            &db,
            "parent_run",
            winner,
            Some(MeterUsage {
                generated: 80,
                ..Default::default()
            }),
        )
        .unwrap();
    }
    let last = attempt(320);
    budget::reserve_tx(&db, "parent_run", owner, last, BudgetMode::Enforce).unwrap();
    budget::send_tx(&db, "parent_run", owner, last, BudgetMode::Enforce).unwrap();
    assert!(budget::reserve_tx(&db, "parent_run", owner, attempt(1), BudgetMode::Enforce).is_err());
    let _restart = GatewayState::initialize(f.dir.path().into(), None).unwrap();
    assert_eq!(
        count(
            &db,
            "collab_model_attempts WHERE state='unknown' AND pool_wait_ms=83"
        ),
        1
    );
    assert_eq!(count(&db, "collab_model_attempts WHERE state='settled'"), 2);
    assert_eq!(
        count(&db, "collab_model_attempts WHERE state='released'"),
        1
    );
}

// 2B-01, 2C-01. A queued owner cannot be stolen. Terminal events release exactly once.
#[tokio::test]
async fn single_candidate_across_connections_and_no_orphan_branch() {
    let f = Fixture::new();
    let mut db = f.db();
    let tx = db.transaction_with_behavior(Immediate).unwrap();
    let b = work::admit_child(
        &tx,
        &f.parent,
        "step",
        "v3",
        &[QA, DEV],
        ("dev", "qa"),
        &f.limits,
        true,
    )
    .unwrap();
    assert!(
        work::admit_child(
            &tx,
            &f.parent,
            "overflow",
            "v3",
            &[DEV],
            ("dev", "sre"),
            &f.limits,
            true
        )
        .is_err()
    );
    work::admit_child(
        &tx,
        &f.parent,
        "reply",
        "v3",
        &[DEV],
        ("qa", "dev"),
        &f.limits,
        false,
    )
    .unwrap();
    tx.commit().unwrap();
    let barrier = std::sync::Barrier::new(3);
    std::thread::scope(|scope| {
        for (agent, id) in [(QA, "one"), (QA, "two"), (DEV, "other")] {
            let mut db = f.db();
            let (barrier, b, dept, owner) = (&barrier, &b, &f.dept, &f.state.executions.owner);
            scope.spawn(move || {
                barrier.wait();
                let tx = db.transaction_with_behavior(Immediate).unwrap();
                insert_run(&tx, id, agent, dept, owner);
                if work::try_assign_tx(&tx, b, id, agent, "executor").is_ok() {
                    tx.commit().unwrap()
                }
            });
        }
    });
    assert_eq!(count(&db, "task_runs"), 2);
    assert_eq!(
        count(
            &db,
            "collab_work_items WHERE owner_agent_id='agt_team_qa_verifier' AND owner_epoch=1"
        ),
        1
    );
    for _ in 0..2 {
        db.execute(
            "UPDATE task_runs SET state='cancelled',revision=revision+1 WHERE agent_id=? AND state='running'",
            [QA],
        )
        .unwrap();
    }
    assert_eq!(count(&db, "collab_budget_events WHERE metric='release'"), 1);
    let tx = db.transaction_with_behavior(Immediate).unwrap();
    work::admit_child(
        &tx,
        &f.parent,
        "new",
        "v4",
        &[DEV],
        ("dev", "sre"),
        &f.limits,
        true,
    )
    .unwrap();
    tx.commit().unwrap();
}

// 2B-02. Dependencies are immutable, root-scoped, include implicit waits and never trust an old revision.
#[tokio::test]
async fn prerequisites_reject_cycles_and_stale_reports() {
    let f = Fixture::new();
    let db = f.db();
    for key in ["a", "b", "c"] {
        db.execute("INSERT INTO collab_work_items(work_id,root_id,parent_id,intent_key,input_digest,acceptance_json,eligibility_json,root_revision,state)
            VALUES(?1,'root','parent',?1,'v3','{}','[]',1,'ready')",[key]).unwrap();
    }
    let add = |x: &str, y: &str| {
        db.execute(
            "INSERT INTO collab_dependencies VALUES('root',?,?)",
            params![x, y],
        )
    };
    assert!(add("a", "a").is_err());
    assert!(add("a", "parent").is_err());
    assert!(add("a", "missing").is_err());
    add("a", "b").unwrap();
    add("b", "c").unwrap();
    assert!(add("c", "a").is_err());
    db.execute(
        "UPDATE collab_work_items SET state='review' WHERE work_id='c'",
        [],
    )
    .unwrap();
    assert_eq!(count(&db, "collab_work_items WHERE state='blocked'"), 2);
    f.hold();
    assert_eq!(
        count(&db, "collab_roots WHERE revision=2 AND state='held'"),
        1
    );
    db.execute(
        "UPDATE collab_work_items SET state='satisfied' WHERE work_id='c'",
        [],
    )
    .unwrap();
    assert_eq!(count(&db, "collab_work_items WHERE state='ready'"), 0);
}

// 2B-03 / 2B-04. Lost receipt and late approval must never trigger a second write.
#[tokio::test]
async fn effect_fencing_survives_hold_expiry_and_recovery() {
    let f = Fixture::new();
    let b = f.claim();
    let db = f.db();
    let owner = &f.state.executions.owner;
    let args = json!({"command":"publish"});
    let (key, epoch, revision) =
        effects::prepare_tx(&db, "child", owner, "run_shell", &args).unwrap();
    assert!(effects::prepare_tx(&db, "parent_run", owner, "run_shell", &args).is_err());
    assert!(
        effects::begin_tx(&db, "child", owner, &key, epoch, revision, Some("missing")).is_err()
    );
    effects::receipt_tx(&db, "child", &key, epoch, false, "unsent").unwrap();
    let (retry, _, _) = effects::prepare_tx(&db, "child", owner, "run_shell", &args).unwrap();
    assert_eq!(retry, key);
    effects::begin_tx(&db, "child", owner, &key, epoch, revision, None).unwrap();
    assert!(effects::begin_tx(&db, "child", owner, &key, epoch, revision, None).is_err());
    db.execute(
        "UPDATE queue_entries SET lease_until=0 WHERE run_id='child'",
        [],
    )
    .unwrap();
    reconcile(&f.state).unwrap();
    reconcile(&f.state).unwrap();
    assert!(effects::unresolved(&db, &b.work).unwrap());
    assert_eq!(count(&db, "collab_work_items WHERE state='review'"), 1);
    assert_eq!(count(&db, "collab_budget_events WHERE metric='release'"), 0);
    for _ in 0..2 {
        effects::receipt_tx(&db, "child", &key, epoch, true, "late").unwrap();
    }
    assert_eq!(count(&db, "collab_operation_events"), 2);
    assert_eq!(count(&db, "collab_operations WHERE state='unknown'"), 1);
    let _restart = GatewayState::initialize(f.dir.path().into(), None).unwrap();
    assert!(effects::unresolved(&db, &b.work).unwrap());
}

#[tokio::test]
async fn input_wins_before_final_permit_and_refuses_late_approval() {
    let f = Fixture::new();
    f.claim();
    let db = f.db();
    let owner = &f.state.executions.owner;
    let (key, epoch, revision) =
        effects::prepare_tx(&db, "child", owner, "edit_file", &json!({"path":"a"})).unwrap();
    f.hold();
    assert!(effects::begin_tx(&db, "child", owner, &key, epoch, revision, None).is_err());
    assert_eq!(count(&db, "collab_operations WHERE state='no_effect'"), 1);
}

// 2C-02. A deployment slot and the strictest matched rule both apply.
#[tokio::test]
async fn policy_tightens_existing_roots_without_minting_new_capacity() {
    let f = Fixture::new();
    let db = f.db();
    let mut config = f.state.config.read().clone();
    config.inference.max_in_flight = 1;
    assert_eq!(Limits::deployment(&config, &f.dept).active, 1);
    config.inference.max_in_flight = 12;
    assert_eq!(Limits::deployment(&config, &f.dept).active, 4);
    db.execute("INSERT INTO collab_policy_revisions VALUES(?,1)", [&f.dept])
        .unwrap();
    db.execute(
        "INSERT INTO bot_collab_policies VALUES(?,'*','*',1,0,3,1,1,1000,0,'usr_alice')",
        [&f.dept],
    )
    .unwrap();
    assert_eq!(refresh(&db, "root").unwrap().turns, 3);
    db.execute("UPDATE bot_collab_policies SET max_turns_per_task=15", [])
        .unwrap();
    db.execute("UPDATE collab_policy_revisions SET revision=2", [])
        .unwrap();
    assert_eq!(refresh(&db, "root").unwrap().turns, 3);
}

// 3C-02. A durable change to progress resets the hop window. Mere retries do not.
#[tokio::test]
async fn no_progress_or_approval_storm_fences_future_claims() {
    let f = Fixture::new();
    let b = f.claim();
    let mut db = f.db();
    for hop in 0..6 {
        let tx = db.transaction_with_behavior(Immediate).unwrap();
        if hop == 2 {
            tx.execute(
                "UPDATE task_runs SET result_json=? WHERE run_id='parent_run'",
                [json!({"verification":{"engineering":{"head_commit":"new"}}}).to_string()],
            )
            .unwrap();
        }
        assert_eq!(progress::handoff(&tx, &b.root, &b.work).unwrap(), hop == 5);
        tx.commit().unwrap();
    }
    drop(db);
    let db = f.db();
    assert!(db.prepare("SELECT 1 FROM collab_roots WHERE state='held' AND reason_code='no_progress_ceremony_loop'
        AND handoff_hops_since_progress=3").unwrap().exists([]).unwrap());
    assert!(
        db.prepare("SELECT 1 FROM collab_work_items WHERE work_id=? AND state='review'")
            .unwrap()
            .exists([b.work])
            .unwrap()
    );

    let f = Fixture::new();
    f.claim();
    let mut db = f.db();
    let now = now_ms();
    for i in 0..7 {
        let tx = db.transaction_with_behavior(Immediate).unwrap();
        let id = format!("req{i}");
        tx.execute("INSERT INTO approval_requests(approval_id,run_id,lease_epoch,action_digest,scope_digest,deadline)
          VALUES(?,'child',1,'d','s',?)",params![id,now+1000]).unwrap();
        assert_eq!(
            progress::approval(&tx, &id, if i == 0 { now - 600001 } else { now }).unwrap(),
            i == 6
        );
        tx.commit().unwrap();
    }
    assert!(db.prepare("SELECT 1 FROM collab_roots WHERE state='held' AND reason_code='approval_storm_throttled'").unwrap().exists([]).unwrap());
    assert!(
        !db.prepare("SELECT 1 FROM approval_requests WHERE status='pending'")
            .unwrap()
            .exists([])
            .unwrap()
    );
}
