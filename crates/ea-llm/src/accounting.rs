//! Only leaf calls enter the ledger. A task can outlive its initial turn (Bot callbacks).
use crate::{LlmError, LlmMessage, LlmResponse};
use ea_protocol::{StepUsage, TurnUsage, now_ms};
use std::{
    collections::HashSet,
    future::Future,
    sync::{Arc, Mutex},
    time::Instant,
};
use tracing::Instrument;
use uuid::Uuid;

pub const CALLS_PER_SEGMENT: u32 = 64;
pub const TOKENS_PER_SEGMENT: u64 = 65_536;
const SUMMARY_CALLS: u32 = 8;
const SUMMARY_TOKENS: u64 = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Main,
    SideQuestion,
    Compression,
    Subagent,
    DuplicateCheck,
    GroupSummary,
    Dream,
    Routine,
    Callback,
    Delegation,
    Group,
    Background,
}

#[derive(Debug, Clone)]
pub struct InferenceContext {
    pub root_run_id: Uuid,
    pub run_id: Uuid,
    pub session_id: Option<String>,
    pub turn_id: Option<String>,
    pub call_id: Uuid,
    pub purpose: Purpose,
    pub principal_id: Option<String>,
    pub department_id: Option<String>,
    pub agent_id: Option<String>,
    pub pool_id: &'static str,
    pub deadline: Option<Instant>,
}

#[derive(Default)]
struct Ledger {
    seen: HashSet<Uuid>,
    usage: TurnUsage,
    evidence: ea_protocol::RunEvidence,
}

impl Ledger {
    fn record(&mut self, id: Uuid, step: Option<StepUsage>, cached: bool, primary: bool) {
        if !self.seen.insert(id) {
            return;
        }
        let u = &mut self.usage;
        u.calls += 1;
        if let Some(s) = &step {
            u.prompt_tokens = u.prompt_tokens.saturating_add(s.prompt_tokens);
            u.cached_tokens = u.cached_tokens.saturating_add(s.cached_tokens);
            u.completion_tokens = u.completion_tokens.saturating_add(s.completion_tokens);
        } else {
            u.missing_usage_calls += 1;
        }
        if !cached {
            u.missing_cache_calls += 1;
        }
        if primary {
            u.last_step = step;
        }
    }
}

#[derive(Default)]
struct Budget {
    segment:u32,
    segment_limit:u32,
    previous_calls:u32,
    previous_generated:u64,
    calls: u32,
    generated: u64,
    compression: u64,
    summary_calls: u32,
    unresolved: u64,
    retries: u32,
    children: HashSet<Uuid>,
}
/// One physical provider attempt. A retry never reuses a previous reservation.
#[derive(Debug, Clone, Copy)]
pub struct ModelAttempt {
    pub call_id: Uuid,
    pub attempt_no: u32,
    pub purpose: Purpose,
    pub limit: u64,
    pub pool_wait_ms: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MeterUsage {
    pub generated: u64,
    pub reasoning: u64,
    pub prompt: u64,
    pub cached: u64,
}

/// Implemented by the host. A permit cannot outlive the owning run and epoch.
pub trait EffectGuard: Send + Sync {
    fn prepare(
        &self,
        tool: &str,
        args: &serde_json::Value,
        call: &str,
    ) -> Result<Option<Arc<dyn EffectPermit>>, String>;
}
pub trait EffectPermit: Send + Sync {
    fn begin(&self, approval: Option<&str>) -> Result<(), String>;
    fn finish(&self, confirmed: bool, receipt: &str);
}

pub trait CollabMeter: Send + Sync {
    fn reserve(&self, attempt: ModelAttempt) -> Result<(), LlmError>;
    fn send(&self, attempt: ModelAttempt) -> Result<(), LlmError>;
    fn finish(&self, attempt: ModelAttempt, usage: Option<MeterUsage>);
}

struct Pending {
    meter: Arc<dyn CollabMeter>,
    attempt: ModelAttempt,
    active: bool,
}

impl Pending {
    fn send(&mut self, retry: bool) -> Result<(), LlmError> {
        if retry {
            self.finish(None);
            self.attempt.attempt_no += 1;
            self.attempt.pool_wait_ms = 0;
            self.meter.reserve(self.attempt)?;
            self.active = true;
        }
        self.meter.send(self.attempt)
    }
    fn finish(&mut self, usage: Option<MeterUsage>) {
        if self.active {
            self.active = false;
            self.meter.finish(self.attempt, usage);
        }
    }
}

pub(crate) struct Reservation {
    run: Run,
    amount: u64,
    observation: Option<Arc<Mutex<Observation>>>,
    simulated: Option<u64>,
}

impl Reservation {
    pub fn reserve_attempt(&mut self, provider_sends: bool) -> Result<(), LlmError> {
        let Some(meter) = self.run.meter.clone() else {
            return Ok(());
        };
        let cell = self
            .observation
            .as_ref()
            .ok_or(LlmError::Budget("missing_meter_context"))?;
        let mut o = cell.lock().unwrap();
        let attempt = ModelAttempt {
            call_id: self.run.context.call_id,
            attempt_no: 1,
            purpose: self.run.context.purpose,
            limit: self.amount,
            pool_wait_ms: o.queue_ms,
        };
        meter.reserve(attempt)?;
        o.pending = Some(Pending {
            meter,
            attempt,
            active: true,
        });
        if !provider_sends {
            o.pending.as_mut().unwrap().send(false)?;
        }
        Ok(())
    }

    pub fn complete(&mut self, response: &LlmResponse) {
        if let Some(cell) = &self.observation {
            let mut o = cell.lock().unwrap();
            let generated = if o.attempts == 0 {
                Some(response.usage.completion_tokens)
            } else {
                o.actual
            };
            let usage = generated.map(|generated| MeterUsage {
                generated,
                reasoning: o
                    .reasoning_tokens
                    .unwrap_or_else(|| {
                        response
                            .reasoning_content
                            .as_deref()
                            .map_or(0, |s| s.len().div_ceil(4) as u64)
                    })
                    .min(generated),
                prompt: response.usage.prompt_tokens.max(o.prompt),
                cached: response.usage.cached_tokens,
            });
            if let Some(mut pending) = o.pending.take() {
                drop(o);
                pending.finish(usage);
            }
        }
        self.simulated = Some(response.usage.completion_tokens);
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut obs = self
            .observation
            .as_ref()
            .map(|o| o.lock().unwrap_or_else(|e| e.into_inner()));
        let pending_attempt = obs.as_mut().and_then(|o| o.pending.take());
        let sent = obs.as_ref().map_or(0, |o| o.attempts);
        let measured = obs.as_ref().and_then(|o| o.actual);
        let bytes = obs.as_ref().map_or(0, |o| o.bytes);
        drop(obs);
        if let Some(mut pending) = pending_attempt {
            pending.finish(None);
        }
        let unreported = sent > 0 && measured.is_none();
        let charge = if sent == 0 {
            self.simulated.unwrap_or(0)
        } else {
            measured.unwrap_or_else(|| {
                if bytes == 0 {
                    self.amount
                } else {
                    bytes.min(self.amount)
                }
            })
        };
        let pending = if unreported {
            self.amount.saturating_sub(charge)
        } else {
            0
        };
        // A later response cannot settle the cost of earlier transport attempts.
        let pending = pending.saturating_add(
            self.amount.saturating_mul(u64::from(sent.saturating_sub(1))),
        );
        let mut b = self
            .run
            .root
            .budget
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        b.unresolved = b.unresolved.saturating_add(pending);
        let refund_call = sent == 0 && self.simulated.is_none();
        if self.run.context.purpose == Purpose::Compression {
            b.compression = b
                .compression
                .saturating_sub(self.amount)
                .saturating_add(charge);
            if refund_call {
                b.summary_calls = b.summary_calls.saturating_sub(1);
            }
        } else {
            b.generated = b
                .generated
                .saturating_sub(self.amount)
                .saturating_add(charge);
            if refund_call {
                b.calls = b.calls.saturating_sub(1);
            }
        }
        tracing::info!(call_id=%self.run.context.call_id, sent, reserved=self.amount, charge, pending,
            unreported, refund_call, "generation reservation closed");
    }
}

struct Root {
    budget: Mutex<Budget>,
    cancel: tokio_util::sync::CancellationToken,
    id: Uuid,
    start: Instant,
    ledger: Mutex<Ledger>,
}

impl Drop for Root {
    fn drop(&mut self) {
        let _span = tracing::info_span!("inference.task", root_run_id=%self.id).entered();
        let u = &self.ledger.lock().unwrap().usage;
        tracing::info!(root_run_id=%self.id, elapsed_ms=self.start.elapsed().as_millis() as u64,
            usage=?u, "inference task settled");
    }
}

#[derive(Clone)]
pub struct Run {
    pub meter: Option<Arc<dyn CollabMeter>>,
    pub effects: Option<Arc<dyn EffectGuard>>,
    /// Headless webhooks yield between calls to interactive employees.
    pub headless: bool,
    /// Host-issued workflow ID, deterministic step key and input digest.
    pub heavy_test_runner_semaphore: Option<Arc<tokio::sync::Semaphore>>,
    pub workflow_step: Option<(String,String,String)>,
    recovery_revision:Option<u64>,
    root: Arc<Root>,
    resume: Arc<std::sync::atomic::AtomicBool>,
    depth: u32,
    pub(crate) compression_source: Option<Purpose>,
    local: Arc<Mutex<Ledger>>,
    pub context: InferenceContext,
}

tokio::task_local! {
    static RUN: Run;
    static CALL: Arc<Mutex<Observation>>;
}

impl Run {
    pub fn recovering(id:Uuid,revision:u64,remaining:std::time::Duration)->Self{
        let mut run=Self::new(Purpose::Main);
        run.context.root_run_id=id;
        run.context.run_id=id;
        run.context.deadline=Some(Instant::now()+remaining.min(std::time::Duration::from_secs(3600)));
        Arc::get_mut(&mut run.root).unwrap().id=id;
        run.recovery_revision=Some(revision);
        run
    }
    pub fn recovery_revision(&self)->Option<u64>{self.recovery_revision}
    pub fn restore_usage(&self,usage:&ea_protocol::BudgetSnapshot)->bool{
        let mut b=self.root.budget.lock().unwrap();
        let cap = b.segment_limit.min(usage.segment_limit);
        let prior = usage.segment.saturating_sub(1);
        if self.recovery_revision.is_none() || b.generated != 0 || b.calls != 0
            || !(1..=cap).contains(&usage.segment)
            || usage.previous_calls > CALLS_PER_SEGMENT * prior
            || usage.previous_generated > TOKENS_PER_SEGMENT * u64::from(prior)
            || usage.calls.checked_sub(usage.previous_calls).is_none_or(|calls| calls >= CALLS_PER_SEGMENT)
            || usage.generated.checked_sub(usage.previous_generated).is_none_or(|tokens| tokens >= TOKENS_PER_SEGMENT)
            || usage.summary_calls > SUMMARY_CALLS || usage.compression > 1024 * u64::from(usage.summary_calls)
        {
            return false;
        }
        b.segment = prior;
        b.previous_calls = usage.previous_calls;
        b.previous_generated = usage.previous_generated;
        b.summary_calls = usage.summary_calls;
        b.compression = usage.compression;
        b.calls=usage.calls;
        b.generated=usage.generated;
        b.unresolved=usage.unresolved;
        b.segment_limit=b.segment_limit.min(usage.segment_limit);
        // No retry allowance is minted by a restart.
        b.retries=8;
        true
    }
    pub fn snapshot(&self)->ea_protocol::BudgetSnapshot{
        let b=self.root.budget.lock().unwrap();
        ea_protocol::BudgetSnapshot{
            previous_calls: b.previous_calls, previous_generated: b.previous_generated,
            summary_calls: b.summary_calls, segment:b.segment+1,segment_limit:b.segment_limit.max(1),calls:b.calls,generated:b.generated,unresolved:b.unresolved,compression:b.compression}
    }
    pub fn configure_segments(&self,limit:u32){
        let mut b=self.root.budget.lock().unwrap();
        if self.depth==0 && b.segment_limit==0 {
            b.segment_limit=limit.clamp(1,4);
        }
    }
    pub fn summary_available(&self) -> bool {
        let b = self.root.budget.lock().unwrap();
        b.summary_calls < SUMMARY_CALLS && b.compression < SUMMARY_TOKENS
    }

    pub fn nearing_limit(&self) -> bool {
        let b = self.root.budget.lock().unwrap();
        b.generated.saturating_sub(b.previous_generated) >= (TOKENS_PER_SEGMENT * 4).div_ceil(5)
            || b.calls.saturating_sub(b.previous_calls) >= (CALLS_PER_SEGMENT * 4).div_ceil(5)
    }
    pub fn advance_segment(&self,limit:u32)->bool{
        let mut b=self.root.budget.lock().unwrap();
        if self.depth!=0 || self.cancellation().is_cancelled() || b.segment+1>=b.segment_limit.min(limit) {return false}
        b.segment+=1;
        b.previous_calls=b.calls;
        b.previous_generated=b.generated;
        true
    }

    pub fn new(purpose: Purpose) -> Self {
        let id = Uuid::new_v4();
        Self {
            meter: None,
            effects: None,
            headless: false,
            heavy_test_runner_semaphore: None,
            workflow_step: None,
            recovery_revision:None,
            depth: 0,
            compression_source: None,
            resume: Arc::default(),
            root: Arc::new(Root {
                budget: Mutex::default(),
                cancel: Default::default(),
                id,
                start: Instant::now(),
                ledger: Mutex::default(),
            }),
            local: Arc::default(),
            context: InferenceContext {
                root_run_id: id,
                run_id: id,
                session_id: None,
                turn_id: None,
                call_id: Uuid::nil(),
                purpose,
                principal_id: None,
                department_id: None,
                agent_id: None,
                pool_id: "default",
                deadline: None,
            },
        }
    }

    pub fn current() -> Option<Self> {
        RUN.try_with(Clone::clone).ok()
    }

    pub fn child(purpose: Purpose) -> Self {
        let Some(mut run) = Self::current() else {
            return Self::new(purpose);
        };
        run.recovery_revision=None;
        run.workflow_step=None;
        run.local = Arc::default();
        run.resume = Arc::default();
        if matches!(purpose, Purpose::Subagent | Purpose::Delegation) {
            run.depth += 1;
        }
        run.context.run_id = Uuid::new_v4();
        run.context.purpose = purpose;
        run
    }

    pub fn enter<T>(&self, f: impl FnOnce() -> T) -> T {
        RUN.sync_scope(self.clone(), f)
    }

    pub fn scope<F: Future>(&self, future: F) -> impl Future<Output = F::Output> + use<F> {
        RUN.scope(self.clone(), future)
    }

    pub fn resume_after_approval(&self) {
        self.resume
            .store(true, std::sync::atomic::Ordering::Release);
    }
    pub(crate) fn resume_pending(&self)->bool{self.resume.load(std::sync::atomic::Ordering::Acquire)}
    pub(crate) fn take_resume(&self) -> bool {
        self.resume.swap(false, std::sync::atomic::Ordering::AcqRel)
    }
    pub fn cancellation(&self) -> tokio_util::sync::CancellationToken {
        self.root.cancel.clone()
    }
    pub fn cancel(&self) {
        self.root.cancel.cancel();
    }
    pub(crate) fn deadline(&self) -> Instant {
        let end = self.root.start + std::time::Duration::from_secs(3600);
        self.context.deadline.map_or(end, |d| d.min(end))
    }
    pub(crate) fn reserve(
        &self,
        tokens: &mut u32,
        max_children: u32,
    ) -> Result<Reservation, LlmError> {
        let observation = CALL.try_with(Arc::clone).ok();
        let mut b = self.root.budget.lock().unwrap();
        if self.depth > 4 {
            return Err(LlmError::Budget("depth"));
        }
        if matches!(
            self.context.purpose,
            Purpose::Subagent | Purpose::Delegation
        ) && !b.children.contains(&self.context.run_id)
        {
            if b.children.len() >= max_children as usize {
                return Err(LlmError::Budget("children"));
            }
            b.children.insert(self.context.run_id);
        }
        let summary = self.context.purpose == Purpose::Compression;
        if b.unresolved >= 262144 {
            return Err(LlmError::Budget("unresolved_usage"));
        }
        let (calls, cap, remaining) = if summary {
            (
                b.summary_calls,
                SUMMARY_CALLS,
                SUMMARY_TOKENS.saturating_sub(b.compression).min(1024),
            )
        } else {
            (b.calls.saturating_sub(b.previous_calls), CALLS_PER_SEGMENT,
                TOKENS_PER_SEGMENT.saturating_sub(b.generated.saturating_sub(b.previous_generated))
                  .min((TOKENS_PER_SEGMENT*u64::from(b.segment_limit.max(1))).saturating_sub(b.generated)))
        };
        if calls >= cap {
            return Err(LlmError::Budget("calls"));
        }
        *tokens = (*tokens).min(remaining as u32);
        if *tokens == 0 {
            return Err(LlmError::Budget("generation"));
        }
        let amount = u64::from(*tokens);
        if summary {
            b.compression += amount;
            b.summary_calls += 1;
        } else {
            b.generated += amount;
            b.calls += 1;
        }
        Ok(Reservation {
            run: self.clone(),
            amount,
            observation,
            simulated: None,
        })
    }
    pub fn begin_evidence(&self, turn_id: &str, baseline: Option<String>) {
        self.local.lock().unwrap().evidence = ea_protocol::RunEvidence {
            turn_id: Some(turn_id.to_owned()),
            baseline_checkpoint: baseline,
            ..Default::default()
        };
    }

    pub fn record_tool_time(&self, duration: std::time::Duration) {
        self.local.lock().unwrap().evidence.tool_io_ms += duration.as_millis() as u64;
    }
    pub fn record_tool(&self, evidence: ea_protocol::ToolEvidence) {
        self.local.lock().unwrap().evidence.tools.push(evidence);
    }

    pub fn mark_truncated(&self) {
        self.local.lock().unwrap().evidence.truncated = true;
    }

    pub fn record_checkpoint(&self, id: &str) {
        self.local.lock().unwrap().evidence.result_checkpoint = Some(id.to_owned());
    }

    pub fn evidence(&self) -> ea_protocol::RunEvidence {
        let ledger = self.local.lock().unwrap();
        ea_protocol::RunEvidence {
            usage: ledger.usage.clone(),
            ..ledger.evidence.clone()
        }
    }

    pub fn usage(&self) -> TurnUsage {
        self.local.lock().unwrap().usage.clone()
    }
    pub fn total(&self) -> TurnUsage {
        self.root.ledger.lock().unwrap().usage.clone()
    }

    pub fn stage(&self, stage: &'static str, elapsed_ms: u64, status: &'static str) {
        let _span = tracing::info_span!("inference.stage", stage, status).entered();
        tracing::info!(root_run_id=%self.root.id, run_id=%self.context.run_id,
            stage, elapsed_ms, status, end_ms=now_ms(), "inference stage");
    }
}

#[derive(Default)]
pub(crate) struct Observation {
    pending: Option<Pending>,
    reasoning_tokens: Option<u64>,
    queue_ms: u64,
    attempts: u32,
    sent: Option<i64>,
    reasoning: Option<i64>,
    text: Option<i64>,
    tool: Option<i64>,
    reported: bool,
    actual: Option<u64>,
    bytes: u64,
    prompt: u64,
    cached: bool,
}

pub(crate) fn queued(wait: std::time::Duration) {
    let _ = CALL.try_with(|c| c.lock().unwrap().queue_ms = wait.as_millis() as u64);
}
pub(crate) fn sent() -> Result<(), LlmError> {
    CALL.try_with(|cell| {
        let mut obs = cell.lock().unwrap();
        if obs.attempts>0{
            RUN.with(|run|{
                let mut b=run.root.budget.lock().unwrap();
                if b.retries>=8{return Err(LlmError::Budget("retries"))}
                b.retries+=1;
                Ok(())
            })?;
        }
        let retry=obs.attempts>0;
        if let Some(p)=obs.pending.as_mut(){p.send(retry)?;}
        if retry {
            obs.reasoning_tokens=None;
            obs.actual=None;
            obs.prompt=0;
            obs.reported=false;
            obs.cached=false;
            obs.bytes=0;
        }
        obs.attempts += 1;
        let at = now_ms();
        obs.sent.get_or_insert(at);
        RUN.with(|run| tracing::info!(call_id=%run.context.call_id, attempt=obs.attempts, sent_ms=at, "inference HTTP send"));
        Ok(())
    }).unwrap_or(Ok(()))
}

pub(crate) fn reported(usage: &serde_json::Value) {
    let _ = CALL.try_with(|cell| {
        let mut obs = cell.lock().unwrap();
        if let Some(actual) = usage["completion_tokens"].as_u64() {
            obs.actual = Some(actual.max(obs.actual.unwrap_or(0)));
        }
        if let Some(n) = usage["completion_tokens_details"]["reasoning_tokens"]
            .as_u64()
            .or_else(|| usage["reasoning_tokens"].as_u64())
        {
            obs.reasoning_tokens = Some(n.max(obs.reasoning_tokens.unwrap_or(0)));
        }
        obs.prompt = obs.prompt.max(usage["prompt_tokens"].as_u64().unwrap_or(0));
        obs.reported |= usage["prompt_tokens"].is_u64() && usage["completion_tokens"].is_u64();
        obs.cached |= usage["prompt_cache_hit_tokens"].is_u64()
            || usage["prompt_tokens_details"]["cached_tokens"].is_u64();
    });
}

pub(crate) enum Fragment {
    Reasoning,
    Text,
    Tool,
}
pub(crate) fn fragment(kind: Fragment, bytes: usize) {
    let _ = CALL.try_with(|cell| {
        let mut obs = cell.lock().unwrap();
        obs.bytes = obs.bytes.saturating_add(bytes as u64);
        match kind {
            Fragment::Reasoning => &mut obs.reasoning,
            Fragment::Text => &mut obs.text,
            Fragment::Tool => &mut obs.tool,
        }
        .get_or_insert_with(now_ms);
    });
}

struct Guard {
    run: Run,
    start: Instant,
    images: usize,
    primary: bool,
    observation: Arc<Mutex<Observation>>,
    finished: bool,
}

impl Guard {
    fn finish(&mut self, obs: &Observation, status: &'static str, response: Option<&LlmResponse>) {
        self.finished = true;
        let c = &self.run.context;
        let known = obs.attempts == 0 || obs.reported;
        let step = response.filter(|_| known).map(|r| StepUsage {
            prompt_tokens: r.usage.prompt_tokens,
            completion_tokens: r.usage.completion_tokens,
            cached_tokens: r.usage.cached_tokens.min(r.usage.prompt_tokens),
        });
        let step = if obs.reported {
            Some(StepUsage {
                prompt_tokens: obs.prompt,
                completion_tokens: obs.actual.unwrap_or(0),
                cached_tokens: step.map_or(0, |v| v.cached_tokens),
            })
        } else {
            step
        };
        let cached = step.is_some() && (obs.attempts == 0 || obs.cached);
        {
            let mut local = self.run.local.lock().unwrap();
            let e = &mut local.evidence;
            e.pool_wait_ms += obs.queue_ms;
            e.llm_decode_ms +=
                (self.start.elapsed().as_millis() as u64).saturating_sub(obs.queue_ms);
            e.reasoning_tokens += obs
                .reasoning_tokens
                .unwrap_or_else(|| {
                    response
                        .and_then(|r| r.reasoning_content.as_ref())
                        .map_or(0, |s| s.len().div_ceil(4) as u64)
                })
                .min(step.as_ref().map_or(0, |s| s.completion_tokens));
        }
        for ledger in [&self.run.root.ledger, self.run.local.as_ref()] {
            ledger
                .lock()
                .unwrap()
                .record(c.call_id, step.clone(), cached, self.primary);
        }
        let source = if step.is_none() {
            "missing"
        } else if obs.attempts == 0 {
            "simulated"
        } else {
            "reported"
        };
        tracing::info!(context=?c, status, source, cached, usage=?step, images=self.images,
            model_queue_ms=obs.queue_ms, attempts=obs.attempts, retries=obs.attempts.saturating_sub(1),
            sent_ms=?obs.sent, first_reasoning_ms=?obs.reasoning, first_text_ms=?obs.text,
            first_tool_ms=?obs.tool, end_ms=now_ms(), elapsed_ms=self.start.elapsed().as_millis() as u64,
            "inference call");
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if !self.finished {
            let obs = self.observation.clone();
            self.finish(&obs.lock().unwrap(), "dropped", None);
        }
    }
}

pub async fn measure(
    purpose: Purpose,
    messages: &[LlmMessage],
    future: impl Future<Output = Result<LlmResponse, LlmError>>,
) -> Result<LlmResponse, LlmError> {
    let mut run = Run::current().unwrap_or_else(|| Run::new(Purpose::Background));
    let primary = purpose == Purpose::Main;
    if purpose == Purpose::Compression {
        run.compression_source = Some(run.context.purpose);
    }
    if !primary {
        run.context.purpose = purpose;
    }
    run.context.call_id = Uuid::new_v4();
    let images = messages
        .iter()
        .map(|m| match m {
            LlmMessage::User { images, .. } => images.len(),
            _ => 0,
        })
        .sum();
    let observation = Arc::new(Mutex::new(Observation::default()));
    let mut guard = Guard {
        run: run.clone(),
        start: Instant::now(),
        images,
        primary,
        finished: false,
        observation: observation.clone(),
    };
    let span = tracing::info_span!("inference.call", purpose=?run.context.purpose,
        root_run_id=%run.context.root_run_id, run_id=%run.context.run_id, call_id=%run.context.call_id);
    let result = run
        .scope(CALL.scope(observation.clone(), future))
        .instrument(span.clone())
        .await;
    let _entered = span.enter();
    let status = match &result {
        Ok(_) => "completed",
        Err(LlmError::Cancelled) => "cancelled",
        Err(_) => "failed",
    };
    guard.finish(&observation.lock().unwrap(), status, result.as_ref().ok());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn inference_accounting_dropped_future_and_callback() {
        let root = Run::new(Purpose::Main);
        let callback = root.enter(|| Run::child(Purpose::Callback));
        let dropped = callback.scope(measure(Purpose::Main, &[], std::future::pending()));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(5), dropped)
                .await
                .is_err()
        );
        assert_eq!(root.total().calls, 1);
        assert_eq!(root.total().missing_usage_calls, 1);
        assert_eq!(root.usage().calls, 0);
    }

    #[test]
    fn inference_accounting_deduplicates_leaf_ids() {
        let mut ledger = Ledger::default();
        let id = Uuid::new_v4();
        for _ in 0..2 {
            ledger.record(id, None, false, true);
        }
        assert_eq!(ledger.usage.calls, 1);
        assert_eq!(ledger.usage.missing_usage_calls, 1);
    }
}

#[cfg(test)]
mod reservation_tests {
    use super::*;
    #[test]
    fn restart_preserves_segment_offsets_and_summary_budget() {
        let snapshot = ea_protocol::BudgetSnapshot {
            segment: 2, segment_limit: 3, calls: 66, previous_calls: 32,
            previous_generated: 54000, generated: 71000, unresolved: 6,
            summary_calls: 8, compression: 1000,
        };
        let run = Run::recovering(Uuid::new_v4(), 42, std::time::Duration::from_secs(1));
        run.configure_segments(3);
        let mut bad = snapshot.clone();
        bad.previous_calls = 0;
        assert!(!run.restore_usage(&bad));
        assert!(run.restore_usage(&snapshot));
        assert_eq!(run.snapshot(), snapshot);
        assert!(!run.nearing_limit());
        assert!(!run.summary_available());
        let mut summary = run.clone();
        summary.context.purpose = Purpose::Compression;
        assert!(summary.reserve(&mut 1, 4).is_err());
        let mut tokens = 65536;
        let _hold = run.reserve(&mut tokens, 4).unwrap();
        assert_eq!(tokens, 65536 - 17000);
    }

    #[test]
    fn generation_boundary_drop_and_compression_are_independent() {
        let r = Run::new(Purpose::Main);
        let mut n = 65535;
        let mut first = r.reserve(&mut n, 4).unwrap();
        let mut last = 4096;
        let final_token = r.reserve(&mut last, 4).unwrap();
        assert_eq!(last, 1);
        assert!(matches!(
            r.reserve(&mut 1, 4),
            Err(LlmError::Budget("generation"))
        ));
        let mut summary = r.clone();
        summary.context.purpose = Purpose::Compression;
        let mut cap = 4096;
        let _summary = summary.reserve(&mut cap, 4).unwrap();
        assert_eq!(cap, 1024);
        drop(final_token);
        first.simulated = Some(17);
        drop(first);
        let b = r.root.budget.lock().unwrap();
        assert_eq!((b.generated, b.calls, b.compression), (17, 1, 1024));
    }
    #[tokio::test]
    async fn retried_transport_keeps_unknown_cost_separate() {
        let r = Run::new(Purpose::Main);
        let result = r.scope(measure(Purpose::Main, &[], async {
            let _hold = Run::current().unwrap().reserve(&mut 4096, 4)?;
            sent()?;
            sent()?;
            reported(&serde_json::json!({"prompt_tokens":8,"completion_tokens":12}));
            Err(LlmError::Cancelled)
        })).await;
        assert!(result.is_err());
        let b = r.root.budget.lock().unwrap();
        assert_eq!((b.generated, b.unresolved), (12, 4096));
    }

    #[tokio::test]
    async fn cancellation_with_repeated_usage_settles_once() {
        let r = Run::new(Purpose::Main);
        let result = r
            .scope(measure(Purpose::Main, &[], async {
                let _hold = Run::current().unwrap().reserve(&mut 4096, 4)?;
                sent()?;
                for _ in 0..2 {
                    reported(&serde_json::json!({"prompt_tokens":8,"completion_tokens":12}));
                }
                Err(LlmError::Cancelled)
            }))
            .await;
        assert!(result.is_err());
        assert_eq!(r.total().completion_tokens, 12);
        assert_eq!(r.root.budget.lock().unwrap().generated, 12);
    }
}

#[cfg(test)]
mod collaboration_meter_tests {
    use super::*;

    #[derive(Default)]
    struct Tracker(Mutex<Vec<(ModelAttempt, Option<MeterUsage>)>>);
    impl CollabMeter for Tracker {
        fn reserve(&self, _: ModelAttempt) -> Result<(), LlmError> {
            Ok(())
        }
        fn send(&self, _: ModelAttempt) -> Result<(), LlmError> {
            Ok(())
        }
        fn finish(&self, a: ModelAttempt, u: Option<MeterUsage>) {
            self.0.lock().unwrap().push((a, u));
        }
    }

    #[tokio::test]
    async fn retries_separate_usage_and_do_not_add_streaming_totals() {
        let tracker = Arc::new(Tracker::default());
        let mut run = Run::new(Purpose::Main);
        run.meter = Some(tracker.clone());
        let child = run.enter(|| Run::child(Purpose::Subagent));
        let _ = child
            .scope(measure(Purpose::Compression, &[], async {
                queued(std::time::Duration::from_millis(55));
                let mut hold = Run::current().unwrap().reserve(&mut 256, 4)?;
                hold.reserve_attempt(true)?;
                sent()?;
                sent()?;
                for _ in 0..2 {
                    reported(
                        &serde_json::json!({"completion_tokens":16,"prompt_tokens":25,
                    "completion_tokens_details":{"reasoning_tokens":10}}),
                    );
                }
                let result = LlmResponse {
                    content: "ok".into(),
                    reasoning_content: Some("test".into()),
                    tool_calls: vec![],
                    usage: crate::LlmUsage {
                        prompt_tokens: 25,
                        completion_tokens: 16,
                        cached_tokens: 10,
                    },
                };
                hold.complete(&result);
                Ok(result)
            }))
            .await
            .unwrap();
        let rows = tracker.0.lock().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0.pool_wait_ms, 55);
        assert_eq!(rows[0].0.call_id, rows[1].0.call_id);
        assert_eq!(rows[0].0.purpose, Purpose::Compression);
        assert!(rows[0].1.is_none());
        let u = rows[1].1.unwrap();
        assert_eq!(
            (rows[1].0.attempt_no, u.generated, u.reasoning, u.cached),
            (2, 16, 10, 10)
        );
    }

    #[tokio::test]
    async fn cancelled_and_missing_usage_never_release_sent_attempts() {
        let tracker = Arc::new(Tracker::default());
        let mut run = Run::new(Purpose::Main);
        run.meter = Some(tracker.clone());
        for cancelled in [true, false] {
            let _ = run
                .scope(measure(Purpose::Main, &[], async {
                    let mut hold = Run::current().unwrap().reserve(&mut 256, 4)?;
                    hold.reserve_attempt(true)?;
                    sent()?;
                    if cancelled {
                        return Err(LlmError::Cancelled);
                    }
                    let result = LlmResponse {
                        content: "ok".into(),
                        reasoning_content: None,
                        tool_calls: vec![],
                        usage: Default::default(),
                    };
                    hold.complete(&result);
                    Ok(result)
                }))
                .await;
        }
        let rows = tracker.0.lock().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|(_, u)| u.is_none()));
    }
}
