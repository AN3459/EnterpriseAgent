use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ea_extensions::{HookEvent, HookManager, HookOutcome, MemoryStore, SkillRegistry};
use ea_llm::{LlmClient, LlmMessage, ToolCallSpec};
use ea_mcp::McpHub;
use ea_policy::{PolicyVerdict, SentinelPolicy, normalize_shell_key};
use ea_protocol::{
    AgentMode, ApprovalCategory, DecisionKind, EventMsg, MemoryScope, ProviderConfig,
    RoutineTrigger, SecurityPreset,
};
use ea_sandbox::ShellExecRequest;
use ea_sandbox::egress::EgressProxyBridge;
use ea_sandbox::seatbelt::run_sandboxed_shell;
use ea_scheduler::RoutineScheduler;
use ea_workspace::checkpoint::WorktreeGuard;
use regex::Regex;
use serde_json::{Value, json};
use tokio::sync::{RwLock, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::context::{STATIC_SYSTEM_PROMPT, static_tool_definitions};

pub type EmitFn = Arc<dyn Fn(EventMsg) + Send + Sync>;
pub type ApprovalWaiterFn = Arc<
    dyn Fn(String, ApprovalCategory, String, String, String) -> oneshot::Receiver<DecisionKind>
        + Send
        + Sync,
>;

pub struct ToolExecEnv {
    pub session_id: String,
    pub agent_id: Option<String>,
    pub caller_id: Option<String>,
    pub workspace_cwd: PathBuf,
    pub data_dir: PathBuf,
    pub mode: AgentMode,
    pub policy: Arc<SentinelPolicy>,
    pub egress: Option<Arc<EgressProxyBridge>>,
    pub allow_private_egress_ips: bool,
    pub mcp_hub: Option<Arc<McpHub>>,
    pub memory_store: Option<Arc<MemoryStore>>,
    pub hooks: Option<Arc<HookManager>>,
    pub scheduler: Option<Arc<RoutineScheduler>>,
    pub llm: Arc<dyn LlmClient>,
    pub provider: ProviderConfig,
    pub emit: EmitFn,
    pub request_approval: ApprovalWaiterFn,
    pub cancel: CancellationToken,
}

pub fn is_mutating_tool(name: &str) -> bool {
    matches!(
        name,
        "edit_file" | "apply_patch" | "run_shell" | "memory_save" | "save_skill" | "schedule_routine"
    ) || name.starts_with("mcp__")
}

pub fn summarize_args(args: &Value) -> String {
    if let Some(cmd) = args.get("command").and_then(|v| v.as_str()) {
        return cmd.chars().take(120).collect();
    }
    if let Some(u) = args.get("url").and_then(|v| v.as_str()) {
        return u.chars().take(120).collect();
    }
    if let Some(k) = args.get("key").and_then(|v| v.as_str()) {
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
    String::new()
}

pub async fn execute_tool_batch(
    env: Arc<ToolExecEnv>,
    calls: Vec<ToolCallSpec>,
) -> Vec<(ToolCallSpec, String, bool)> {
    let gate = Arc::new(RwLock::new(()));
    let futs = calls.into_iter().map(|call| {
        let env = env.clone();
        let gate = gate.clone();
        async move {
            let mutating = is_mutating_tool(&call.name);
            let _read_guard;
            let _write_guard;
            if mutating {
                _write_guard = gate.write().await;
            } else {
                _read_guard = gate.read().await;
            }
            let (output, modified_files) = execute_single_tool(&env, &call).await;
            (call, output, modified_files)
        }
    });

    futures::future::join_all(futs).await
}

async fn execute_single_tool(env: &ToolExecEnv, call: &ToolCallSpec) -> (String, bool) {
    let args: Value = match serde_json::from_str(&call.arguments) {
        Ok(v) => v,
        Err(e) => return (format!("Invalid JSON arguments for `{}`: {e}", call.name), false),
    };

    let mutating = is_mutating_tool(&call.name);
    (env.emit)(EventMsg::ToolCallStarted {
        call_id: call.id.clone(),
        tool_name: call.name.clone(),
        args_summary: summarize_args(&args),
        is_mutating: mutating,
    });

    if env.mode == AgentMode::Plan && mutating {
        let msg = format!(
            "BLOCKED: Session is in read-only Plan Mode (`{}` is disabled). Inspect files read-only or instruct the user to switch to Execute Mode.",
            call.name
        );
        (env.emit)(EventMsg::ToolOutputDelta {
            call_id: call.id.clone(),
            stream: "stderr".to_string(),
            chunk: msg.clone(),
        });
        return (msg, false);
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
            });
            return (msg, false);
        }
    }

    let (result_text, modified) = execute_tool_dispatch(env, call, &args).await;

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

async fn execute_tool_dispatch(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    match call.name.as_str() {
        "read_file" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let start = args.get("start_line").and_then(|v| v.as_u64()).map(|n| n as usize);
            let end = args.get("end_line").and_then(|v| v.as_u64()).map(|n| n as usize);
            match ea_workspace::fs_tools::read_file_lines(&env.workspace_cwd, path, start, end) {
                Ok(text) => (text, false),
                Err(e) => (format!("read_file error: {e}"), false),
            }
        }
        "list_dir" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            match ea_workspace::fs_tools::list_dir_tree(&env.workspace_cwd, path, 200) {
                Ok(text) => {
                    (env.emit)(EventMsg::ToolOutputDelta {
                        call_id: call.id.clone(),
                        stream: "stdout".to_string(),
                        chunk: text.chars().take(1500).collect(),
                    });
                    (text, false)
                }
                Err(e) => (format!("list_dir error: {e}"), false),
            }
        }
        "search_files" => {
            let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
            let subpath = args.get("subpath").and_then(|v| v.as_str());
            match ea_workspace::fs_tools::search_files(&env.workspace_cwd, pattern, subpath, 100) {
                Ok(text) => (text, false),
                Err(e) => (format!("search_files error: {e}"), false),
            }
        }
        "edit_file" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            let old_str = args.get("old_str").and_then(|v| v.as_str()).unwrap_or("");
            let new_str = args.get("new_str").and_then(|v| v.as_str()).unwrap_or("");

            if let Some(deny_msg) = ensure_write_permitted(env, &call.id, path).await {
                return (deny_msg, false);
            }

            match ea_workspace::fs_tools::edit_file_exact(&env.workspace_cwd, path, old_str, new_str) {
                Ok((rel, diff)) => {
                    (env.emit)(EventMsg::FileDiffApplied {
                        call_id: call.id.clone(),
                        path: rel.clone(),
                        unified_diff: diff,
                    });
                    (format!("Updated {rel} successfully."), true)
                }
                Err(e) => (format!("edit_file error: {e}"), false),
            }
        }
        "apply_patch" => {
            let patch = args.get("patch").and_then(|v| v.as_str()).unwrap_or("");
            if let Some(deny_msg) = ensure_write_permitted(env, &call.id, "apply_patch").await {
                return (deny_msg, false);
            }

            match ea_workspace::patch::apply_patch(&env.workspace_cwd, patch) {
                Ok(diffs) => {
                    let mut summary = Vec::new();
                    for d in diffs {
                        summary.push(d.path.clone());
                        (env.emit)(EventMsg::FileDiffApplied {
                            call_id: call.id.clone(),
                            path: d.path,
                            unified_diff: d.unified_diff,
                        });
                    }
                    (format!("Applied patch to: {}", summary.join(", ")), true)
                }
                Err(e) => (format!("apply_patch failed: {e}"), false),
            }
        }
        "run_shell" => {
            let command = args.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
            if command.is_empty() {
                return ("run_shell error: empty command".to_string(), false);
            }

            match env.policy.evaluate_shell(&env.session_id, command) {
                PolicyVerdict::Allow => {}
                PolicyVerdict::Deny { reason } => {
                    let msg = format!("DENIED by Sentinel Policy: {reason}");
                    (env.emit)(EventMsg::ToolOutputDelta {
                        call_id: call.id.clone(),
                        stream: "stderr".to_string(),
                        chunk: msg.clone(),
                    });
                    return (msg, false);
                }
                PolicyVerdict::Ask { reason } => {
                    let approval_id = format!("apr_{}", Uuid::new_v4());
                    let rx = (env.request_approval)(
                        approval_id.clone(),
                        ApprovalCategory::ShellCommand,
                        "Approve sandboxed shell command".to_string(),
                        reason,
                        command.to_string(),
                    );
                    let decision = tokio::select! {
                        res = rx => res.unwrap_or(DecisionKind::Deny { reason: Some("approval channel closed".into()) }),
                        _ = env.cancel.cancelled() => DecisionKind::Deny { reason: Some("turn interrupted".into()) },
                    };
                    match decision {
                        DecisionKind::ApproveOnce => {
                            env.policy.log_human_decision(&env.session_id, "shell", command, "approve_once");
                        }
                        DecisionKind::AllowForSession => {
                            env.policy.grant_session_shell(&normalize_shell_key(command));
                            env.policy.log_human_decision(&env.session_id, "shell", command, "allow_session");
                        }
                        DecisionKind::Deny { reason } => {
                            let r = reason.unwrap_or_else(|| "denied by operator".to_string());
                            env.policy.log_human_decision(&env.session_id, "shell", command, "deny");
                            let msg = format!("Shell command rejected by user: {r}");
                            (env.emit)(EventMsg::ToolOutputDelta {
                                call_id: call.id.clone(),
                                stream: "stderr".to_string(),
                                chunk: msg.clone(),
                            });
                            return (msg, false);
                        }
                    }
                }
            }

            let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<(String, String)>();
            let emit_clone = env.emit.clone();
            let cid = call.id.clone();
            let pump = tokio::spawn(async move {
                while let Some((stream, chunk)) = ui_rx.recv().await {
                    (emit_clone)(EventMsg::ToolOutputDelta {
                        call_id: cid.clone(),
                        stream,
                        chunk,
                    });
                }
            });

            let req = ShellExecRequest {
                call_id: call.id.clone(),
                command: command.to_string(),
                workspace_cwd: env.workspace_cwd.clone(),
                data_dir: env.data_dir.clone(),
                timeout: Duration::from_secs(120),
            };
            let res = run_sandboxed_shell(req, env.egress.as_deref(), Some(ui_tx), env.cancel.clone()).await;
            let _ = pump.await;

            match res {
                Ok(r) => (r.llm_output, true),
                Err(e) => (format!("run_shell sandbox failure: {e}"), false),
            }
        }
        "spawn_subagent" => {
            let role = args.get("role").and_then(|v| v.as_str()).unwrap_or("Worker");
            let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
            let isolation = args.get("isolation").and_then(|v| v.as_str()).unwrap_or("readonly");
            run_subagent(env, role, prompt, isolation).await
        }
        "web_fetch" => {
            let url_str = args.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
            let max_chars = args
                .get("max_chars")
                .and_then(|v| v.as_u64())
                .unwrap_or(12_000) as usize;
            let text = execute_web_fetch(env, &call.id, url_str, max_chars).await;
            (text, false)
        }
        "memory_save" => {
            let Some(mem) = &env.memory_store else {
                return ("Memory store unavailable.".to_string(), false);
            };
            let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("").trim();
            let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("").trim();
            if key.is_empty() || content.is_empty() {
                return ("memory_save error: key and content are required".to_string(), false);
            }
            let scope = match args.get("scope").and_then(|v| v.as_str()) {
                Some("global") => MemoryScope::Global,
                Some("agent") => MemoryScope::Agent,
                _ => MemoryScope::Workspace,
            };
            let tags: Vec<String> = args
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            match mem.upsert_with_agent(
                scope,
                Some(&env.workspace_cwd),
                env.agent_id.as_deref(),
                env.caller_id.as_deref(),
                key,
                content,
                tags,
            ) {
                Ok(rec) => (format!("Saved memory `{}` (scope={:?}).", rec.key, rec.scope), false),
                Err(e) => (format!("memory_save error: {e}"), false),
            }
        }
        "memory_search" => {
            let Some(mem) = &env.memory_store else {
                return ("Memory store unavailable.".to_string(), false);
            };
            let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            match mem.search(query, Some(&env.workspace_cwd), 15) {
                Ok(list) if list.is_empty() => ("No matching memories found.".to_string(), false),
                Ok(list) => {
                    let out = list
                        .into_iter()
                        .map(|m| format!("[{:?}] `{}`: {}", m.scope, m.key, m.content))
                        .collect::<Vec<_>>()
                        .join("\n");
                    (out, false)
                }
                Err(e) => (format!("memory_search error: {e}"), false),
            }
        }
        "scan_oss_vulnerabilities" => {
            let subpath = args.get("subpath").and_then(|v| v.as_str());
            let offline_only = args
                .get("offline_only")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            match crate::vuln_scan::scan_workspace_oss_vulnerabilities(
                &env.workspace_cwd,
                subpath,
                offline_only,
            )
            .await
            {
                Ok(report) => {
                    let text = crate::vuln_scan::format_vuln_report_for_llm(&report);
                    (env.emit)(EventMsg::ToolOutputDelta {
                        call_id: call.id.clone(),
                        stream: "stdout".to_string(),
                        chunk: text.chars().take(2000).collect(),
                    });
                    (text, false)
                }
                Err(e) => (format!("scan_oss_vulnerabilities error: {e}"), false),
            }
        }
        "activate_skill" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            match SkillRegistry::get_skill(&env.data_dir, Some(&env.workspace_cwd), name) {
                Some(skill) => (
                    format!(
                        "# Skill: {} ({})\n{}\n\n{}",
                        skill.name, skill.path, skill.description, skill.instructions
                    ),
                    false,
                ),
                None => (format!("Skill not found: {name}"), false),
            }
        }
        "save_skill" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let desc = args.get("description").and_then(|v| v.as_str()).unwrap_or("");
            let inst = args.get("instructions").and_then(|v| v.as_str()).unwrap_or("");
            match SkillRegistry::save_skill(&env.data_dir, name, desc, inst) {
                Ok(sk) => (format!("Saved reusable skill `{}` at {}", sk.name, sk.path), false),
                Err(e) => (format!("save_skill error: {e}"), false),
            }
        }
        "schedule_routine" => {
            let Some(sched) = &env.scheduler else {
                return ("Routine scheduler unavailable.".to_string(), false);
            };
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("Routine").to_string();
            let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let mode = match args.get("mode").and_then(|v| v.as_str()) {
                Some("plan") => AgentMode::Plan,
                _ => AgentMode::Execute,
            };
            let trigger = match args.get("trigger_kind").and_then(|v| v.as_str()).unwrap_or("webhook") {
                "cron" => {
                    let expr = args.get("cron_expr").and_then(|v| v.as_str()).unwrap_or("0 * * * *");
                    RoutineTrigger::Cron { expr: expr.to_string() }
                }
                "interval" => {
                    let secs = args.get("interval_seconds").and_then(|v| v.as_u64()).unwrap_or(3600);
                    RoutineTrigger::Interval { seconds: secs }
                }
                _ => RoutineTrigger::Webhook,
            };
            match sched.create_with_agent(
                name,
                env.workspace_cwd.clone(),
                prompt,
                mode,
                trigger,
                true,
                env.agent_id.clone(),
                env.caller_id.clone(),
            ) {
                Ok(rec) => (
                    format!(
                        "Scheduled routine `{}` (id={}, next_run_ms={:?}, webhook_secret={}).",
                        rec.name, rec.id, rec.next_run_ms, rec.webhook_secret
                    ),
                    false,
                ),
                Err(e) => (format!("schedule_routine error: {e}"), false),
            }
        }
        "list_routines" => {
            let Some(sched) = &env.scheduler else {
                return ("Routine scheduler unavailable.".to_string(), false);
            };
            match sched.list() {
                Ok(items) if items.is_empty() => ("No routines configured.".to_string(), false),
                Ok(items) => {
                    let lines = items
                        .into_iter()
                        .map(|r| {
                            format!(
                                "- {} [{}]: trigger={:?}, enabled={}, last_status={:?}",
                                r.id, r.name, r.trigger, r.enabled, r.last_status
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    (lines, false)
                }
                Err(e) => (format!("list_routines error: {e}"), false),
            }
        }
        mcp_name if mcp_name.starts_with("mcp__") => {
            let Some(hub) = &env.mcp_hub else {
                return ("MCP Hub unavailable.".to_string(), false);
            };
            match hub.call_tool(mcp_name, args.clone()).await {
                Ok(text) => {
                    (env.emit)(EventMsg::ToolOutputDelta {
                        call_id: call.id.clone(),
                        stream: "stdout".to_string(),
                        chunk: text.chars().take(1500).collect(),
                    });
                    (text, false)
                }
                Err(e) => (format!("MCP tool `{mcp_name}` error: {e}"), false),
            }
        }
        other => (format!("Unknown tool: {other}"), false),
    }
}

async fn execute_web_fetch(
    env: &ToolExecEnv,
    call_id: &str,
    url_str: &str,
    max_chars: usize,
) -> String {
    let parsed = match url::Url::parse(url_str) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => u,
        _ => return format!("web_fetch error: invalid http/https URL `{url_str}`"),
    };
    let Some(host) = parsed.host_str() else {
        return "web_fetch error: URL has no host".to_string();
    };
    let port = parsed.port_or_known_default().unwrap_or(443);

    if env.policy.preset() != SecurityPreset::FullAuto && !env.policy.is_egress_allowed(host) {
        let approval_id = format!("apr_{}", Uuid::new_v4());
        let rx = (env.request_approval)(
            approval_id,
            ApprovalCategory::NetworkEgress,
            format!("Allow web_fetch to {host}"),
            "Requested outbound HTTP fetch to domain outside global allowlist.".to_string(),
            host.to_string(),
        );
        let decision = tokio::select! {
            res = rx => res.unwrap_or(DecisionKind::Deny { reason: None }),
            _ = env.cancel.cancelled() => DecisionKind::Deny { reason: Some("interrupted".into()) },
        };
        match decision {
            DecisionKind::ApproveOnce => {
                env.policy.log_human_decision(&env.session_id, "web_fetch", host, "approve_once");
            }
            DecisionKind::AllowForSession => {
                env.policy.grant_session_egress(host);
                env.policy.log_human_decision(&env.session_id, "web_fetch", host, "allow_session");
            }
            DecisionKind::Deny { reason } => {
                env.policy.log_human_decision(&env.session_id, "web_fetch", host, "deny");
                return format!(
                    "web_fetch denied by user ({}): {}",
                    call_id,
                    reason.unwrap_or_else(|| "rejected".into())
                );
            }
        }
    }

    if !env.allow_private_egress_ips
        && let Ok(addrs) = (host, port).to_socket_addrs()
        && addrs.into_iter().any(|sa| is_private_ip_addr(sa.ip()))
    {
        return format!(
            "web_fetch SSRF protection: `{host}` resolves to private/loopback IP (enable allow_private_egress_ips if LAN target is intended)"
        );
    }

    let Ok(client) = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .build()
    else {
        return "web_fetch error: failed to construct HTTP client".to_string();
    };

    let resp = match client
        .get(parsed)
        .header("User-Agent", "EnterpriseAgent/0.1")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return format!("web_fetch request error: {e}"),
    };

    let status = resp.status();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    let body = match resp.text().await {
        Ok(t) => t,
        Err(e) => return format!("web_fetch read error: {e}"),
    };
    let clean = if content_type.contains("html") {
        strip_html_to_text(&body)
    } else {
        body
    };
    let clipped: String = clean.chars().take(max_chars.max(500)).collect();
    format!("HTTP {status}\n{clipped}")
}

fn is_private_ip_addr(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
        }
        std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified(),
    }
}

fn strip_html_to_text(html: &str) -> String {
    let re_script = Regex::new(r"(?is)<(script|style)[^>]*>.*?</(script|style)>").unwrap();
    let without_scripts = re_script.replace_all(html, " ");
    let re_tags = Regex::new(r"(?s)<[^>]+>").unwrap();
    let plain = re_tags.replace_all(&without_scripts, " ");
    let re_ws = Regex::new(r"[ \t\r\n]+").unwrap();
    re_ws.replace_all(&plain, " ").trim().to_string()
}

async fn ensure_write_permitted(env: &ToolExecEnv, call_id: &str, target: &str) -> Option<String> {
    match env.policy.evaluate_file_write(&env.session_id, target) {
        PolicyVerdict::Allow => None,
        PolicyVerdict::Deny { reason } => Some(format!("DENIED by Sentinel Policy: {reason}")),
        PolicyVerdict::Ask { reason } => {
            let approval_id = format!("apr_{}", Uuid::new_v4());
            let rx = (env.request_approval)(
                approval_id,
                ApprovalCategory::FileWrite,
                format!("Approve file edit: {target}"),
                reason,
                target.to_string(),
            );
            let decision = tokio::select! {
                res = rx => res.unwrap_or(DecisionKind::Deny { reason: None }),
                _ = env.cancel.cancelled() => DecisionKind::Deny { reason: Some("interrupted".into()) },
            };
            match decision {
                DecisionKind::ApproveOnce => {
                    env.policy.log_human_decision(&env.session_id, "file_write", target, "approve_once");
                    None
                }
                DecisionKind::AllowForSession => {
                    env.policy.grant_session_write("*");
                    env.policy.log_human_decision(&env.session_id, "file_write", target, "allow_session");
                    None
                }
                DecisionKind::Deny { reason } => {
                    env.policy.log_human_decision(&env.session_id, "file_write", target, "deny");
                    let msg = format!(
                        "File modification `{target}` ({call_id}) denied by user: {}",
                        reason.unwrap_or_else(|| "rejected".into())
                    );
                    Some(msg)
                }
            }
        }
    }
}

async fn run_subagent(
    env: &ToolExecEnv,
    role: &str,
    prompt: &str,
    isolation: &str,
) -> (String, bool) {
    let sub_id = format!("sub_{}", &Uuid::new_v4().to_string()[..8]);
    (env.emit)(EventMsg::SubagentUpdate {
        subagent_id: sub_id.clone(),
        role: role.to_string(),
        status: "running".to_string(),
        summary: None,
    });

    let use_worktree = isolation == "worktree" && env.mode == AgentMode::Execute;
    let guard_opt = if use_worktree {
        WorktreeGuard::create(&env.workspace_cwd, &env.data_dir).ok()
    } else {
        None
    };
    let sub_cwd: PathBuf = guard_opt
        .as_ref()
        .map(|g| g.path.clone())
        .unwrap_or_else(|| env.workspace_cwd.clone());

    let tools: Vec<_> = static_tool_definitions()
        .into_iter()
        .filter(|t| {
            if use_worktree {
                t.name != "spawn_subagent" && t.name != "run_shell"
            } else {
                matches!(t.name.as_str(), "read_file" | "list_dir" | "search_files")
            }
        })
        .collect();

    let mut msgs = vec![
        LlmMessage::System {
            content: format!("{STATIC_SYSTEM_PROMPT}\nYou are subagent `{role}`. Stay concise and return only verified findings."),
        },
        LlmMessage::User {
            content: format!("Subagent workspace: {}\nTask: {prompt}", sub_cwd.display()),
        },
    ];

    let mut final_text = String::new();
    for _step in 0..8 {
        let (tx, _rx) = mpsc::unbounded_channel();
        let Ok(resp) = env
            .llm
            .complete_streaming(&env.provider, &msgs, &tools, tx, env.cancel.clone())
            .await
        else {
            break;
        };
        let calls = resp.tool_calls.clone();
        msgs.push(LlmMessage::Assistant {
            content: resp.content.clone(),
            reasoning_content: resp.reasoning_content,
            tool_calls: calls.clone(),
        });
        if calls.is_empty() {
            final_text = resp.content;
            break;
        }
        for c in calls {
            let out = run_subagent_tool(&sub_cwd, use_worktree, &c);
            msgs.push(LlmMessage::Tool {
                tool_call_id: c.id,
                name: c.name,
                content: out,
            });
        }
    }

    if final_text.is_empty() {
        final_text = "Subagent finished without a final text summary.".to_string();
    }

    (env.emit)(EventMsg::SubagentUpdate {
        subagent_id: sub_id,
        role: role.to_string(),
        status: "completed".to_string(),
        summary: Some(final_text.chars().take(240).collect()),
    });

    (final_text, false)
}

fn run_subagent_tool(cwd: &Path, allow_write: bool, call: &ToolCallSpec) -> String {
    let args: Value = serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
    match call.name.as_str() {
        "read_file" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
            ea_workspace::fs_tools::read_file_lines(cwd, path, None, None)
                .unwrap_or_else(|e| format!("error: {e}"))
        }
        "list_dir" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            ea_workspace::fs_tools::list_dir_tree(cwd, path, 100)
                .unwrap_or_else(|e| format!("error: {e}"))
        }
        "search_files" => {
            let pat = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
            ea_workspace::fs_tools::search_files(cwd, pat, None, 50)
                .unwrap_or_else(|e| format!("error: {e}"))
        }
        "apply_patch" if allow_write => {
            let patch = args.get("patch").and_then(|v| v.as_str()).unwrap_or("");
            match ea_workspace::patch::apply_patch(cwd, patch) {
                Ok(diffs) => format!("Worktree patched {} files.", diffs.len()),
                Err(e) => format!("patch error: {e}"),
            }
        }
        other => format!("Tool `{other}` not allowed in subagent"),
    }
}
