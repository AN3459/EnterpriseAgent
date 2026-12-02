use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use dashmap::DashMap;
use ea_extensions::{HookEvent, HookManager, MemoryStore, send_outbound_notification};
use ea_llm::{LlmClient, LlmError, LlmMessage, StreamChunk};
use ea_mcp::McpHub;
use ea_policy::{AuditStore, SentinelPolicy};
use ea_protocol::{
    AgentMode, AgentProfile, CheckpointRecord, DecisionKind, Event, EventMsg, Op, SecurityPreset,
    SessionMeta, Submission, TurnEndStatus, TurnUsage, now_ms,
};
use ea_sandbox::egress::EgressProxyBridge;
use ea_scheduler::RoutineScheduler;
use ea_workspace::checkpoint::ShadowGitCheckpointManager;
use parking_lot::Mutex;
use serde_json::json;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use xai_interjection_core::{InterjectionBuffer, PendingInterjection, drain_formatted};
use xai_token_estimation::usage_percentage_truncated_u8;

use crate::context::{
    assemble_messages_for_call, capture_workspace_bootstrap_for_agent, estimate_history_tokens,
    maybe_compact_history, tool_definitions_for_session_with_filter,
};
use crate::tools::{ApprovalWaiterFn, EmitFn, ToolExecEnv, execute_tool_batch};

pub struct SessionRuntimeConfig {
    pub data_dir: PathBuf,
    pub allowed_egress_hosts: Vec<String>,
    pub allow_private_egress_ips: bool,
    pub audit_store: Option<Arc<AuditStore>>,
    pub mcp_hub: Option<Arc<McpHub>>,
    pub memory_store: Option<Arc<MemoryStore>>,
    pub hooks: Option<Arc<HookManager>>,
    pub scheduler: Option<Arc<RoutineScheduler>>,
    pub notification_webhook_url: Option<String>,
    /// Bound Personal Bot or Team Bot archetype (controls instructions, skills, MCP filter).
    pub agent_profile: Option<AgentProfile>,
    /// Host-side service account HTTP headers injected via EgressProxyBridge.
    pub extra_egress_headers: HashMap<String, Vec<(String, String)>>,
}

#[derive(Clone)]
pub struct SessionHandle {
    pub meta: Arc<Mutex<SessionMeta>>,
    sq_tx: mpsc::UnboundedSender<Submission>,
    eq_tx: broadcast::Sender<Event>,
    pending_approvals: Arc<DashMap<String, oneshot::Sender<DecisionKind>>>,
    active_turn_cancel: Arc<Mutex<Option<CancellationToken>>>,
    interjections: Arc<InterjectionBuffer<()>>,
    rollout_path: PathBuf,
    checkpoints: Arc<Mutex<Vec<CheckpointRecord>>>,
    emit: EmitFn,
}

impl SessionHandle {
    pub async fn spawn(
        meta: SessionMeta,
        runtime_cfg: SessionRuntimeConfig,
        llm: Arc<dyn LlmClient>,
        on_meta_update: Arc<dyn Fn(&SessionMeta) + Send + Sync>,
    ) -> anyhow::Result<Self> {
        let session_dir = runtime_cfg.data_dir.join("sessions").join(&meta.session_id);
        std::fs::create_dir_all(&session_dir)?;
        let rollout_path = session_dir.join("rollout.jsonl");

        let policy = Arc::new(SentinelPolicy::new(
            meta.security,
            runtime_cfg.allowed_egress_hosts.clone(),
            runtime_cfg.audit_store.clone(),
        ));

        let egress = match EgressProxyBridge::start_with_headers(
            policy.clone(),
            runtime_cfg.allow_private_egress_ips,
            runtime_cfg.extra_egress_headers.clone(),
        )
        .await
        {
            Ok(b) => Some(Arc::new(b)),
            Err(e) => {
                tracing::warn!("egress proxy unavailable: {e}");
                None
            }
        };

        let checkpoint_mgr = ShadowGitCheckpointManager::new(&runtime_cfg.data_dir, &meta.session_id)?;

        let (sq_tx, sq_rx) = mpsc::unbounded_channel::<Submission>();
        let (eq_tx, _) = broadcast::channel::<Event>(512);
        let pending_approvals = Arc::new(DashMap::<String, oneshot::Sender<DecisionKind>>::new());
        let active_turn_cancel = Arc::new(Mutex::new(None));
        let interjections = Arc::new(InterjectionBuffer::<()>::new());
        let checkpoints = Arc::new(Mutex::new(Vec::<CheckpointRecord>::new()));

        let existing_seq = count_rollout_max_seq(&rollout_path);
        let mut meta = meta;
        meta.last_seq = meta.last_seq.max(existing_seq);
        let meta_arc = Arc::new(Mutex::new(meta.clone()));

        let seq_counter = Arc::new(AtomicU64::new(meta.last_seq));
        let rollout_file_lock = Arc::new(Mutex::new(()));

        let emit_raw: EmitFn = {
            let eq_tx = eq_tx.clone();
            let rollout_path = rollout_path.clone();
            let rollout_file_lock = rollout_file_lock.clone();
            let seq_counter = seq_counter.clone();
            let meta_arc = meta_arc.clone();
            let on_meta_update = on_meta_update.clone();
            let session_id = meta.session_id.clone();
            let notify_url = runtime_cfg.notification_webhook_url.clone();

            Arc::new(move |msg: EventMsg| {
                if let EventMsg::ApprovalRequired {
                    title,
                    command_or_origin,
                    ..
                } = &msg
                    && let Some(url) = &notify_url
                {
                    let u = url.clone();
                    let t = format!("Approval Required: {title}");
                    let body = format!("Session {session_id}\nTarget: {command_or_origin}");
                    tokio::spawn(async move {
                        send_outbound_notification(&u, &t, &body).await;
                    });
                }

                let seq = seq_counter.fetch_add(1, Ordering::SeqCst) + 1;
                let ev = Event {
                    seq,
                    timestamp_ms: now_ms(),
                    session_id: session_id.clone(),
                    turn_id: None,
                    msg,
                };
                if let Ok(line) = serde_json::to_string(&ev) {
                    let _g = rollout_file_lock.lock();
                    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&rollout_path) {
                        let _ = writeln!(f, "{line}");
                    }
                }
                {
                    let mut m = meta_arc.lock();
                    m.last_seq = seq;
                    m.updated_at_ms = ev.timestamp_ms;
                    on_meta_update(&m);
                }
                let _ = eq_tx.send(ev);
            })
        };

        // Wire egress proxy `Ask` holds to GUI approval cards.
        if let Some(bridge) = &egress {
            let pending = pending_approvals.clone();
            let emit = emit_raw.clone();
            let policy_ref = policy.clone();
            let sid = meta.session_id.clone();
            bridge.set_approval_hook(Arc::new(
                move |approval_id, category, title, detail, origin_host| {
                    let (tx_decision, rx_decision) = oneshot::channel::<DecisionKind>();
                    let (tx_bool, rx_bool) = oneshot::channel::<bool>();
                    pending.insert(approval_id.clone(), tx_decision);
                    (emit)(EventMsg::ApprovalRequired {
                        approval_id,
                        category,
                        title,
                        detail,
                        command_or_origin: origin_host.clone(),
                    });
                    let policy_inner = policy_ref.clone();
                    let sid_inner = sid.clone();
                    tokio::spawn(async move {
                        let allowed = match rx_decision.await {
                            Ok(DecisionKind::ApproveOnce) => {
                                policy_inner.log_human_decision(&sid_inner, "egress", &origin_host, "approve_once");
                                true
                            }
                            Ok(DecisionKind::AllowForSession) => {
                                policy_inner.grant_session_egress(&origin_host);
                                policy_inner.log_human_decision(&sid_inner, "egress", &origin_host, "allow_session");
                                true
                            }
                            _ => {
                                policy_inner.log_human_decision(&sid_inner, "egress", &origin_host, "deny");
                                false
                            }
                        };
                        let _ = tx_bool.send(allowed);
                    });
                    rx_bool
                },
            ));
        }

        let handle = Self {
            meta: meta_arc.clone(),
            sq_tx,
            eq_tx,
            pending_approvals: pending_approvals.clone(),
            active_turn_cancel: active_turn_cancel.clone(),
            interjections: interjections.clone(),
            rollout_path,
            checkpoints: checkpoints.clone(),
            emit: emit_raw.clone(),
        };

        tokio::spawn(run_session_actor(
            sq_rx,
            meta_arc,
            runtime_cfg.data_dir,
            runtime_cfg.allow_private_egress_ips,
            policy,
            egress,
            runtime_cfg.mcp_hub,
            runtime_cfg.memory_store,
            runtime_cfg.hooks,
            runtime_cfg.scheduler,
            runtime_cfg.notification_webhook_url,
            runtime_cfg.agent_profile,
            checkpoint_mgr,
            checkpoints,
            pending_approvals,
            active_turn_cancel,
            interjections,
            llm,
            emit_raw,
            on_meta_update,
        ));

        Ok(handle)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.eq_tx.subscribe()
    }

    pub fn rollout_path(&self) -> &Path {
        &self.rollout_path
    }

    pub fn list_checkpoints(&self) -> Vec<CheckpointRecord> {
        self.checkpoints.lock().clone()
    }

    /// Emits a gateway/policy error event directly to subscribed clients on this session.
    pub fn emit_error(&self, message: String) {
        (self.emit)(EventMsg::Error { message });
    }

    /// Cancels any active turn before dropping or removing the session.
    pub fn shutdown(&self) {
        if let Some(tok) = self.active_turn_cancel.lock().as_ref() {
            tok.cancel();
        }
    }

    /// Submits an operation to the Session Actor.
    /// Control-plane operations (`ApprovalDecision`, `Interrupt`, `Steer`) bypass turn blocking immediately!
    pub fn submit(&self, sub: Submission) -> anyhow::Result<()> {
        match &sub.op {
            Op::ApprovalDecision {
                approval_id,
                decision,
            } => {
                (self.emit)(EventMsg::ApprovalResolved {
                    approval_id: approval_id.clone(),
                    decision: decision.clone(),
                });
                if let Some((_, tx)) = self.pending_approvals.remove(approval_id) {
                    let _ = tx.send(decision.clone());
                }
                Ok(())
            }
            Op::Interrupt => {
                if let Some(tok) = self.active_turn_cancel.lock().as_ref() {
                    tok.cancel();
                }
                Ok(())
            }
            Op::Steer { message } => {
                self.interjections.push(PendingInterjection {
                    text: message.clone(),
                    attachments: Vec::new(),
                });
                Ok(())
            }
            _ => {
                self.sq_tx
                    .send(sub)
                    .map_err(|e| anyhow::anyhow!("session actor stopped: {e}"))?;
                Ok(())
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_session_actor(
    mut sq_rx: mpsc::UnboundedReceiver<Submission>,
    meta: Arc<Mutex<SessionMeta>>,
    data_dir: PathBuf,
    allow_private_egress_ips: bool,
    policy: Arc<SentinelPolicy>,
    egress: Option<Arc<EgressProxyBridge>>,
    mcp_hub: Option<Arc<McpHub>>,
    memory_store: Option<Arc<MemoryStore>>,
    hooks: Option<Arc<HookManager>>,
    scheduler: Option<Arc<RoutineScheduler>>,
    notification_webhook_url: Option<String>,
    agent_profile: Option<AgentProfile>,
    checkpoint_mgr: ShadowGitCheckpointManager,
    checkpoints: Arc<Mutex<Vec<CheckpointRecord>>>,
    pending_approvals: Arc<DashMap<String, oneshot::Sender<DecisionKind>>>,
    active_turn_cancel: Arc<Mutex<Option<CancellationToken>>>,
    interjections: Arc<InterjectionBuffer<()>>,
    llm: Arc<dyn LlmClient>,
    emit: EmitFn,
    on_meta_update: Arc<dyn Fn(&SessionMeta) + Send + Sync>,
) {
    let (cwd, session_id) = {
        let m = meta.lock();
        (m.cwd.clone(), m.session_id.clone())
    };
    let history_path = data_dir.join("sessions").join(&session_id).join("history.json");
    let bootstrap = capture_workspace_bootstrap_for_agent(
        &cwd,
        &data_dir,
        memory_store.as_deref(),
        agent_profile.as_ref(),
    );
    let mut history: Vec<LlmMessage> = load_session_history(&history_path);
    let mut last_tree_sha: Option<String> = None;

    // Create initial baseline Shadow Git checkpoint silently so Undo always has a starting point.
    if let Ok(cp) = checkpoint_mgr.create_checkpoint(&cwd, "Initial workspace baseline", None) {
        last_tree_sha = Some(cp.checkpoint_id.clone());
        checkpoints.lock().push(cp.clone());
        (emit)(EventMsg::CheckpointCreated {
            checkpoint_id: cp.checkpoint_id,
            label: cp.label,
            files_changed: cp.files_changed,
            created_at_ms: cp.created_at_ms,
        });
    }

    while let Some(sub) = sq_rx.recv().await {
        match sub.op {
            Op::ApprovalDecision {
                approval_id,
                decision,
            } => {
                (emit)(EventMsg::ApprovalResolved {
                    approval_id,
                    decision,
                });
            }
            Op::ConfigureSession {
                mode,
                security,
                provider,
            } => {
                let updated = {
                    let mut m = meta.lock();
                    if let Some(md) = mode {
                        m.mode = md;
                    }
                    if let Some(sec) = security {
                        m.security = sec;
                        policy.set_preset(sec);
                    }
                    if let Some(prov) = provider {
                        m.provider = prov;
                    }
                    m.updated_at_ms = now_ms();
                    on_meta_update(&m);
                    m.redacted_clone()
                };
                (emit)(EventMsg::SessionConfigured { session: updated });
            }
            Op::UndoToCheckpoint { checkpoint_id } => {
                match checkpoint_mgr.restore_checkpoint(&cwd, &checkpoint_id) {
                    Ok(restored) => {
                        last_tree_sha = Some(checkpoint_id.clone());
                        (emit)(EventMsg::CheckpointRestored {
                            checkpoint_id,
                            files_restored: restored,
                        });
                    }
                    Err(e) => {
                        (emit)(EventMsg::Error {
                            message: format!("Failed to restore checkpoint: {e}"),
                        });
                    }
                }
            }
            Op::CompactNow => {
                let prov = meta.lock().provider.clone();
                let cancel = CancellationToken::new();
                if let Some((before, after, summary)) =
                    maybe_compact_history(true, &bootstrap, &mut history, &prov, llm.as_ref(), cancel).await
                {
                    save_session_history(&history_path, &history);
                    (emit)(EventMsg::ContextCompacted {
                        before_tokens: before,
                        after_tokens: after,
                        summary,
                    });
                }
            }
            Op::UserTurn { prompt } => {
                let turn_id = format!("turn_{}", &Uuid::new_v4().to_string()[..8]);
                let cancel = CancellationToken::new();
                *active_turn_cancel.lock() = Some(cancel.clone());

                let (mode, provider, session_id) = {
                    let m = meta.lock();
                    (m.mode, m.provider.clone(), m.session_id.clone())
                };

                (emit)(EventMsg::TurnStarted {
                    turn_id: turn_id.clone(),
                    user_prompt: prompt.clone(),
                    mode,
                });

                history.push(LlmMessage::User { content: prompt.clone() });

                let mut total_usage = TurnUsage {
                    prompt_tokens: 0,
                    completion_tokens: 0,
                    cached_tokens: 0,
                    estimated_context_pct: 0,
                };
                let mut workspace_touched = false;
                let mut end_status = TurnEndStatus::Completed;
                let allowed_mcp = agent_profile
                    .as_ref()
                    .filter(|a| !a.mcp_server_ids.is_empty())
                    .map(|a| a.mcp_server_ids.as_slice());
                let tools_schema =
                    tool_definitions_for_session_with_filter(mcp_hub.as_deref(), allowed_mcp);

                let request_approval: ApprovalWaiterFn = {
                    let pending = pending_approvals.clone();
                    let emit = emit.clone();
                    Arc::new(move |approval_id, category, title, detail, cmd_or_origin| {
                        let (tx, rx) = oneshot::channel();
                        pending.insert(approval_id.clone(), tx);
                        (emit)(EventMsg::ApprovalRequired {
                            approval_id,
                            category,
                            title,
                            detail,
                            command_or_origin: cmd_or_origin,
                        });
                        rx
                    })
                };

                for _step in 0..32 {
                    if cancel.is_cancelled() {
                        end_status = TurnEndStatus::Interrupted;
                        break;
                    }

                    // Drain any mid-turn Steer interjections safely before next LLM step.
                    let steers = drain_formatted(&interjections, std::convert::identity);
                    for s in steers {
                        (emit)(EventMsg::SteerApplied {
                            message: s.text.clone(),
                        });
                        history.push(LlmMessage::User { content: s.text });
                    }

                    // Silently auto-compact when crossing 72% context window and persist right away.
                    if let Some((before, after, summary)) = maybe_compact_history(
                        false,
                        &bootstrap,
                        &mut history,
                        &provider,
                        llm.as_ref(),
                        cancel.clone(),
                    )
                    .await
                    {
                        save_session_history(&history_path, &history);
                        (emit)(EventMsg::ContextCompacted {
                            before_tokens: before,
                            after_tokens: after,
                            summary,
                        });
                    }

                    let current_mode = meta.lock().mode;
                    let assembled = assemble_messages_for_call(&bootstrap, &history, current_mode);

                    let (chunk_tx, mut chunk_rx) = mpsc::unbounded_channel::<StreamChunk>();
                    let emit_stream = emit.clone();
                    let stream_pump = tokio::spawn(async move {
                        while let Some(c) = chunk_rx.recv().await {
                            match c {
                                StreamChunk::Reasoning(delta) => {
                                    (emit_stream)(EventMsg::ReasoningDelta { delta });
                                }
                                StreamChunk::Text(delta) => {
                                    (emit_stream)(EventMsg::TextDelta { delta });
                                }
                            }
                        }
                    });

                    let llm_res = llm
                        .complete_streaming(
                            &provider,
                            &assembled,
                            &tools_schema,
                            chunk_tx,
                            cancel.clone(),
                        )
                        .await;
                    let _ = stream_pump.await;

                    let resp = match llm_res {
                        Ok(r) => r,
                        Err(LlmError::Cancelled) => {
                            end_status = TurnEndStatus::Interrupted;
                            break;
                        }
                        Err(e) => {
                            end_status = TurnEndStatus::Failed {
                                error: e.to_string(),
                            };
                            (emit)(EventMsg::Error {
                                message: e.to_string(),
                            });
                            break;
                        }
                    };

                    total_usage.prompt_tokens = resp.usage.prompt_tokens;
                    total_usage.completion_tokens += resp.usage.completion_tokens;
                    total_usage.cached_tokens = resp.usage.cached_tokens;
                    let est = estimate_history_tokens(&bootstrap, &history);
                    total_usage.estimated_context_pct =
                        usage_percentage_truncated_u8(est, provider.context_window);

                    let calls = resp.tool_calls.clone();
                    history.push(LlmMessage::Assistant {
                        content: resp.content,
                        reasoning_content: resp.reasoning_content,
                        tool_calls: calls.clone(),
                    });

                    if calls.is_empty() {
                        break;
                    }

                    let (agent_id, caller_id) = {
                        let m = meta.lock();
                        (m.agent_id.clone(), m.caller_id.clone())
                    };
                    let exec_env = Arc::new(ToolExecEnv {
                        session_id: session_id.clone(),
                        agent_id,
                        caller_id,
                        workspace_cwd: cwd.clone(),
                        data_dir: data_dir.clone(),
                        mode: current_mode,
                        policy: policy.clone(),
                        egress: egress.clone(),
                        allow_private_egress_ips,
                        mcp_hub: mcp_hub.clone(),
                        memory_store: memory_store.clone(),
                        hooks: hooks.clone(),
                        scheduler: scheduler.clone(),
                        llm: llm.clone(),
                        provider: provider.clone(),
                        emit: emit.clone(),
                        request_approval: request_approval.clone(),
                        cancel: cancel.clone(),
                    });

                    let results = execute_tool_batch(exec_env, calls).await;
                    for (tc, out, modified) in results {
                        if modified {
                            workspace_touched = true;
                        }
                        history.push(LlmMessage::Tool {
                            tool_call_id: tc.id,
                            name: tc.name,
                            content: out,
                        });
                    }
                }

                if workspace_touched {
                    let short_prompt: String = prompt.chars().take(48).collect();
                    if let Ok(cp) = checkpoint_mgr.create_checkpoint(
                        &cwd,
                        &format!("After: {short_prompt}"),
                        last_tree_sha.as_deref(),
                    ) {
                        if !cp.files_changed.is_empty() || last_tree_sha.as_deref() != Some(&cp.checkpoint_id) {
                            last_tree_sha = Some(cp.checkpoint_id.clone());
                            checkpoints.lock().push(cp.clone());
                            (emit)(EventMsg::CheckpointCreated {
                                checkpoint_id: cp.checkpoint_id,
                                label: cp.label,
                                files_changed: cp.files_changed,
                                created_at_ms: cp.created_at_ms,
                            });
                        }
                    }
                }

                *active_turn_cancel.lock() = None;
                save_session_history(&history_path, &history);
                let title_snap = meta.lock().title.clone();
                if let Some(h) = &hooks {
                    let payload = json!({
                        "event": "stop",
                        "session_id": session_id,
                        "turn_id": turn_id,
                        "status": format!("{end_status:?}"),
                    });
                    let _ = h.run_event_hooks(HookEvent::Stop, None, &payload, &cwd).await;
                }
                if title_snap.starts_with("[Routine]")
                    && let Some(url) = &notification_webhook_url
                {
                    let u = url.clone();
                    let sid_copy = session_id.clone();
                    let summary_body = format!("Routine `{title_snap}` finished (session `{sid_copy}`).");
                    tokio::spawn(async move {
                        send_outbound_notification(&u, &title_snap, &summary_body).await;
                    });
                }
                (emit)(EventMsg::TurnCompleted {
                    turn_id,
                    usage: total_usage,
                    end: end_status,
                });
            }
            Op::CreateSession { .. } | Op::Steer { .. } | Op::Interrupt => {}
        }
    }
}

trait SessionMetaExt {
    fn redacted_clone(&self) -> SessionMeta;
}

impl SessionMetaExt for SessionMeta {
    fn redacted_clone(&self) -> SessionMeta {
        let mut copy = self.clone();
        copy.provider = self.provider.redacted();
        copy
    }
}

fn count_rollout_max_seq(path: &Path) -> u64 {
    let Ok(f) = std::fs::File::open(path) else {
        return 0;
    };
    let mut max_seq = 0u64;
    for line in BufReader::new(f).lines().map_while(Result::ok) {
        if let Ok(ev) = serde_json::from_str::<Event>(&line) {
            max_seq = max_seq.max(ev.seq);
        }
    }
    max_seq
}

pub fn read_rollout_events_after(path: &Path, after_seq: u64) -> Vec<Event> {
    let Ok(f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in BufReader::new(f).lines().map_while(Result::ok) {
        if let Ok(ev) = serde_json::from_str::<Event>(&line)
            && ev.seq > after_seq
        {
            out.push(ev);
        }
    }
    out
}

fn load_session_history(path: &Path) -> Vec<LlmMessage> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<LlmMessage>>(&raw).ok())
        .unwrap_or_default()
}

fn save_session_history(path: &Path, history: &[LlmMessage]) {
    let Some(parent) = path.parent() else {
        return;
    };
    let _ = std::fs::create_dir_all(parent);
    if let Ok(json) = serde_json::to_string(history) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

#[allow(dead_code)]
fn _unused_types_check(_a: AgentMode, _s: SecurityPreset) {}
