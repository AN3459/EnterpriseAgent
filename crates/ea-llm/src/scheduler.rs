//! One queue per physical pool. The ticket owns either a waiting slot or a stream.
use crate::{
    LlmClient, LlmError, LlmMessage, LlmResponse, Purpose, Run, StreamChunk, ToolDefinition,
};
use ea_protocol::{InferenceConfig, ProviderConfig};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Notify, mpsc},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

const AGE: Duration = Duration::from_secs(30);
const BURST: u8 = 3;

struct Request {
    id: u64,
    class: u8,
    at: Instant,
    department: Option<String>,
    user: Option<String>,
    department_turn: u64,
    user_turn: u64,
}
struct Pool {
    limits: InferenceConfig,
    waiting: Vec<Request>,
    running: u32,
    heavy: Vec<(u64, String)>,
    serial: u64,
    burst: u8,
}
impl Pool {
    fn next(&self) -> Option<u64> {
        if self.running >= self.limits.max_in_flight {
            return None;
        }
        let now = Instant::now();
        let eligible = |r: &Request| {
            !matches!(r.class, 1 | 3)
                || r.user.as_ref().is_none_or(|user| {
                    self.heavy.iter().filter(|(_, u)| u == user).count()
                        < self.limits.max_heavy_tasks_per_user as usize
                })
        };
        let yield_short = self.burst >= BURST
            && self
                .waiting
                .iter()
                .any(|r| (1..=3).contains(&r.class) && eligible(r));
        self.waiting
            .iter()
            .filter(|r| eligible(r))
            .filter(|r| !(yield_short && r.class == 0))
            .filter(|r| r.class != 4 || !self.limits.background_idle_only || self.running == 0)
            .min_by_key(|r| {
                let age = (now.duration_since(r.at).as_secs() / AGE.as_secs()).min(3) as u8;
                let class = match r.class {
                    1..=3 => r.class.saturating_sub(age).max(1),
                    4 if !self.limits.background_idle_only && age == 3 => 3,
                    c => c,
                };
                (class, r.department_turn, r.user_turn, r.id)
            })
            .map(|r| r.id)
    }
}

pub struct ScheduledLlmClient {
    inner: Arc<dyn LlmClient>,
    pool: Mutex<Pool>,
    changed: Notify,
}
#[derive(Debug)]
pub struct Snapshot {
    pub running: u32,
    pub pending: usize,
    pub background_wait: Option<Duration>,
}

struct Ticket<'a> {
    scheduler: &'a ScheduledLlmClient,
    id: u64,
    active: bool,
    start: Instant,
}
impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        let mut pool = self.scheduler.pool.lock().unwrap();
        if self.active {
            pool.heavy.retain(|(id, _)| *id != self.id);
            pool.running -= 1
        } else {
            pool.waiting.retain(|r| r.id != self.id);
            crate::accounting::queued(self.start.elapsed());
        }
        drop(pool);
        self.scheduler.changed.notify_waiters();
    }
}
impl ScheduledLlmClient {
    pub fn new(inner: Arc<dyn LlmClient>, limits: InferenceConfig) -> Self {
        Self {
            inner,
            pool: Mutex::new(Pool {
                limits,
                waiting: vec![],
                running: 0,
                heavy: vec![],
                serial: 0,
                burst: 0,
            }),
            changed: Notify::new(),
        }
    }
    pub fn configure(&self, limits: InferenceConfig) {
        self.pool.lock().unwrap().limits = limits;
        self.changed.notify_waiters();
    }
    pub fn snapshot(&self) -> Snapshot {
        let p = self.pool.lock().unwrap();
        Snapshot {
            running: p.running,
            pending: p.waiting.len(),
            background_wait: p
                .waiting
                .iter()
                .filter(|r| r.class == 4)
                .map(|r| r.at.elapsed())
                .max(),
        }
    }
    async fn acquire(&self, run: &Run, class: u8) -> Result<Ticket<'_>, LlmError> {
        let start = Instant::now();
        let id = {
            let mut p = self.pool.lock().unwrap();
            if (p.waiting.len() >= p.limits.max_pending as usize
                && (p.running >= p.limits.max_in_flight || !p.waiting.is_empty()))
                || (run.context.purpose == Purpose::DuplicateCheck
                    && (p.running > 0 || !p.waiting.is_empty()))
            {
                return Err(LlmError::QueueFull);
            }
            p.serial += 1;
            let id = p.serial;
            let department = run.context.department_id.clone();
            let user = run.context.principal_id.clone();
            let department_turn = p
                .waiting
                .iter()
                .find(|r| r.department == department)
                .map_or(0, |r| r.department_turn);
            let user_turn = p
                .waiting
                .iter()
                .find(|r| r.department == department && r.user == user)
                .map_or(0, |r| r.user_turn);
            p.waiting.push(Request {
                id,
                class,
                at: start,
                department,
                user,
                department_turn,
                user_turn,
            });
            id
        };
        let mut ticket = Ticket {
            scheduler: self,
            id,
            active: false,
            start,
        };
        let mut alert = class == 4;
        loop {
            let changed = self.changed.notified();
            {
                let mut p = self.pool.lock().unwrap();
                if p.next() == Some(id) {
                    let index = p.waiting.iter().position(|r| r.id == id).unwrap();
                    let selected = p.waiting.remove(index);
                    p.serial += 1;
                    let turn = p.serial;
                    for r in &mut p.waiting {
                        if r.department == selected.department {
                            r.department_turn = turn;
                            if r.user == selected.user {
                                r.user_turn = turn;
                            }
                        }
                    }
                    p.burst = if class == 0 {
                        p.burst.saturating_add(1)
                    } else {
                        0
                    };
                    if matches!(class, 1 | 3)
                        && let Some(user) = selected.user
                    {
                        p.heavy.push((id, user));
                    }
                    p.running += 1;
                    ticket.active = true;
                    crate::accounting::queued(start.elapsed());
                    self.changed.notify_waiters();
                    return Ok(ticket);
                }
            }
            tokio::select! {
                _=changed=>{},
                _=tokio::time::sleep_until(start+AGE*3),if alert=>{
                    alert=false;
                    tracing::warn!(root=%run.context.root_run_id,"background inference overdue, schedule maintenance");
                }
            }
        }
    }
}

pub fn estimate(config: &ProviderConfig, messages: &[LlmMessage], tools: &[ToolDefinition]) -> u64 {
    // Serialize the wire schema without reading attachment files twice.
    let payload = crate::openai_compat::build_chat_completions_payload_with_options(
        config, messages, tools, true, false,
    );
    let bytes = serde_json::to_vec(&payload).expect("JSON payload");
    let images: usize = messages
        .iter()
        .map(|m| match m {
            LlmMessage::User { images, .. } => images.len(),
            _ => 0,
        })
        .sum();
    bytes.len().div_ceil(3) as u64 + images as u64 * 2048 + u64::from(config.max_output_tokens)
}

fn fit<'a>(
    config: &ProviderConfig,
    messages: &'a [LlmMessage],
    tools: &[ToolDefinition],
) -> Result<std::borrow::Cow<'a, [LlmMessage]>, LlmError> {
    if estimate(config, messages, tools) <= config.context_window {
        return Ok(messages.into());
    }
    // All lossy transforms require an archive and must happen before admission.
    Err(LlmError::Budget("context"))
}

fn resolve_limits(config:&ProviderConfig,limits:&InferenceConfig,run:&Run,resume:bool,messages:&[LlmMessage],tools:&[ToolDefinition])->(ProviderConfig,u8){
        let mut provider = config.clone();
        let source = if run.context.purpose == Purpose::Compression {
            run.compression_source.unwrap_or(Purpose::Compression)
        } else {
            run.context.purpose
        };
        let class = match source {
            _ if run.headless => 3,
            Purpose::Main
                if run.context.purpose == Purpose::Main
                    && (resume
                        || tools.is_empty()
                            && messages.len() <= 3
                            && estimate(config, messages, tools)
                                .saturating_sub(config.max_output_tokens.into())
                                < 1024) =>
            {
                0
            }
            Purpose::Group | Purpose::SideQuestion | Purpose::DuplicateCheck => 2,
            Purpose::Routine => 3,
            Purpose::Dream | Purpose::GroupSummary | Purpose::Background => 4,
            _ => 1,
        };
        let short = class == 0 || run.context.purpose == Purpose::SideQuestion;
        provider.max_output_tokens = provider.max_output_tokens.min(if short {
            limits.interactive_output_tokens
        } else {
            limits.task_output_tokens
        });
        provider.context_window = provider.context_window.min(u64::from(
            if run.context.purpose == Purpose::SideQuestion {
                limits.interactive_context_tokens
            } else {
                limits.task_context_tokens
            },
        ));
    if run.context.purpose==Purpose::Compression {provider.max_output_tokens=provider.max_output_tokens.min(1024);}
    (provider,class)
}

#[async_trait::async_trait]
impl LlmClient for ScheduledLlmClient {
    fn automatic_compaction(&self) -> bool {
        self.pool.lock().unwrap().limits.automatic_compaction
    }
    fn automatic_personal_memory(&self) -> bool {
        let pool = self.pool.lock().unwrap();
        pool.limits.conversation_memory_writes && pool.limits.automatic_personal_memory
    }
    fn conversation_memory_writes(&self) -> bool {
        self.pool.lock().unwrap().limits.conversation_memory_writes
    }
    fn max_task_segments(&self)->u32{self.pool.lock().unwrap().limits.max_task_segments.clamp(1,4)}
    fn effective_provider(&self,provider:&ProviderConfig,messages:&[LlmMessage],tools:&[ToolDefinition])->ProviderConfig {
        let run=Run::current().unwrap_or_else(||Run::new(Purpose::Main));
        let limits=self.pool.lock().unwrap().limits.clone();
        resolve_limits(provider,&limits,&run,run.resume_pending(),messages,tools).0
    }
    fn context_limit(&self, provider: &ProviderConfig) -> u64 {
        let p=self.effective_provider(provider,&[],&[]);
        p.context_window.saturating_sub(p.max_output_tokens.into())
    }
    async fn complete_streaming(
        &self,
        config: &ProviderConfig,
        messages: &[LlmMessage],
        tools: &[ToolDefinition],
        tx: mpsc::UnboundedSender<StreamChunk>,
        cancel: CancellationToken,
    ) -> Result<LlmResponse, LlmError> {
        let run = Run::current().unwrap_or_else(|| Run::new(Purpose::Main));
        let limits = self.pool.lock().unwrap().limits.clone();
        let (provider,class)=resolve_limits(config,&limits,&run,run.context.purpose==Purpose::Main && run.take_resume(),messages,tools);
        let mut provider=provider;
        let root_cancel = run.cancellation();
        let deadline = run.deadline();
        let stream_cancel = cancel.child_token();
        let stop = stream_cancel.clone().drop_guard();
        let result = tokio::select! {
            biased;
            _=cancel.cancelled()=>Err(LlmError::Cancelled),
            _=root_cancel.cancelled()=>Err(LlmError::Cancelled),
            _=tokio::time::sleep_until(deadline.into())=>Err(LlmError::Budget("deadline")),
            result=async {
                let messages=fit(&provider,messages,tools)?;
                let _permit=self.acquire(&run,class).await?;
                let mut reservation=run.reserve(&mut provider.max_output_tokens,limits.max_subagents_per_task)?;
                reservation.reserve_attempt(self.inner.marks_attempts())?;
                let result=self.inner.complete_streaming(&provider,&messages,tools,tx,stream_cancel).await;
                if let Ok(response)=&result{
                    reservation.complete(response);
                }
                result
            }=>result,
        };
        drop(stop);
        result
    }
}
