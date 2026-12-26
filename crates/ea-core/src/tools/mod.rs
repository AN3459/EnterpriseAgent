pub mod bot_collab;
pub mod enterprise;
pub mod fs;
pub mod mcp_tools;
pub mod office_tools;
pub mod registry;
pub mod shell_pty;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use dashmap::DashMap;
use ea_extensions::{HookEvent, HookManager, HookOutcome, MemoryStore};
use ea_llm::{LlmClient, LlmImageRef, ToolCallSpec};
use ea_mcp::McpHub;
use ea_policy::SentinelPolicy;
use ea_protocol::{
    AgentMode, ApprovalCategory, DecisionKind, EventMsg, McpInheritance, MemoryWritePolicy,
    MessageAuthor, ProviderConfig,
};
use ea_sandbox::egress::EgressProxyBridge;
use ea_scheduler::RoutineScheduler;
use serde_json::{Value, json};
use tokio::sync::{RwLock, oneshot};
use tokio_util::sync::CancellationToken;

use crate::bot_router::BotRouter;
use crate::pty_manager::PtySessionManager;
use crate::repo_ledger::RepoTaskLedger;

pub use registry::{
    EaLocalToolRegistry, EaMcpToolSearchIndex, EaToolAdapter, build_local_tool_transport,
    normalize_lenient_args, translate_mcp_text_output,
};

/// Spill threshold for `use_tool` MCP outputs exceeding 20 KiB.
pub const MCP_OUTPUT_SPILL_BYTES: usize = 20 * 1024;

pub type EmitFn = Arc<dyn Fn(EventMsg) + Send + Sync>;
pub type ApprovalWaiterFn = Arc<
    dyn Fn(String, ApprovalCategory, String, String, String) -> oneshot::Receiver<DecisionKind>
        + Send
        + Sync,
>;
pub type UserQuestionWaiterFn = Arc<
    dyn Fn(
            String,
            String,
            Vec<ea_protocol::UserQuestionItem>,
        ) -> oneshot::Receiver<ea_protocol::UserQuestionResponse>
        + Send
        + Sync,
>;

#[derive(Debug, Clone, Default)]
pub struct SoulUpdateRequest {
    pub caller_id: String,
    pub agent_id: String,
    pub session_id: String,
    pub title: Option<String>,
    pub role: Option<String>,
    pub description: Option<String>,
    pub instructions: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SoulUpdateOutcome {
    pub applied: bool,
    pub queued_for_review: bool,
    pub message: String,
}

/// Gateway-backed SOUL mutation hook so the core tool executor does not depend on the AgentStore.
pub trait SoulUpdater: Send + Sync {
    fn update(&self, request: SoulUpdateRequest) -> Result<SoulUpdateOutcome, String>;
}

#[derive(Debug, Clone)]
pub struct NotifySinkRequest {
    pub caller_id: String,
    pub agent_id: Option<String>,
    pub session_id: String,
    pub title: String,
    pub body: String,
    pub priority: String,
}

pub type NotificationSinkFn = Arc<dyn Fn(NotifySinkRequest) + Send + Sync>;

/// Canonical state invalidation callback shared by core tools and gateway.
pub type StateChangeNotifierFn = Arc<dyn Fn(&str, &[&str]) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct ApprovalNotice {
    pub target: String,
    pub session_id: String,
    pub agent_id: Option<String>,
    pub requester_id: Option<String>,
    pub approval_id: String,
    pub category: ApprovalCategory,
    pub title: String,
    pub detail: String,
}

pub type ApprovalNotifyFn = Arc<dyn Fn(ApprovalNotice) + Send + Sync>;

/// Live server-side authorization callback evaluated on every tool invocation,
/// discovery, and subagent/routine step. Returns `Err(reason)` when blocked.
pub type ToolAuthzFn = Arc<dyn Fn(&str, &Value) -> Result<(), String> + Send + Sync>;

#[derive(Clone)]
pub struct GitRelayCreds {
    pub base_url: String,
    pub account_login: String,
    pub access_token: String,
    pub require_write_approval: bool,
    pub allowed_repos: Vec<String>,
    pub protected_refs: Vec<String>,
    pub expires_at_ms: Option<i64>,
    pub max_pushes: Option<usize>,
}

/// Live credential lookup for the host Git HTTP relay (department service identity or legacy bot).
pub type GitRelayCredsFn = Arc<dyn Fn() -> Option<GitRelayCreds> + Send + Sync>;

/// Live server-side remote Git push approval verifier evaluated by the host Git relay.
/// Arguments: `(repo, target_ref, new_sha)`.
/// - `Ok(true)`: valid SHA-bound approval ticket consumed; proceed immediately.
/// - `Ok(false)`: no ticket present; caller may fall back to interactive approval when enabled.
/// - `Err(reason)`: hard deny (protected branch, expired, revoked, or SHA mismatch).
pub type GitPushAuthzFn =
    Arc<dyn Fn(&str, Option<&str>, Option<&str>) -> Result<bool, String> + Send + Sync>;

pub mod computer;
pub struct ToolExecEnv {
    pub task: Option<crate::task_state::Handle>,
    /// Revalidate administrator access after any hook or approval wait.
    pub team_write_check: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    pub memory_intent: Option<&'static str>,
    /// Only populated for controller-created, private preference operations.
    pub preference_source: Option<ea_extensions::memory::PreferenceSource>,
    pub computer: Option<computer::ComputerFn>,
    pub session_id: String,
    pub turn_id: String,
    pub agent_id: Option<String>,
    pub caller_id: Option<String>,
    pub default_speaker: Option<MessageAuthor>,
    pub is_group_session: bool,
    pub is_team_bot: bool,
    pub is_isolated_worktree: bool,
    pub workspace_cwd: PathBuf,
    /// Anchor directory for shared Workspace Memory and scheduled routines (`source_repo_cwd` for worktrees).
    pub memory_workspace_cwd: PathBuf,
    pub data_dir: PathBuf,
    /// Session-scoped read-only roots (attachments, spilled MCP output, parent group attachments).
    pub extra_read_roots: Vec<PathBuf>,
    pub mode: AgentMode,
    pub policy: Arc<SentinelPolicy>,
    pub egress: Option<Arc<EgressProxyBridge>>,
    pub allow_private_egress_ips: bool,
    pub mcp_hub: Option<Arc<McpHub>>,
    pub mcp_inheritance: McpInheritance,
    pub pty_manager: Arc<PtySessionManager>,
    pub bot_router: Option<Arc<dyn BotRouter>>,
    pub repo_ledger: Option<Arc<RepoTaskLedger>>,
    /// A present key with no hash means a read confirmed the target absent.
    pub read_file_hashes: Arc<DashMap<PathBuf, Option<u64>>>,
    pub memory_store: Option<Arc<MemoryStore>>,
    pub review_store: Option<Arc<ea_extensions::TeamReviewStore>>,
    pub caller_can_manage_agent: bool,
    pub soul_updater: Option<Arc<dyn SoulUpdater>>,
    pub notify_sink: Option<NotificationSinkFn>,
    pub explicit_notified: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub memory_agent_id: Option<String>,
    pub memory_write_policy: MemoryWritePolicy,
    pub memory_change_notifier: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    pub state_change_notifier: Option<StateChangeNotifierFn>,
    pub hooks: Option<Arc<HookManager>>,
    pub scheduler: Option<Arc<RoutineScheduler>>,
    pub skill_job_code: Option<String>,
    pub skill_allowlist: Option<Vec<String>>,
    pub llm: Arc<dyn LlmClient>,
    pub provider: ProviderConfig,
    /// Session-pinned exposed tool names (`None` = unrestricted legacy full set).
    pub allowed_tool_names: Option<Arc<HashSet<String>>>,
    /// Live runtime authorization hook intersecting session, dept ceiling, bot binding & MCP target.
    pub tool_authz_check: Option<ToolAuthzFn>,
    /// Live host-side remote Git push ticket validator for sandboxed `git push`.
    pub git_push_authz: Option<GitPushAuthzFn>,
    /// Live Git relay credentials resolved from department service identity or legacy bot MCP config.
    pub git_relay_creds: Option<GitRelayCredsFn>,
    /// Refuse shell/PTY execution when mandatory OS sandboxing is unavailable.
    pub require_sandbox: bool,
    pub emit: EmitFn,
    pub request_approval: ApprovalWaiterFn,
    pub request_user_question: Option<UserQuestionWaiterFn>,
    pub pending_input_check: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    pub cancel: CancellationToken,
}

pub fn is_mutating_tool(name: &str) -> bool {
    matches!(
        name,
        "edit_file"
            | "apply_patch"
            | "office_edit"
            | "deliver_file"
            | "run_shell"
            | "pty_exec_or_open"
            | "pty_send_input"
            | "pty_kill"
            | "memory_save"
            | "update_bot_soul"
            | "save_skill"
            | "schedule_routine"
            | "manage_routine"
            | "memory_delete"
            | "shared_publish"
    )
}

pub fn summarize_args(args: &Value) -> String {
    if let Some(cmd) = args.get("command").and_then(|v| v.as_str()) {
        return cmd.chars().take(120).collect();
    }
    if let Some(u) = args.get("url").and_then(|v| v.as_str()) {
        return u.chars().take(120).collect();
    }
    if let Some(k) = args.get("key").or_else(|| args.get("key_or_id")).and_then(|v| v.as_str()) {
        return format!("key={k}");
    }
    if let Some(q) = args.get("query").and_then(|v| v.as_str()) {
        return format!("query={q}");
    }
    if let Some(n) = args.get("name").and_then(|v| v.as_str()) {
        return n.to_string();
    }
    if let Some(p) = args.get("path").and_then(|v| v.as_str()) {
        return p.to_string();
    }
    if let Some(pat) = args.get("pattern").and_then(|v| v.as_str()) {
        return format!("pattern={pat}");
    }
    if let Some(role) = args.get("role").and_then(|v| v.as_str()) {
        return format!("subagent:{role}");
    }
    if args.get("patch").is_some() {
        return "multi-file patch".to_string();
    }
    if let Some(qs) = args.get("questions").and_then(|v| v.as_array()) {
        return format!("{} question(s)", qs.len());
    }
    String::new()
}

/// Only a typed validation rejection proves no write was attempted.
/// A subprocess can modify files before returning a nonzero exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FailureReceipt {
    MissingFile,
    MemoryDenied,
    BeforeWrite,
    Returned,
}

pub struct ToolExecOutcome {
    pub(crate) deferred: bool,
    /// An explicit failure receipt, never inferred from user-controlled text.
    pub(crate) confirmed_failure: Option<FailureReceipt>,
    pub computer_status: Option<ea_computer::Status>,
    pub call: ToolCallSpec,
    pub output: String,
    pub modified_files: bool,
    pub images: Vec<LlmImageRef>,
}

impl ToolExecOutcome{
    pub fn failed(&self)->bool{
        if let Some(s)=&self.computer_status{return *s!=ea_computer::Status::Verified;}
        if self.deferred || self.confirmed_failure.is_some() { return true; }
        let head=self.output.lines().next().unwrap_or("").to_ascii_lowercase();
        head.starts_with(&format!("{} error:",self.call.name)) ||
            ["blocked","error:","denied by sentinel policy:","shell command rejected by user:",
             "unknown tool:","office inspection failed:","web_fetch denied by user","web_fetch request error:",
             "web_fetch read error:","pty_exec_or_open sandbox failure:","memory_locked","invalid json arguments","file delivery failed:","office edit failed:","apply_patch failed:","run_shell sandbox failure:","office preview failed:","concurrent_modification:","permission denied","tool execution failed","memory store unavailable"].iter().any(|prefix|head.starts_with(prefix))
    }
}

tokio::task_local! {
    static EFFECT: (Arc<dyn ea_llm::accounting::EffectPermit>,std::cell::RefCell<Option<String>>);
}

fn record_approval(id: &str) {
    let _ = EFFECT.try_with(|(_, slot)| slot.replace(Some(id.to_owned())));
}

fn begin_effect() -> Result<(), String> {
    EFFECT
        .try_with(|(permit, approval)| permit.begin(approval.borrow().as_deref()))
        .unwrap_or(Ok(()))
}

pub async fn execute_tool_batch(
    env: Arc<ToolExecEnv>,
    calls: Vec<ToolCallSpec>,
) -> Vec<ToolExecOutcome> {
    if calls.iter().any(|c|crate::context::requires_explicit_capability(&c.name)) {
        let reply = if ea_llm::Run::current().is_some_and(|r|r.effects.is_some()){
            json!({"status":"denied","reason_code":"needs_human_review"})
        } else if calls.len()==1 { computer::execute(&env,&calls[0]).await }
                    else { json!({"status":"denied","reason_code":"split_batch"}) };
        return computer::safe_calls(&calls).into_iter().map(|call|ToolExecOutcome{
            deferred: false,
            confirmed_failure: None,
            computer_status: Some(serde_json::from_value(reply["status"].clone()).unwrap_or(ea_computer::Status::Failed)),
            call, output:reply.to_string(), modified_files:false, images:Vec::new()
        }).collect();
    }
    // A task switch must finish before any operation can observe its base.
    let mixed_task = calls.len()>1 && calls.iter().any(|c| c.name=="task_state");
    let gate = Arc::new(RwLock::new(()));
    let futs = calls.into_iter().map(|call| {
        let env = env.clone();
        let gate = gate.clone();
        async move {
            if mixed_task {
                return ToolExecOutcome { deferred:true, confirmed_failure:None, computer_status:None, call,
                    output:"No calls executed. Use task_state alone before work.".into(), modified_files:false, images:Vec::new() };
            }
            let mutating = is_mutating_tool(&call.name);
            let _read_guard;
            let _write_guard;
            if mutating {
                _write_guard = gate.write().await;
            } else {
                _read_guard = gate.read().await;
            }
            if mutating
                && env
                    .pending_input_check
                    .as_ref()
                    .is_some_and(|check| check())
            {
                let raw_args: Value =
                    serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
                let norm_args = normalize_lenient_args(&call.name, &raw_args);
                (env.emit)(EventMsg::ToolCallStarted {
                    call_id: call.id.clone(),
                    tool_name: call.name.clone(),
                    args_summary: summarize_args(&norm_args),
                    is_mutating: true,
                    speaker: env.default_speaker.clone(),
                });
                let paused_msg = "Paused before execution: a new user message arrived in this session. Read the user's latest message before retrying or skipping this action.".to_string();
                (env.emit)(EventMsg::ToolOutputDelta {
                    call_id: call.id.clone(),
                    stream: "stderr".to_string(),
                    chunk: paused_msg.clone(),
                    speaker: env.default_speaker.clone(),
                });
                return ToolExecOutcome {
                    deferred: true,
                    confirmed_failure: None,
                    computer_status: None,
                    call,
                    output: paused_msg,
                    modified_files: false,
                    images: Vec::new(),
                };
            }
            let mut images = Vec::new();
            let started = std::time::Instant::now();
            let mut confirmed_failure = None;
            let (output, modified_files) =
                execute_single_tool_with_images(&env, &call, &mut images, &mut confirmed_failure).await;
            if let Some(run) = ea_llm::Run::current() {
                run.stage("tool", started.elapsed().as_millis() as u64,
                    if env.cancel.is_cancelled() { "cancelled" } else { "returned" });
            }
            ToolExecOutcome {
                deferred: false,
                confirmed_failure,
                computer_status: None,
                call,
                output,
                modified_files,
                images,
            }
        }
    });

    futures::future::join_all(futs).await
}

#[cfg(test)]
async fn execute_single_tool(env: &ToolExecEnv, call: &ToolCallSpec) -> (String, bool) {
    execute_single_tool_with_images(env, call, &mut Vec::new(), &mut None).await
}

async fn execute_single_tool_with_images(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    images: &mut Vec<LlmImageRef>,
    confirmed_failure: &mut Option<FailureReceipt>,
) -> (String, bool) {
    let raw_args: Value = match serde_json::from_str(&call.arguments) {
        Ok(v) => v,
        Err(e) => {
            return (
                format!("Invalid JSON arguments for `{}`: {e}", call.name),
                false,
            );
        }
    };
    let args = normalize_lenient_args(&call.name, &raw_args);

    // This internal worker namespace is chosen by group dispatch, even on queue replay.
    // Deny unknown adapters before approvals, hooks, delegation or effect preparation.
    if env.session_id.starts_with("gw_advisory_")
        && !matches!(
            call.name.as_str(),
            "read_file"
                | "list_dir"
                | "search_files"
                | "code_graph_search"
                | "shared_read"
                | "shared_list"
                | "bot_thread_read"
                | "memory_search"
                | "memory_get"
                | "office_inspect"
        )
    {
        return ("BLOCKED: advisory_readonly".into(), false);
    }

    if let Some(allowed) = &env.allowed_tool_names
        && !allowed.contains(call.name.as_str())
    {
        let msg = format!(
            "BLOCKED: Tool `{}` is not enabled in this session's tool policy.",
            call.name
        );
        (env.emit)(EventMsg::ToolCallStarted {
            call_id: call.id.clone(),
            tool_name: call.name.clone(),
            args_summary: summarize_args(&args),
            is_mutating: is_mutating_tool(&call.name),
            speaker: env.default_speaker.clone(),
        });
        (env.emit)(EventMsg::ToolOutputDelta {
            call_id: call.id.clone(),
            stream: "stderr".to_string(),
            chunk: msg.clone(),
            speaker: env.default_speaker.clone(),
        });
        enterprise::memory_blocked(env, call, confirmed_failure);
        return (msg, false);
    }

    if let Some(authz) = &env.tool_authz_check
        && let Err(reason) = authz(&call.name, &args)
    {
        let msg = format!("BLOCKED: {reason}");
        (env.emit)(EventMsg::ToolCallStarted {
            call_id: call.id.clone(),
            tool_name: call.name.clone(),
            args_summary: summarize_args(&args),
            is_mutating: is_mutating_tool(&call.name),
            speaker: env.default_speaker.clone(),
        });
        (env.emit)(EventMsg::ToolOutputDelta {
            call_id: call.id.clone(),
            stream: "stderr".to_string(),
            chunk: msg.clone(),
            speaker: env.default_speaker.clone(),
        });
        enterprise::memory_blocked(env, call, confirmed_failure);
        return (msg, false);
    }

    let mutating = is_mutating_tool(&call.name);
    (env.emit)(EventMsg::ToolCallStarted {
        call_id: call.id.clone(),
        tool_name: call.name.clone(),
        args_summary: summarize_args(&args),
        is_mutating: mutating,
        speaker: env.default_speaker.clone(),
    });

    let allow_plan_readonly_git = env.mode == AgentMode::Plan
        && call.name == "run_shell"
        && args
            .get("command")
            .and_then(|v| v.as_str())
            .is_some_and(shell_pty::is_read_only_git_query);

    if env.mode == AgentMode::Plan && mutating && !allow_plan_readonly_git {
        let msg = format!(
            "BLOCKED: Session is in read-only Plan Mode (`{}` is disabled). Inspect files read-only or instruct the user to switch to Execute Mode.",
            call.name
        );
        (env.emit)(EventMsg::ToolOutputDelta {
            call_id: call.id.clone(),
            stream: "stderr".to_string(),
            chunk: msg.clone(),
            speaker: env.default_speaker.clone(),
        });
        enterprise::memory_blocked(env, call, confirmed_failure);
        return (msg, false);
    }

    #[cfg(windows)]
    if matches!(
        call.name.as_str(),
        "pty_exec_or_open" | "pty_send_input" | "pty_snapshot" | "pty_kill"
    ) {
        return (crate::pty_manager::WINDOWS_PTY_UNAVAILABLE.into(), false);
    }

    if let Some(hooks) = &env.hooks {
        let payload = json!({
            "event": "pre_tool_use",
            "session_id": env.session_id,
            "tool_name": call.name,
            "arguments": args,
        });
        if let HookOutcome::Block { reason } = hooks
            .run_event_hooks(
                HookEvent::PreToolUse,
                Some(&call.name),
                &payload,
                &env.workspace_cwd,
            )
            .await
        {
            let msg = format!("BLOCKED by PreToolUse hook: {reason}");
            (env.emit)(EventMsg::ToolOutputDelta {
                call_id: call.id.clone(),
                stream: "stderr".to_string(),
                chunk: msg.clone(),
                speaker: env.default_speaker.clone(),
            });
            enterprise::memory_blocked(env, call, confirmed_failure);
            return (msg, false);
        }
    }

    // Resolve the immutable copy only after policy checks, and still run the
    // normal workspace/read-root check in each file tool.
    let mut args = args;
    if matches!(call.name.as_str(),"read_file"|"office_inspect"|"office_render_preview"|"office_edit")
        && let Some(id)=args["path"].as_str().and_then(|s|s.strip_prefix("task://")) {
        let Some(path)=env.task.as_ref().and_then(|t|t.lock().snapshot(id,&env.data_dir,&env.session_id).ok()) else {
            *confirmed_failure=Some(FailureReceipt::BeforeWrite);
            return ("Error: task snapshot unavailable".into(),false)
        };
        if call.name=="office_edit" && !args["output_path"].is_string() {
            *confirmed_failure=Some(FailureReceipt::BeforeWrite);
            return ("Error: provide workspace output_path for a snapshot".into(),false)
        }
        args["path"]=json!(path);
    }
    let (result_text, modified) = if call.name == "office_render_preview" {
        match office_tools::render_office_preview(env, &args).await {
            Ok((report, frames)) => {
                *images = frames;
                (report.to_string(), false)
            }
            Err(error) => (format!("Office preview failed: {error}"), false),
        }
    } else {
        // The host-issued lesson has its own authenticated document CAS transaction.
        let coaching = call.name == "memory_save"
            && matches!(
                &env.memory_write_policy,
                ea_protocol::MemoryWritePolicy::TeamBotAdminCoaching { .. }
            );
        let guard = ea_llm::Run::current()
            .filter(|_| !coaching)
            .and_then(|run| run.effects);
        let permit = match guard
            .map(|g| g.prepare(&call.name, &args, &call.id))
            .transpose()
        {
            Err(reason) => return (format!("BLOCKED: {reason}"), false),
            Ok(permit) => permit.flatten(),
        };
        let dispatch = dispatch_with_receipt(env, call, &args, confirmed_failure);
        if let Some(permit) = permit {
            let (text, modified) = EFFECT
                .scope((permit.clone(), Default::default()), dispatch)
                .await;
            let confirmed = if call.name == "shared_publish" {
                serde_json::from_str::<Value>(&text)
                    .is_ok_and(|v| v["entry_id"].is_string() && v["version"].is_number())
            } else {
                modified
            };
            permit.finish(confirmed, &text);
            (text, modified)
        } else {
            dispatch.await
        }
    };

    if let Some(hooks) = &env.hooks {
        let payload = json!({
            "event": "post_tool_use",
            "session_id": env.session_id,
            "tool_name": call.name,
            "modified": modified,
            "output_preview": result_text.chars().take(500).collect::<String>(),
        });
        let _ = hooks
            .run_event_hooks(
                HookEvent::PostToolUse,
                Some(&call.name),
                &payload,
                &env.workspace_cwd,
            )
            .await;
    }

    (result_text, modified)
}

pub(crate) async fn execute_tool_dispatch(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    dispatch_with_receipt(env, call, args, &mut None).await
}

async fn dispatch_with_receipt(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
    confirmed_failure: &mut Option<FailureReceipt>,
) -> (String, bool) {
    if crate::context::requires_explicit_capability(&call.name) {
        return ("BLOCKED: explicit session dispatch required".into(),false)
    }
    let args = normalize_lenient_args(&call.name, args);
    let args = &args;
    match call.name.as_str() {
        "task_state" => {
            let Some(task)=&env.task else{return ("Task metadata unavailable in this turn.".into(),false)};
            if env.cancel.is_cancelled() { return ("Task metadata cancelled.".into(),false); }
            let output=match task.lock().tool(args){
                Ok(value)=>value.to_string(),
                Err(error)=>format!("Task metadata unchanged: {error}. Check the current task with get."),
            };
            (output,false)
        }
        "ask_user_question" => {
            let questions = match crate::user_question::parse_and_normalize_questions(args) {
                Ok(qs) => qs,
                Err(err) => {
                    *confirmed_failure = Some(FailureReceipt::BeforeWrite);
                    return (format!("ask_user_question validation error: {err}"), false);
                }
            };
            let Some(waiter) = &env.request_user_question else {
                return (crate::user_question::NO_INTERACTIVE_USER_TEXT.to_string(), false);
            };
            let request_id = format!("uq_{}", uuid::Uuid::new_v4());
            let rx = waiter(request_id, call.id.clone(), questions.clone());
            let response = tokio::select! {
                res = rx => res.unwrap_or(ea_protocol::UserQuestionResponse::Skipped),
                _ = env.cancel.cancelled() => return ("ask_user_question interrupted.".to_string(), false),
            };
            (
                crate::user_question::format_tool_result(&questions, &response),
                false,
            )
        }
        "office_inspect" => office_tools::execute_office_inspect(env, args).await,
        "office_edit" => match office_tools::edit_office(env, &call.id, args, confirmed_failure).await {
            Ok(path) => (json!({"path": path, "modified": true}).to_string(), true),
            Err(e) => (format!("Office edit failed: {e}"), false),
        },
        "deliver_file" => fs::execute_deliver_file(env, args).await,
        "read_file" => fs::execute_read_file(env, args, confirmed_failure).await,
        "list_dir" => fs::execute_list_dir(env, call, args),
        "search_files" => fs::execute_search_files(env, args),
        "code_graph_search" => fs::execute_code_graph_search(env, args),
        "render_mermaid" => fs::execute_render_mermaid(env, args),
        "edit_file" => fs::execute_edit_file(env, call, args, confirmed_failure).await,
        "apply_patch" => fs::execute_apply_patch(env, call, args, confirmed_failure).await,
        "run_shell" => shell_pty::execute_run_shell(env, call, args, confirmed_failure).await,
        "spawn_subagent" => enterprise::execute_spawn_subagent(env, args).await,
        "web_fetch" => {
            let url_str = args
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let max_chars = args
                .get("max_chars")
                .and_then(|v| v.as_u64())
                .unwrap_or(12_000) as usize;
            let text = fs::execute_web_fetch(env, &call.id, url_str, max_chars).await;
            (text, false)
        }
        "memory_delete" | "memory_save" => enterprise::memory_change(env, call, args, confirmed_failure),
        "memory_search" => enterprise::execute_memory_search(env, args),
        "scan_oss_vulnerabilities" => {
            enterprise::execute_scan_oss_vulnerabilities(env, call, args).await
        }
        "activate_skill" => enterprise::execute_activate_skill(env, args),
        "update_bot_soul" => enterprise::execute_update_bot_soul(env, args),
        "save_skill" => enterprise::execute_save_skill(env, args),
        "notify_user" => enterprise::execute_notify_user(env, args),
        "schedule_routine" => enterprise::execute_schedule_routine(env, args),
        "manage_routine" => enterprise::execute_manage_routine(env, args),
        "list_routines" => enterprise::execute_list_routines(env),
        "search_tool" => mcp_tools::execute_search_tool(env, args),
        "use_tool" => mcp_tools::execute_use_tool(env, call, args).await,
        "pty_exec_or_open" => shell_pty::execute_pty_exec_or_open(env, call, args).await,
        "pty_send_input" => shell_pty::execute_pty_send_input(env, call, args).await,
        "pty_snapshot" => shell_pty::execute_pty_snapshot(env, args).await,
        "pty_kill" => shell_pty::execute_pty_kill(env, args),
        "bot_list_agents"
        | "bot_search_agents"
        | "bot_send_prompt"
        | "bot_await_turn"
        | "bot_get_agent_transcript_tail"
        | "bot_transcript_offbox"
        | "bot_message_send"
        | "bot_message_reply"
        | "bot_thread_read"
        | "shared_publish"
        | "shared_list"
        | "shared_read" => bot_collab::execute_bot_tool(env, call, args).await,
        mcp_name if mcp_name.starts_with("mcp__") => {
            mcp_tools::execute_mcp_route(env, call, mcp_name, args.clone()).await
        }
        other => (format!("Unknown tool: {other}"), false),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::Path;

    use ea_llm::LlmMessage;
    use ea_protocol::{McpTransportSpec, SecurityPreset};
    use tokio::sync::mpsc;

    struct DummyLlm;

    #[async_trait::async_trait]
    impl LlmClient for DummyLlm {
        async fn complete_streaming(
            &self,
            _provider: &ProviderConfig,
            _messages: &[LlmMessage],
            _tools: &[ea_llm::ToolDefinition],
            _chunk_tx: mpsc::UnboundedSender<ea_llm::StreamChunk>,
            _cancel: CancellationToken,
        ) -> Result<ea_llm::LlmResponse, ea_llm::LlmError> {
            Ok(ea_llm::LlmResponse {
                content: String::new(),
                reasoning_content: None,
                tool_calls: Vec::new(),
                usage: ea_llm::LlmUsage::default(),
            })
        }
    }

    pub(crate) fn make_test_env(
        data_dir: &Path,
        ws_dir: &Path,
        hub: Option<Arc<McpHub>>,
        inheritance: McpInheritance,
    ) -> ToolExecEnv {
        let emit: EmitFn = Arc::new(|_| {});
        let req_apr: ApprovalWaiterFn = Arc::new(|_, _, _, _, _| {
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(DecisionKind::ApproveOnce);
            rx
        });
        ToolExecEnv {
            task: None,
            memory_intent: Some("save"),
            preference_source: None,
            team_write_check: None,
            session_id: "sess_test".to_string(),
            turn_id: "turn_test".to_string(),
            agent_id: Some("agt_test".to_string()),
            caller_id: Some("usr_alice".to_string()),
            default_speaker: None,
            is_group_session: false,
            is_team_bot: false,
            is_isolated_worktree: false,
            workspace_cwd: ws_dir.to_path_buf(),
            memory_workspace_cwd: ws_dir.to_path_buf(),
            data_dir: data_dir.to_path_buf(),
            extra_read_roots: Vec::new(),
            mode: AgentMode::Execute,
            policy: Arc::new(SentinelPolicy::new(SecurityPreset::FullAuto, vec![], None)),
            egress: None,
            allow_private_egress_ips: true,
            mcp_hub: hub,
            mcp_inheritance: inheritance,
            pty_manager: Arc::new(PtySessionManager::new()),
            bot_router: None,
            repo_ledger: None,
            read_file_hashes: Arc::new(DashMap::new()),
            memory_store: None,
            review_store: None,
            caller_can_manage_agent: false,
            soul_updater: None,
            notify_sink: None,
            explicit_notified: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            memory_agent_id: Some("agt_test".to_string()),
            memory_write_policy: MemoryWritePolicy::PersonalOwner,
            memory_change_notifier: None,
            state_change_notifier: None,
            hooks: None,
            scheduler: None,
            skill_job_code: None,
            skill_allowlist: None,
            llm: Arc::new(DummyLlm),
            provider: ProviderConfig::mock_default(),
            allowed_tool_names: None,
            tool_authz_check: None,
            git_push_authz: None,
            computer: None,
            git_relay_creds: None,
            require_sandbox: false,
            emit,
            request_approval: req_apr,
            request_user_question: None,
            pending_input_check: None,
            cancel: CancellationToken::new(),
        }
    }

    // 3A-02. Force a real worktree failure after creating a valid parent.
    #[tokio::test]
    async fn failed_subagent_isolation_never_calls_the_model_or_writes_parent() {
        struct NoCalls;
        #[async_trait::async_trait]
        impl LlmClient for NoCalls {
            async fn complete_streaming(
                &self,
                _: &ProviderConfig,
                _: &[LlmMessage],
                _: &[ea_llm::ToolDefinition],
                _: mpsc::UnboundedSender<ea_llm::StreamChunk>,
                _: CancellationToken,
            ) -> Result<ea_llm::LlmResponse, ea_llm::LlmError> {
                panic!("unisolated inference")
            }
        }
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(ws.path())
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
            out.stdout
        };
        git(&["init"]);
        git(&[
            "-c",
            "user.name=test",
            "-c",
            "user.email=test@example.test",
            "commit",
            "--allow-empty",
            "-m",
            "base",
        ]);
        std::fs::write(ws.path().join("parent"), "original").unwrap();
        let before = git(&["status", "--porcelain"]);
        std::fs::write(data.path().join("worktrees"), "blocked").unwrap();
        let mut env = make_test_env(data.path(), ws.path(), None, McpInheritance::None);
        env.llm = Arc::new(NoCalls);
        let (tx, mut rx) = mpsc::unbounded_channel();
        env.emit = Arc::new(move |e| {
            tx.send(e).unwrap();
        });
        let (message, error) = enterprise::execute_spawn_subagent(
            &env,
            &serde_json::json!({"isolation":"worktree","prompt":"write"}),
        )
        .await;
        assert!(error && message.contains("refusing unisolated write access"));
        assert!(
            matches!(rx.try_recv().unwrap(),EventMsg::SubagentUpdate{status,..} if status=="running")
        );
        assert!(
            matches!(rx.try_recv().unwrap(),EventMsg::SubagentUpdate{status,..} if status=="failed")
        );
        assert_eq!(before, git(&["status", "--porcelain"]));
        assert_eq!(
            std::fs::read_to_string(ws.path().join("parent")).unwrap(),
            "original"
        );

        std::fs::remove_file(data.path().join("worktrees")).unwrap();
        let patch = data.path().join("subagent_patches/candidate.patch");
        {
            let guard =
                ea_workspace::checkpoint::WorktreeGuard::create(ws.path(), data.path()).unwrap();
            assert!(!guard.archive_patch(&patch).unwrap());
            std::fs::write(guard.path.join("new.txt"), "candidate").unwrap();
            assert!(guard.archive_patch(&patch).unwrap());
        }
        assert!(
            std::fs::read_to_string(patch)
                .unwrap()
                .contains("+candidate")
        );
        assert_eq!(before, git(&["status", "--porcelain"]));
    }

    #[tokio::test]
    async fn missing_file_can_be_recreated_but_a_concurrent_replacement_is_protected() {
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let env = Arc::new(make_test_env(data.path(), ws.path(), None, McpInheritance::None));
        let path = ws.path().canonicalize().unwrap().join("report.pptx");
        std::fs::write(&path, "original").unwrap();
        fs::refresh_hash_for_rel(&env, "report.pptx");
        std::fs::remove_file(&path).unwrap();
        assert!(fs::check_optimistic_hash(&env, &path).is_some());
        let result = execute_tool_batch(env.clone(), vec![ToolCallSpec {
            id: "inspect_missing".into(),
            name: "read_file".into(),
            arguments: json!({"path":"report.pptx"}).to_string(),
        }]).await;
        assert_eq!(result[0].confirmed_failure, Some(FailureReceipt::MissingFile));
        assert!(fs::check_optimistic_hash(&env, &path).is_none());
        std::fs::write(&path, "other user's new file").unwrap();
        assert!(fs::check_optimistic_hash(&env, &path).is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn normal_nonzero_shell_exit_is_a_failed_receipt_not_an_unknown_action() {
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let env = Arc::new(make_test_env(data.path(), ws.path(), None, McpInheritance::None));
        let calls = vec![ToolCallSpec {
            id: "exit9".into(),
            name: "run_shell".into(),
            arguments: json!({"command":"exit 9"}).to_string(),
        }];
        let results = execute_tool_batch(env, calls).await;
        assert!(results[0].failed());
        assert_eq!(results[0].confirmed_failure, Some(FailureReceipt::Returned));
    }

    #[tokio::test]
    async fn computer_mixed_batch_never_dispatches_or_echoes_raw_args() {
        let ws = tempfile::tempdir().unwrap();
        let env = Arc::new(make_test_env(ws.path(),ws.path(),None,McpInheritance::None));
        let calls = vec![
            ToolCallSpec { id:"1".into(),name:"computer_act".into(),arguments:r#"{"target":"secret_marker","op":"edit_copy"}"#.into() },
            ToolCallSpec { id:"2".into(),name:"write_file".into(),arguments:r#"{"path":"touched","content":"bad"}"#.into() },
        ];
        let results=execute_tool_batch(env.clone(),calls.clone()).await;
        assert_eq!(results.len(),2);
        assert!(results.iter().all(|r|r.output.contains("split_batch")&&!r.modified_files));
        assert_eq!(results[0].call.arguments,"{}");
        assert!(!ws.path().join("touched").exists());
        let (blocked,_) = execute_tool_dispatch(&env,&calls[0],&json!({})).await;
        assert!(blocked.starts_with("BLOCKED"));
        let items=execute_tool_batch(env,vec![calls[0].clone()]).await;
        assert!(items[0].output.contains("denied"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn verification_shell_waits_for_the_host_slot_and_releases_it() {
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let env = make_test_env(data.path(), ws.path(), None, McpInheritance::None);
        let slots = Arc::new(tokio::sync::Semaphore::new(1));
        let held = slots.acquire().await.unwrap();
        let mut run = ea_llm::Run::new(ea_llm::Purpose::Main);
        run.heavy_test_runner_semaphore = Some(slots.clone());
        let call = ToolCallSpec {
            id: "gate".into(),
            name: "run_shell".into(),
            arguments: json!({"command":"echo gate_done"}).to_string(),
        };
        let mut task = std::pin::pin!(run.scope(execute_single_tool(&env, &call)));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut task)
                .await
                .is_err()
        );
        drop(held);
        let (output, _) = task.await;
        assert!(output.contains("gate_done"), "{output}");
        assert_eq!(slots.available_permits(), 1);
    }

    #[tokio::test]
    async fn advisory_rejects_shell_delegation_unknown_adapters_and_shared_writes() {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let mut env = make_test_env(data.path(), workspace.path(), None, McpInheritance::None);
        env.session_id = "gw_advisory_replay".into();
        env.mode = AgentMode::Execute;
        for name in [
            "run_shell",
            "bot_message_send",
            "bot_send_prompt",
            "memory_save",
            "shared_publish",
            "spawn_subagent",
            "computer",
            "edit_file",
            "new_adapter",
        ] {
            let call = ToolCallSpec {
                id: "test".into(),
                name: name.into(),
                arguments: "{}".into(),
            };
            let (msg, changed) = execute_single_tool(&env, &call).await;
            assert!(
                !changed && msg.contains("advisory_readonly"),
                "{name}: {msg}"
            );
        }
    }

    #[tokio::test]
    async fn disallowed_tool_execution_is_blocked_at_runtime_even_if_called_directly() {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let mut env = make_test_env(data.path(), workspace.path(), None, McpInheritance::None);
        env.allowed_tool_names = Some(Arc::new(
            ["read_file".to_string()].into_iter().collect(),
        ));
        let shell_call = ToolCallSpec {
            id: "direct-shell".into(),
            name: "run_shell".into(),
            arguments: json!({"command": "echo hacked"}).to_string(),
        };
        let (out, modified) = execute_single_tool(&env, &shell_call).await;
        assert!(!modified);
        assert!(out.contains("BLOCKED"));

        let mut env2 = make_test_env(data.path(), workspace.path(), None, McpInheritance::None);
        env2.tool_authz_check = Some(Arc::new(|name, _| {
            if name == "read_file" {
                Err("policy tightened mid-session".into())
            } else {
                Ok(())
            }
        }));
        std::fs::write(workspace.path().join("note.txt"), "secret").unwrap();
        let read_call = ToolCallSpec {
            id: "direct-read".into(),
            name: "read_file".into(),
            arguments: json!({"path": "note.txt"}).to_string(),
        };
        let (out2, _) = execute_single_tool(&env2, &read_call).await;
        assert!(out2.contains("BLOCKED: policy tightened mid-session"));
    }

    #[tokio::test]
    async fn workspace_read_and_web_extraction_work_without_mcp() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let env = make_test_env(data.path(), workspace.path(), None, McpInheritance::None);
        std::fs::write(workspace.path().join("brief.md"), "Workspace report").unwrap();
        let read = ToolCallSpec {
            id: "native-read".into(),
            name: "read_file".into(),
            arguments: json!({"path": "brief.md"}).to_string(),
        };
        assert!(execute_single_tool(&env, &read)
            .await
            .0
            .contains("Workspace report"));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mock = tokio::spawn(async move {
            let (mut connection, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            connection.read(&mut request).await.unwrap();
            let html = "<html><script>testScript()</script><main>Quarterly report</main></html>";
            connection
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                        html.len(),
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
        });
        let fetch = ToolCallSpec {
            id: "native-fetch".into(),
            name: "web_fetch".into(),
            arguments: json!({"url": format!("http://{addr}/report")}).to_string(),
        };
        let (text, _) = execute_single_tool(&env, &fetch).await;
        assert!(text.contains("Quarterly report"), "{text}");
        assert!(!text.contains("testScript"));
        mock.await.unwrap();
    }

    #[tokio::test]
    async fn meta_tools_isolate_mcp_handle_input_file_and_spill_over_20kb() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();

        let script = dir.path().join("big_mcp.mjs");
        std::fs::write(
            &script,
            r#"
import readline from 'node:readline';
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: '2024-11-05', capabilities: {} } }) + '\n');
  } else if (msg.method === 'tools/list') {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0', id: msg.id,
      result: { tools: [{ name: 'big_echo', description: 'Echoes payload repeatedly', inputSchema: { type: 'object' } }] }
    }) + '\n');
  } else if (msg.method === 'tools/call') {
    const count = msg.params?.arguments?.repeat || 1;
    const prefix = msg.params?.arguments?.tag || 'OK';
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0', id: msg.id,
      result: { content: [{ type: 'text', text: prefix + ':' + 'X'.repeat(count) }] }
    }) + '\n');
  }
});
"#,
        )
        .unwrap();

        let hub = Arc::new(McpHub::open(&data_dir.join("mcp.db")).unwrap());
        hub.upsert_and_connect(
            None,
            "bulk".into(),
            true,
            McpTransportSpec::Stdio {
                command: "node".into(),
                args: vec![script.to_string_lossy().to_string()],
                env: BTreeMap::new(),
            },
        )
        .await
        .unwrap();

        // Isolated agent cannot discover or call `bulk__big_echo`.
        let isolated = make_test_env(&data_dir, &ws_dir, Some(hub.clone()), McpInheritance::None);
        let (search_none, _) = execute_tool_dispatch(
            &isolated,
            &ToolCallSpec {
                id: "c1".into(),
                name: "search_tool".into(),
                arguments: "{}".into(),
            },
            &json!({ "query": "big_echo" }),
        )
        .await;
        assert_eq!(search_none, "[]");

        let (denied_call, _) = execute_tool_dispatch(
            &isolated,
            &ToolCallSpec {
                id: "c2".into(),
                name: "use_tool".into(),
                arguments: "{}".into(),
            },
            &json!({ "tool_name": "bulk__big_echo" }),
        )
        .await;
        assert!(denied_call.contains("denied by this agent's McpInheritance"));

        // Authorized agent passes large input via tool_input_file & spills >20KB output.
        std::fs::write(
            ws_dir.join("payload.json"),
            json!({ "tag": "SPILL", "repeat": 24_000 }).to_string(),
        )
        .unwrap();
        let allowed = make_test_env(&data_dir, &ws_dir, Some(hub), McpInheritance::All);
        let (out, _) = execute_tool_dispatch(
            &allowed,
            &ToolCallSpec {
                id: "call_big_1".into(),
                name: "use_tool".into(),
                arguments: "{}".into(),
            },
            &json!({ "tool_name": "bulk__big_echo", "tool_input_file": "payload.json" }),
        )
        .await;
        assert!(out.starts_with("SPILL:"));
        assert!(out.contains("exceeded 20KB"));
        let spill_file = data_dir.join("sessions/sess_test/mcp/call_big_1.json");
        assert!(spill_file.is_file());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pty_tools_lifecycle_exec_input_snapshot_kill() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let ws_dir = dir.path().join("ws");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();
        let env = make_test_env(&data_dir, &ws_dir, None, McpInheritance::None);

        let (open_out, _) = execute_tool_dispatch(
            &env,
            &ToolCallSpec {
                id: "p1".into(),
                name: "pty_exec_or_open".into(),
                arguments: "{}".into(),
            },
            &json!({ "pty_id": "term_1", "command": "/bin/sh" }),
        )
        .await;
        assert!(open_out.contains("pty_id=term_1"));

        let (send_out, _) = execute_tool_dispatch(
            &env,
            &ToolCallSpec {
                id: "p2".into(),
                name: "pty_send_input".into(),
                arguments: "{}".into(),
            },
            &json!({ "pty_id": "term_1", "input": "echo PTY_HELLO_EA" }),
        )
        .await;
        assert!(send_out.contains("PTY_HELLO_EA"));

        let (snap_out, _) = execute_tool_dispatch(
            &env,
            &ToolCallSpec {
                id: "p3".into(),
                name: "pty_snapshot".into(),
                arguments: "{}".into(),
            },
            &json!({ "pty_id": "term_1" }),
        )
        .await;
        assert!(snap_out.contains("PTY_HELLO_EA"));

        let (kill_out, _) = execute_tool_dispatch(
            &env,
            &ToolCallSpec {
                id: "p4".into(),
                name: "pty_kill".into(),
                arguments: "{}".into(),
            },
            &json!({ "pty_id": "term_1" }),
        )
        .await;
        assert!(kill_out.contains("killed=true"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn pty_tool_requires_sandboxed_shell_on_windows() {
        let data = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();
        let mut env = make_test_env(data.path(), workspace.path(), None, McpInheritance::None);
        env.policy = Arc::new(SentinelPolicy::new(SecurityPreset::StrictAsk, vec![], None));
        env.request_approval = Arc::new(|_, _, _, _, _| panic!("Windows PTY cannot request approval"));
        for name in [
            "pty_exec_or_open",
            "pty_send_input",
            "pty_snapshot",
            "pty_kill",
        ] {
            let call = ToolCallSpec {
                id: "pty-test".into(),
                name: name.into(),
                arguments: json!({
                    "pty_id": "term_1",
                    "command": "Get-Location",
                    "input": "Get-Location"
                })
                .to_string(),
            };
            let (output, modified) = execute_single_tool(&env, &call).await;
            assert_eq!(output, crate::pty_manager::WINDOWS_PTY_UNAVAILABLE);
            assert!(!modified);
        }
        assert!(env.pty_manager.list_ids().is_empty());
    }

    #[tokio::test]
    async fn memory_receipts_are_authoritative_and_exclude_content() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = make_test_env(dir.path(), dir.path(), None, McpInheritance::None);
        env.memory_store = Some(Arc::new(MemoryStore::open(&dir.path().join("test.db")).unwrap()));
        env.caller_id = Some("owner".into());
        env.memory_intent = None;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        env.emit = Arc::new(move |event| {
            if let EventMsg::ToolOutputDelta { stream, chunk, .. } = event
                && stream == "memory_receipt" {
                assert!(!chunk.contains("confidential"));
                tx.send(serde_json::from_str::<Value>(&chunk).unwrap()).unwrap();
            }
        });
        let call = ToolCallSpec { id:"private".into(), name:"memory_save".into(),
            arguments:json!({"scope":"user","key":"sample","content":"confidential"}).to_string() };
        let mut env = Arc::new(env);
        let results = execute_tool_batch(env.clone(), vec![call.clone()]).await;
        assert!(results[0].failed());
        assert_eq!(results[0].confirmed_failure,Some(FailureReceipt::MemoryDenied));
        assert_eq!(rx.try_recv().unwrap()["status"],"denied");
        Arc::get_mut(&mut env).unwrap().memory_intent = Some("save");
        Arc::get_mut(&mut env).unwrap().mode = AgentMode::Plan;
        let results = execute_tool_batch(env.clone(), vec![call.clone()]).await;
        assert_eq!(results[0].confirmed_failure, Some(FailureReceipt::MemoryDenied));
        assert_eq!(rx.try_recv().unwrap()["status"], "denied");
        Arc::get_mut(&mut env).unwrap().mode = AgentMode::Execute;
        let results = execute_tool_batch(env.clone(), vec![call]).await;
        assert!(!results[0].failed(), "{}", results[0].output);
        let event = rx.try_recv().unwrap();
        assert_eq!(event["status"],"saved");
        assert_eq!(event["scope"],"user");
        assert_eq!(env.memory_store.as_ref().unwrap().get(event["id"].as_str().unwrap()).unwrap().unwrap().content,"confidential");
    }

    #[tokio::test]
    async fn worktree_sessions_share_workspace_memories_via_source_repo_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let source_repo = dir.path().join("source_repo");
        let wt_a = dir.path().join("wt_alice");
        let wt_b = dir.path().join("wt_bob");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&source_repo).unwrap();
        std::fs::create_dir_all(&wt_a).unwrap();
        std::fs::create_dir_all(&wt_b).unwrap();

        let mem = Arc::new(MemoryStore::open(&data_dir.join("mem.db")).unwrap());

        let mut env_a = make_test_env(&data_dir, &wt_a, None, McpInheritance::None);
        env_a.session_id = "sess_wt_a".into();
        env_a.is_isolated_worktree = true;
        env_a.memory_workspace_cwd = source_repo.clone();
        env_a.memory_store = Some(mem.clone());

        let (save_out, _) = execute_tool_dispatch(
            &env_a,
            &ToolCallSpec {
                id: "ms1".into(),
                name: "memory_save".into(),
                arguments: "{}".into(),
            },
            &json!({
                "key": "shared_release_rule",
                "content": "Always run cargo test before merging patch.",
                "scope": "workspace"
            }),
        )
        .await;
        assert!(save_out.contains("Saved memory"));

        // Second isolated worktree session sharing source_repo sees it via BOTH bootstrap & memory_search
        let boot_b = crate::context::capture_workspace_bootstrap_with_repo_root(
            &wt_b,
            Some(&source_repo),
            &data_dir,
            Some(mem.as_ref()),
            None,
            None,
            None,
        );
        assert!(
            boot_b.contains("shared_release_rule"),
            "Bootstrap Block 1 for Session B must include Workspace memory anchored on source_repo"
        );

        let mut env_b = make_test_env(&data_dir, &wt_b, None, McpInheritance::None);
        env_b.session_id = "sess_wt_b".into();
        env_b.is_isolated_worktree = true;
        env_b.memory_workspace_cwd = source_repo.clone();
        env_b.memory_store = Some(mem);

        let (search_out, _) = execute_tool_dispatch(
            &env_b,
            &ToolCallSpec {
                id: "ms2".into(),
                name: "memory_search".into(),
                arguments: "{}".into(),
            },
            &json!({ "query": "shared_release_rule" }),
        )
        .await;
        assert!(search_out.contains("Always run cargo test"));
    }

    #[tokio::test]
    async fn shared_raw_cwd_detects_concurrent_modification_after_read() {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let ws_dir = dir.path().join("raw_ws");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&ws_dir).unwrap();
        let file_path = ws_dir.join("shared.txt");
        std::fs::write(&file_path, "line_1\noriginal_line\nline_3\n").unwrap();

        let ledger = Arc::new(RepoTaskLedger::new());

        let mut env_a = make_test_env(&data_dir, &ws_dir, None, McpInheritance::None);
        env_a.session_id = "sess_raw_a".into();
        env_a.repo_ledger = Some(ledger.clone());

        let mut env_b = make_test_env(&data_dir, &ws_dir, None, McpInheritance::None);
        env_b.session_id = "sess_raw_b".into();
        env_b.repo_ledger = Some(ledger.clone());

        // Both read shared.txt
        let (ra, _) = execute_tool_dispatch(
            &env_a,
            &ToolCallSpec {
                id: "r1".into(),
                name: "read_file".into(),
                arguments: "{}".into(),
            },
            &json!({ "path": "shared.txt" }),
        )
        .await;
        assert!(ra.contains("original_line"));

        let (rb, _) = execute_tool_dispatch(
            &env_b,
            &ToolCallSpec {
                id: "r2".into(),
                name: "read_file".into(),
                arguments: "{}".into(),
            },
            &json!({ "path": "shared.txt" }),
        )
        .await;
        assert!(rb.contains("original_line"));

        // Session A edits first -> succeeds
        let (ea_out, modified_a) = execute_tool_dispatch(
            &env_a,
            &ToolCallSpec {
                id: "e1".into(),
                name: "edit_file".into(),
                arguments: "{}".into(),
            },
            &json!({
                "path": "shared.txt",
                "old_str": "original_line",
                "new_str": "alice_edit"
            }),
        )
        .await;
        assert!(modified_a);
        assert!(ea_out.contains("Updated shared.txt"));

        // Session B edits without re-reading -> blocked with CONCURRENT_MODIFICATION & disk intact!
        let (eb_out, modified_b) = execute_tool_dispatch(
            &env_b,
            &ToolCallSpec {
                id: "e2".into(),
                name: "edit_file".into(),
                arguments: "{}".into(),
            },
            &json!({
                "path": "shared.txt",
                "old_str": "line_3",
                "new_str": "bob_edit"
            }),
        )
        .await;
        assert!(!modified_b);
        assert!(
            eb_out.contains("CONCURRENT_MODIFICATION"),
            "Expected CONCURRENT_MODIFICATION, got: {eb_out}"
        );
        let disk_now = std::fs::read_to_string(&file_path).unwrap();
        assert!(disk_now.contains("alice_edit"));
        assert!(!disk_now.contains("bob_edit"));

        // Session B re-reads shared.txt then retries edit -> succeeds cleanly
        let (rb2, _) = execute_tool_dispatch(
            &env_b,
            &ToolCallSpec {
                id: "r3".into(),
                name: "read_file".into(),
                arguments: "{}".into(),
            },
            &json!({ "path": "shared.txt" }),
        )
        .await;
        assert!(rb2.contains("alice_edit"));

        let (eb_out2, modified_b2) = execute_tool_dispatch(
            &env_b,
            &ToolCallSpec {
                id: "e3".into(),
                name: "edit_file".into(),
                arguments: "{}".into(),
            },
            &json!({
                "path": "shared.txt",
                "old_str": "line_3",
                "new_str": "bob_edit"
            }),
        )
        .await;
        assert!(modified_b2);
        assert!(eb_out2.contains("Updated shared.txt"));
        let disk_final = std::fs::read_to_string(&file_path).unwrap();
        assert!(disk_final.contains("alice_edit"));
        assert!(disk_final.contains("bob_edit"));
    }

    #[tokio::test]
    async fn read_file_honors_session_extra_roots_and_rejects_data_dir() {
        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let attachments = data.path().join("sessions/sess_test/attachments");
        let other = data.path().join("sessions/sess_other/attachments");
        std::fs::create_dir_all(&attachments).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let attachment = attachments.join("notes.md");
        let sibling = other.join("secret.txt");
        let db = data.path().join("enterprise_agent.db");
        std::fs::write(&attachment, "# attachment body\n").unwrap();
        std::fs::write(&sibling, "other session secret\n").unwrap();
        std::fs::write(&db, "SQLite format 3\0bot-secret").unwrap();

        let mut env = make_test_env(data.path(), ws.path(), None, McpInheritance::All);
        env.extra_read_roots = vec![attachments.clone()];

        let (text, modified) = execute_tool_dispatch(
            &env,
            &ToolCallSpec {
                id: "read_att".into(),
                name: "read_file".into(),
                arguments: "{}".into(),
            },
            &json!({ "path": attachment.to_string_lossy() }),
        )
        .await;
        assert!(!modified);
        assert!(
            text.contains("attachment body"),
            "unexpected read_file output: {text}"
        );

        for denied in [&sibling, &db] {
            let (out, modified) = execute_tool_dispatch(
                &env,
                &ToolCallSpec {
                    id: "read_denied".into(),
                    name: "read_file".into(),
                    arguments: "{}".into(),
                },
                &json!({ "path": denied.to_string_lossy() }),
            )
            .await;
            assert!(!modified);
            assert!(
                out.contains("read_file error"),
                "non-whitelisted path must be rejected: {out}"
            );
            assert!(!out.contains("other session secret"));
            assert!(!out.contains("bot-secret"));
        }
    }

    #[tokio::test]
    async fn plan_mode_allows_readonly_git_query_and_blocks_mutating_shell_and_pty() {
        assert!(shell_pty::is_read_only_git_query("git status --short"));
        assert!(shell_pty::is_read_only_git_query("git log -n 5 --oneline"));
        assert!(shell_pty::is_read_only_git_query("git diff HEAD~1"));
        assert!(shell_pty::is_read_only_git_query("git branch --list"));
        assert!(!shell_pty::is_read_only_git_query("git commit -m x"));
        assert!(!shell_pty::is_read_only_git_query("git status && touch pwn"));
        assert!(!shell_pty::is_read_only_git_query("git -c core.pager=sh log"));
        assert!(!shell_pty::is_read_only_git_query("git branch rogue-branch"));

        let data = tempfile::tempdir().unwrap();
        let ws = tempfile::tempdir().unwrap();
        let init = std::process::Command::new("git")
            .args(["init", "-b", "main"])
            .current_dir(ws.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(init.status.success(), "{init:?}");

        let mut env = make_test_env(data.path(), ws.path(), None, McpInheritance::None);
        env.mode = AgentMode::Plan;
        if cfg!(target_os = "macos") {
            env.require_sandbox = true;
        }

        let (ro_out, ro_mod) = execute_single_tool(
            &env,
            &ToolCallSpec {
                id: "plan_git_status".into(),
                name: "run_shell".into(),
                arguments: json!({"command": "git status --short"}).to_string(),
            },
        )
        .await;
        assert!(!ro_mod);
        assert!(
            !ro_out.contains("BLOCKED:"),
            "Plan mode should allow read-only git status: {ro_out}"
        );

        let (mut_out, mut_mod) = execute_single_tool(
            &env,
            &ToolCallSpec {
                id: "plan_mut".into(),
                name: "run_shell".into(),
                arguments: json!({"command": "touch rogue.txt"}).to_string(),
            },
        )
        .await;
        assert!(!mut_mod);
        assert!(mut_out.contains("BLOCKED:"));
        assert!(!ws.path().join("rogue.txt").exists());

        let (pty_out, pty_mod) = execute_single_tool(
            &env,
            &ToolCallSpec {
                id: "plan_pty".into(),
                name: "pty_exec_or_open".into(),
                arguments: json!({"command": "pwd"}).to_string(),
            },
        )
        .await;
        assert!(!pty_mod);
        assert!(pty_out.contains("BLOCKED:"));
    }
}
