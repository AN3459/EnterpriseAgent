use ea_gateway::GatewayState;
use ea_llm::{
    LlmClient, LlmError, LlmMessage, LlmResponse, LlmUsage, Purpose, Run, StreamChunk,
    ToolDefinition,
};
use ea_protocol::{InferenceConfig, ProviderConfig};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{Semaphore, mpsc};
use tokio_util::sync::CancellationToken;

struct Gate {
    permits: Semaphore,
    seen: Mutex<Vec<String>>,
}
#[async_trait::async_trait]
impl LlmClient for Gate {
    async fn complete_streaming(
        &self,
        cfg: &ProviderConfig,
        _: &[LlmMessage],
        _: &[ToolDefinition],
        _: mpsc::UnboundedSender<StreamChunk>,
        _: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        self.seen.lock().unwrap().push(cfg.model.clone());
        match cfg.model.as_str() {
            "disconnect" => return Err(LlmError::Transport("EOF".into())),
            "panic" => panic!("simulated stream panic"),
            _ => self.permits.acquire().await.unwrap().forget(),
        }
        Ok(LlmResponse {
            content: "done".into(),
            tool_calls: vec![],
            reasoning_content: None,
            usage: LlmUsage {
                prompt_tokens: 10,
                completion_tokens: 1,
                cached_tokens: 0,
            },
        })
    }
}
struct Fixture {
    _dir: tempfile::TempDir,
    state: Arc<GatewayState>,
    gate: Arc<Gate>,
}
impl Fixture {
    fn new(n: u32, pending: u32) -> Self {
        let gate = Arc::new(Gate {
            permits: Semaphore::new(0),
            seen: Mutex::default(),
        });
        let dir = tempfile::tempdir().unwrap();
        let state =
            GatewayState::initialize_with_llm(dir.path().into(), None, gate.clone()).unwrap();
        state.inference_scheduler.configure(InferenceConfig {
            max_in_flight: n,
            max_pending: pending,
            ..Default::default()
        });
        Self {
            _dir: dir,
            state,
            gate,
        }
    }
    fn submit(
        &self,
        run: Run,
        name: &str,
    ) -> tokio::task::JoinHandle<Result<LlmResponse, LlmError>> {
        let llm = self.state.llm.clone();
        let mut cfg = ProviderConfig::mock_default();
        cfg.model = name.into();
        let purpose = run.context.purpose;
        tokio::spawn(run.scope(async move {
            llm.metered(
                purpose,
                &cfg,
                &[LlmMessage::user("hello")],
                &[],
                mpsc::unbounded_channel().0,
                CancellationToken::new(),
            )
            .await
        }))
    }
    async fn wait(&self, running: u32, pending: usize) {
        tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                let s = self.state.inference_scheduler.snapshot();
                if (s.running, s.pending) == (running, pending) {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn shared_pool_across_aliases_and_sources() {
    use Purpose::*;
    for n in [1, 2, 4] {
        let f = Fixture::new(n, 16);
        let mut jobs = vec![];
        for (i, p) in [
            Delegation,
            Delegation,
            Subagent,
            Group,
            SideQuestion,
            Compression,
            Routine,
            Dream,
        ]
        .into_iter()
        .enumerate()
        {
            jobs.push(f.submit(Run::new(p), &format!("alias-{i}")));
        }
        f.wait(n, 8 - n as usize).await;
        assert_eq!(f.gate.seen.lock().unwrap().len(), n as usize);
        assert!(
            f.state
                .inference_scheduler
                .snapshot()
                .background_wait
                .is_some()
        );
        f.gate.permits.add_permits(8);
        for job in jobs {
            job.await.unwrap().unwrap();
        }
        f.wait(0, 0).await;
        assert_eq!(f.gate.seen.lock().unwrap().last().unwrap(), "alias-7");
    }
}
#[tokio::test]
async fn queue_full_cancel_timeout_drop_disconnect_and_panic_recover() {
    let f = Fixture::new(1, 1);
    let root = Run::new(Purpose::Main);
    let active = f.submit(root.clone(), "active");
    f.wait(1, 0).await;
    let child = root.enter(|| Run::child(Purpose::Subagent));
    let pending = f.submit(child, "pending");
    f.wait(1, 1).await;
    assert!(matches!(
        f.submit(Run::new(Purpose::Group), "overflow")
            .await
            .unwrap(),
        Err(LlmError::QueueFull)
    ));
    root.cancel();
    for job in [active, pending] {
        assert!(matches!(job.await.unwrap(), Err(LlmError::Cancelled)));
    }
    f.wait(0, 0).await;
    let active = f.submit(Run::new(Purpose::Main), "drop");
    f.wait(1, 0).await;
    let mut timed = Run::new(Purpose::Main);
    timed.context.deadline = Some(Instant::now() + Duration::from_millis(20));
    assert!(matches!(
        f.submit(timed, "timeout").await.unwrap(),
        Err(LlmError::Budget("deadline"))
    ));
    active.abort();
    assert!(active.await.unwrap_err().is_cancelled());
    assert!(matches!(
        f.submit(Run::new(Purpose::Main), "disconnect")
            .await
            .unwrap(),
        Err(LlmError::Transport(_))
    ));
    assert!(
        f.submit(Run::new(Purpose::Main), "panic")
            .await
            .unwrap_err()
            .is_panic()
    );
    f.wait(0, 0).await;
    f.gate.permits.add_permits(1);
    f.submit(Run::new(Purpose::Main), "recovered")
        .await
        .unwrap()
        .unwrap();
}
#[tokio::test]
async fn short_burst_yields_to_waiting_work_and_routine() {
    let f = Fixture::new(1, 16);
    let mut jobs = vec![f.submit(Run::new(Purpose::Main), "first")];
    f.wait(1, 0).await;
    for (i, p) in [Purpose::Compression, Purpose::Routine]
        .into_iter()
        .chain([Purpose::Main; 9])
        .enumerate()
    {
        jobs.push(f.submit(Run::new(p), &format!("job-{i}")));
        f.wait(1, i + 1).await;
    }
    f.gate.permits.add_permits(jobs.len());
    for job in jobs {
        job.await.unwrap().unwrap();
    }
    let seen = f.gate.seen.lock().unwrap();
    assert_eq!(seen[3], "job-0");
    assert_eq!(seen[7], "job-1");
}

#[tokio::test(start_paused = true)]
async fn aging_and_background_backlog_use_monotonic_time() {
    let f = Fixture::new(1, 8);
    let mut jobs = vec![f.submit(Run::new(Purpose::Main), "hold")];
    f.wait(1, 0).await;
    for (i, p) in [Purpose::Routine, Purpose::Dream].into_iter().enumerate() {
        jobs.push(f.submit(Run::new(p), &format!("aged-{i}")));
        f.wait(1, i + 1).await;
    }
    tokio::time::advance(Duration::from_secs(91)).await;
    assert!(
        f.state
            .inference_scheduler
            .snapshot()
            .background_wait
            .unwrap()
            >= Duration::from_secs(90)
    );
    jobs.push(f.submit(Run::new(Purpose::Compression), "fresh"));
    f.wait(1, 3).await;
    f.gate.permits.add_permits(4);
    for job in jobs {
        job.await.unwrap().unwrap();
    }
    assert_eq!(
        *f.gate.seen.lock().unwrap(),
        ["hold", "aged-0", "fresh", "aged-1"]
    );
}

#[tokio::test]
async fn root_budget_survives_child_calls_and_releases_unused_tokens() {
    let f = Fixture::new(1, 8);
    let root = Run::new(Purpose::Main);
    f.gate.permits.add_permits(65);
    f.submit(root.clone(), "parent").await.unwrap().unwrap();
    let child = root.enter(|| Run::child(Purpose::Subagent));
    f.submit(child, "child").await.unwrap().unwrap();
    let extra = root.enter(|| Run::child(Purpose::Subagent));
    assert!(matches!(
        f.submit(extra, "extra").await.unwrap(),
        Err(LlmError::Budget("children"))
    ));
    for _ in 2..64 {
        f.submit(root.clone(), "parent").await.unwrap().unwrap();
    }
    assert!(matches!(
        f.submit(root, "limit").await.unwrap(),
        Err(LlmError::Budget("calls"))
    ));
    assert_eq!(f.gate.seen.lock().unwrap().len(), 64);
}

#[tokio::test]
async fn department_then_user_round_robin_preserves_fifo() {
    let f = Fixture::new(1, 8);
    let mut jobs = vec![f.submit(Run::new(Purpose::Main), "hold")];
    f.wait(1, 0).await;
    for (i, (department, user)) in [("A", "a"), ("A", "a"), ("A", "b"), ("B", "c"), ("B", "c")]
        .into_iter()
        .enumerate()
    {
        let mut run = Run::new(Purpose::Delegation);
        run.context.principal_id = Some(user.into());
        run.context.department_id = Some(department.into());
        jobs.push(f.submit(run, &i.to_string()));
        f.wait(1, i + 1).await;
    }
    f.gate.permits.add_permits(jobs.len());
    for job in jobs {
        job.await.unwrap().unwrap();
    }
    assert_eq!(
        *f.gate.seen.lock().unwrap(),
        ["hold", "0", "3", "2", "4", "1"]
    );
}
