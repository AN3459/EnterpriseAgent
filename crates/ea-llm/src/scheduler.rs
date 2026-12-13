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
    let mut copy = messages.to_vec();
    let last = copy
        .iter()
        .rposition(|m| matches!(m, LlmMessage::User { .. }))
        .unwrap_or(0);
    for m in &mut copy[..last] {
        if let LlmMessage::Tool { content, .. } = m
            && content.len() > 1024
        {
            *content = format!(
                "{}\n[earlier tool output clipped]\n{}",
                content.chars().take(256).collect::<String>(),
                &content[content.ceil_char_boundary(content.len() - 256)..]
            );
        }
    }
    if estimate(config, &copy, tools) > config.context_window {
        return Err(LlmError::Budget("context"));
    }
    Ok(copy.into())
}

#[async_trait::async_trait]
impl LlmClient for ScheduledLlmClient {
    fn context_limit(&self, provider: &ProviderConfig) -> u64 {
        let pool = self.pool.lock().unwrap();
        let limits = &pool.limits;
        provider
            .context_window
            .min(limits.task_context_tokens.into())
            .saturating_sub(
                provider
                    .max_output_tokens
                    .min(limits.task_output_tokens)
                    .into(),
            )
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
        let mut provider = config.clone();
        let source = if run.context.purpose == Purpose::Compression {
            run.compression_source.unwrap_or(Purpose::Compression)
        } else {
            run.context.purpose
        };
        let class = match source {
            Purpose::Main
                if run.context.purpose == Purpose::Main
                    && (run.take_resume()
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
        let root_cancel = run.cancellation();
        let deadline = run.deadline();
        let stream_cancel = cancel.child_token();
        let stop = stream_cancel.clone().drop_guard();
        let result = tokio::select! {
            biased;
            _=cancel.cancelled()=>{run.cancel();Err(LlmError::Cancelled)},
            _=root_cancel.cancelled()=>Err(LlmError::Cancelled),
            _=tokio::time::sleep_until(deadline.into())=>Err(LlmError::Budget("deadline")),
            result=async {
                let messages=fit(&provider,messages,tools)?;
                let _permit=self.acquire(&run,class).await?;
                run.reserve(&mut provider.max_output_tokens,limits.max_subagents_per_task)?;
                let result=self.inner.complete_streaming(&provider,&messages,tools,tx,stream_cancel).await;
                if let Ok(response)=&result{
                    run.settle(provider.max_output_tokens,response.usage.completion_tokens);
                }
                result
            }=>result,
        };
        drop(stop);
        result
    }
}
