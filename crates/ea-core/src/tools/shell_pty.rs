use std::sync::Arc;
use std::time::Duration;

use ea_llm::ToolCallSpec;
use ea_policy::{PolicyVerdict, normalize_shell_key};
use ea_protocol::{AgentMode, ApprovalCategory, DecisionKind, EventMsg, SecurityPreset};
use ea_sandbox::git_relay::{GitPushApproval, GitPushRequest, GitRelayConfig};
use ea_sandbox::{ShellExecRequest, prepare_pty_sandbox_launch, run_sandboxed_shell_with_git};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use super::fs::acquire_raw_dir_guard;
use super::{ApprovalWaiterFn, FailureReceipt, ToolExecEnv};

/// Strictly permits read-only `git` inspection queries in Plan / Viewer mode
/// (paired with OS sandbox `read_only = true` kernel write denial).
pub fn is_read_only_git_query(command: &str) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return false;
    }
    const FORBIDDEN_CHARS: &[char] = &[
        ';', '&', '|', '`', '$', '>', '<', '\n', '\r', '\0', '(', ')', '{', '}', '\\',
    ];
    if trimmed.chars().any(|c| FORBIDDEN_CHARS.contains(&c)) {
        return false;
    }

    let Some(tokens) = split_simple_shell_tokens(trimmed) else {
        return false;
    };
    if tokens.first().map(String::as_str) != Some("git") {
        return false;
    }

    let mut idx = 1;
    while idx < tokens.len() {
        let tok = tokens[idx].as_str();
        if !tok.starts_with('-') {
            break;
        }
        if matches!(tok, "--no-pager" | "--literal-pathspecs" | "--no-optional-locks") {
            idx += 1;
            continue;
        }
        // Reject `-c`, `-C`, `--git-dir`, `--work-tree`, `--exec-path`, `--config-env`, `--upload-pack`, etc.
        return false;
    }

    let Some(subcmd) = tokens.get(idx).map(String::as_str) else {
        return false;
    };
    let rest = &tokens[idx + 1..];
    if rest.iter().any(|arg| {
        let s = arg.as_str();
        matches!(s, "--output" | "--ext-diff" | "--exec" | "-x" | "--textconv")
            || s.starts_with("--output=")
            || s.starts_with("--exec=")
    }) {
        return false;
    }

    match subcmd {
        "status" | "diff" | "log" | "show" | "rev-parse" | "ls-files" | "merge-base"
        | "shortlog" | "describe" => true,
        "branch" => {
            let mut expect_pattern_arg = false;
            for arg in rest {
                let s = arg.as_str();
                if expect_pattern_arg {
                    expect_pattern_arg = false;
                    continue;
                }
                if matches!(
                    s,
                    "--contains" | "--no-contains" | "--merged" | "--no-merged" | "--list"
                ) {
                    expect_pattern_arg = true;
                    continue;
                }
                if matches!(
                    s,
                    "-a" | "--all"
                        | "-r"
                        | "--remotes"
                        | "-v"
                        | "-vv"
                        | "--verbose"
                        | "--show-current"
                ) || s.starts_with("--format=")
                {
                    continue;
                }
                return false;
            }
            true
        }
        _ => false,
    }
}

/// Recognize a single file display for matching a later read_file receipt.
/// This never changes the shell policy, sandbox or replay protection.
pub(crate) fn displayed_file(command: &str) -> Option<String> {
    if !command.chars().all(|c| {
        c.is_alphanumeric() || matches!(c, ' ' | '\t' | '.' | '/' | '-' | '_' | '\'' | '"')
    }) {
        return None;
    }
    let tokens = split_simple_shell_tokens(command)?;
    let (program, args) = tokens.split_first()?;
    if !matches!(program.as_str(), "cat" | "/bin/cat") {
        return None;
    }
    let (file, flags) = args.split_last()?;
    if file.is_empty() || file.starts_with('-') || !flags.iter().all(|f| {
        f == "--" || f.strip_prefix('-').is_some_and(|s| {
            !s.is_empty() && s.chars().all(|c| "AbEenstTuv".contains(c))
        })
    }) {
        return None;
    }
    Some(file.clone())
}

fn split_simple_shell_tokens(input: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;

    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                in_token = true;
            }
            Some(_) => {
                cur.push(ch);
                in_token = true;
            }
            None if ch == '\'' || ch == '"' => {
                quote = Some(ch);
                in_token = true;
            }
            None if ch.is_whitespace() => {
                if in_token {
                    out.push(std::mem::take(&mut cur));
                    in_token = false;
                }
            }
            None => {
                cur.push(ch);
                in_token = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_token {
        out.push(cur);
    }
    Some(out)
}

pub(crate) async fn execute_run_shell(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
    confirmed_failure: &mut Option<FailureReceipt>,
) -> (String, bool) {
    let command = args
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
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
                speaker: env.default_speaker.clone(),
            });
            return (msg, false);
        }
        PolicyVerdict::Ask { reason } => {
            let approval_id = format!("apr_{}", Uuid::new_v4());
            super::record_approval(&approval_id);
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
                    env.policy
                        .log_human_decision(&env.session_id, "shell", command, "approve_once");
                }
                DecisionKind::AllowForSession => {
                    if env.is_group_session {
                        env.policy.log_human_decision(
                            &env.session_id,
                            "shell",
                            command,
                            "deny_group_standing_grant",
                        );
                        return (
                            "Standing session grant is disabled inside group-chat rooms; only ApproveOnce is permitted."
                                .to_string(),
                            false,
                        );
                    }
                    env.policy
                        .grant_session_shell(&normalize_shell_key(command));
                    env.policy
                        .log_human_decision(&env.session_id, "shell", command, "allow_session");
                }
                DecisionKind::Deny { reason } => {
                    let r = reason.unwrap_or_else(|| "denied by operator".to_string());
                    env.policy
                        .log_human_decision(&env.session_id, "shell", command, "deny");
                    let msg = format!("Shell command rejected by user: {r}");
                    (env.emit)(EventMsg::ToolOutputDelta {
                        call_id: call.id.clone(),
                        stream: "stderr".to_string(),
                        chunk: msg.clone(),
                        speaker: env.default_speaker.clone(),
                    });
                    return (msg, false);
                }
            }
        }
    }

    // Commands can wrap builds in arbitrary scripts. Bound all gate shells.
    let _slot = if let Some(slots) =
        ea_llm::Run::current().and_then(|run| run.heavy_test_runner_semaphore)
    {
        tokio::select! {
            biased;
            _=env.cancel.cancelled()=>return ("Tool execution failed: cancelled".into(),false),
            slot=slots.acquire_owned()=>Some(slot.expect("host build slots stay open"))
        }
    } else {
        None
    };
    let (ui_tx, mut ui_rx) = mpsc::unbounded_channel::<(String, String)>();
    let emit_clone = env.emit.clone();
    let cid = call.id.clone();
    let spk = env.default_speaker.clone();
    let pump = tokio::spawn(async move {
        while let Some((stream, chunk)) = ui_rx.recv().await {
            (emit_clone)(EventMsg::ToolOutputDelta {
                call_id: cid.clone(),
                stream,
                chunk,
                speaker: spk.clone(),
            });
        }
    });

    let _raw_guard = acquire_raw_dir_guard(env).await;
    let req = ShellExecRequest {
        call_id: call.id.clone(),
        command: command.to_string(),
        workspace_cwd: env.workspace_cwd.clone(),
        data_dir: env.data_dir.clone(),
        extra_read_dirs: env.extra_read_roots.clone(),
        timeout: Duration::from_secs(120),
        require_sandbox: env.require_sandbox,
        read_only: env.mode == AgentMode::Plan,
        sandbox_exec_override: None,
    };
    let git = git_relay_config(env);
    if let Err(reason) = super::begin_effect() {
        return (format!("BLOCKED: {reason}"), false);
    }
    let started = std::time::Instant::now();
    let res = run_sandboxed_shell_with_git(
        req,
        env.egress.as_deref(),
        Some(ui_tx),
        env.cancel.clone(),
        git,
    )
    .await;
    if let Some(run) = ea_llm::Run::current() {
        run.record_tool_time(started.elapsed());
    }
    drop(_slot);
    drop(_raw_guard);
    let _ = pump.await;

    match res {
        Ok(r) if r.exit_code != 0 || r.timed_out || r.cancelled => {
            // A normal exit gives us a receipt, not permission to replay the command.
            if !r.timed_out && !r.cancelled && (1..128).contains(&r.exit_code) {
                *confirmed_failure = Some(FailureReceipt::Returned);
            }
            (format!("run_shell error: exit {}\n{}", r.exit_code, r.llm_output), false)
        }
        Ok(r) => (r.llm_output, env.mode != AgentMode::Plan),
        Err(e) => (format!("run_shell sandbox failure: {e}"), false),
    }
}

pub(crate) fn git_relay_config(env: &ToolExecEnv) -> Option<GitRelayConfig> {
    if !env.is_team_bot {
        return None;
    }
    let account = match &env.git_relay_creds {
        Some(resolve) => resolve()?,
        None => {
            let legacy = env
                .mcp_hub
                .as_ref()?
                .gitea_git_credentials(env.agent_id.as_deref()?)?;
            super::GitRelayCreds {
                base_url: legacy.base_url,
                account_login: legacy.account_login,
                access_token: legacy.access_token,
                require_write_approval: legacy.require_write_approval,
                allowed_repos: Vec::new(),
                protected_refs: Vec::new(),
                expires_at_ms: None,
                max_pushes: None,
            }
        }
    };
    let scoped = !account.allowed_repos.is_empty();
    if scoped && env.git_push_authz.is_none() {
        return None;
    }
    let resolve = env.git_relay_creds.clone();
    let endpoint = account.base_url.clone();
    let token_digest = blake3::hash(account.access_token.as_bytes());
    let login = account.account_login.clone();
    let waiter = env.request_approval.clone();
    let push_authz = env.git_push_authz.clone();
    let require_interactive =
        account.require_write_approval || env.policy.preset() == SecurityPreset::StrictAsk;
    let approve_push: Option<GitPushApproval> = if push_authz.is_some() || require_interactive {
        Some(Arc::new(move |req: GitPushRequest| {
            let (tx, decision) = oneshot::channel();
            if scoped && !resolve.as_ref().and_then(|get| get()).is_some_and(|current| {
                current.base_url == endpoint && current.account_login == login
                    && blake3::hash(current.access_token.as_bytes()) == token_digest
                    && current.allowed_repos.iter().any(|repo| repo.eq_ignore_ascii_case(&req.repo))
            }) {
                let _ = tx.send(false);
                return decision;
            }
            if let Some(authz) = &push_authz {
                match authz(&req.repo, req.target_ref.as_deref(), req.new_sha.as_deref()) {
                    Ok(true) => {
                        let _ = tx.send(true);
                        return decision;
                    }
                    Err(_) => {
                        let _ = tx.send(false);
                        return decision;
                    }
                    Ok(false) => {
                        if scoped || !require_interactive {
                            let _ = tx.send(false);
                            return decision;
                        }
                    }
                }
            }
            let target_desc = format!(
                "{} {}",
                req.repo,
                req.target_ref.as_deref().unwrap_or("unknown-ref")
            );
            let rx = connector_approval(&waiter, "git push", &format!("@{login}"), Some(&target_desc));
            tokio::spawn(async move {
                let _ = tx.send(matches!(rx.await, Ok(DecisionKind::ApproveOnce)));
            });
            decision
        }))
    } else {
        None
    };
    Some(GitRelayConfig {
        base_url: account.base_url,
        username: account.account_login,
        token: account.access_token,
        approve_push,
        allowed_repos: account.allowed_repos,
        protected_refs: account.protected_refs,
        expires_at_ms: account.expires_at_ms,
        max_pushes: account.max_pushes,
    })
}

pub(crate) fn connector_approval(
    waiter: &ApprovalWaiterFn,
    tool: &str,
    account: &str,
    target: Option<&str>,
) -> oneshot::Receiver<DecisionKind> {
    let detail = json!({"tool": tool, "account": account, "target": target}).to_string();
    waiter(
        format!("apr_{}", Uuid::new_v4()),
        ApprovalCategory::ConnectorWrite,
        format!("Approve external action: {tool}"),
        detail,
        tool.to_owned(),
    )
}

async fn check_shell_policy_gate(
    env: &ToolExecEnv,
    call_id: &str,
    command: &str,
) -> Option<String> {
    match env.policy.evaluate_shell(&env.session_id, command) {
        PolicyVerdict::Allow => None,
        PolicyVerdict::Deny { reason } => Some(format!("DENIED by Sentinel Policy: {reason}")),
        PolicyVerdict::Ask { reason } => {
            let approval_id = format!("apr_{}", Uuid::new_v4());
            let rx = (env.request_approval)(
                approval_id,
                ApprovalCategory::ShellCommand,
                "Approve interactive PTY command".to_string(),
                reason,
                command.to_string(),
            );
            let decision = tokio::select! {
                res = rx => res.unwrap_or(DecisionKind::Deny { reason: Some("approval channel closed".into()) }),
                _ = env.cancel.cancelled() => DecisionKind::Deny { reason: Some("turn interrupted".into()) },
            };
            match decision {
                DecisionKind::ApproveOnce => {
                    env.policy.log_human_decision(
                        &env.session_id,
                        "pty_shell",
                        command,
                        "approve_once",
                    );
                    None
                }
                DecisionKind::AllowForSession => {
                    if env.is_group_session {
                        env.policy.log_human_decision(
                            &env.session_id,
                            "pty_shell",
                            command,
                            "deny_group_standing_grant",
                        );
                        return Some(format!(
                            "PTY command ({call_id}) refused: AllowForSession is disabled in group-chat rooms."
                        ));
                    }
                    env.policy
                        .grant_session_shell(&normalize_shell_key(command));
                    env.policy.log_human_decision(
                        &env.session_id,
                        "pty_shell",
                        command,
                        "allow_session",
                    );
                    None
                }
                DecisionKind::Deny { reason } => {
                    let r = reason.unwrap_or_else(|| "denied by operator".to_string());
                    env.policy
                        .log_human_decision(&env.session_id, "pty_shell", command, "deny");
                    Some(format!("PTY command rejected by user ({call_id}): {r}"))
                }
            }
        }
    }
}

pub(crate) async fn execute_pty_exec_or_open(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    let pty_id = args.get("pty_id").and_then(|v| v.as_str());
    let command = args.get("command").and_then(|v| v.as_str()).map(str::trim);
    let cols = args.get("cols").and_then(|v| v.as_u64()).unwrap_or(120) as u16;
    let rows = args.get("rows").and_then(|v| v.as_u64()).unwrap_or(36) as u16;

    if let Some(cmd) = command.filter(|s| !s.is_empty())
        && let Some(deny) = check_shell_policy_gate(env, &call.id, cmd).await
    {
        return (deny, false);
    }

    let is_existing_pty = pty_id.is_some_and(|id| env.pty_manager.has_session(id));
    let sandbox_launch = if !is_existing_pty {
        match prepare_pty_sandbox_launch(
            command,
            &env.workspace_cwd,
            &env.data_dir,
            &env.extra_read_roots,
            env.egress.as_deref(),
            env.require_sandbox,
        )
        .await
        {
            Ok(launch) => Some(launch),
            Err(e) => return (format!("pty_exec_or_open sandbox failure: {e}"), false),
        }
    } else {
        None
    };

    match env
        .pty_manager
        .exec_or_open(
            pty_id,
            command,
            &env.workspace_cwd,
            cols,
            rows,
            sandbox_launch.as_ref(),
            env.require_sandbox,
        )
        .await
    {
        Ok((id, snap, created)) => {
            (env.emit)(EventMsg::ToolOutputDelta {
                call_id: call.id.clone(),
                stream: "stdout".to_string(),
                chunk: snap.chars().take(1500).collect(),
                speaker: env.default_speaker.clone(),
            });
            (
                format!("pty_id={id} (created={created})\n{snap}"),
                command.is_some(),
            )
        }
        Err(e) => (format!("pty_exec_or_open error: {e}"), false),
    }
}

pub(crate) async fn execute_pty_send_input(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    let pty_id = args.get("pty_id").and_then(|v| v.as_str()).unwrap_or("");
    let input = args.get("input").and_then(|v| v.as_str()).unwrap_or("");
    let use_key = args
        .get("use_key_notation")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let append_nl = args
        .get("append_newline")
        .and_then(|v| v.as_bool())
        .unwrap_or(!use_key);

    if !use_key
        && !input.trim().is_empty()
        && let Some(deny) = check_shell_policy_gate(env, &call.id, input.trim()).await
    {
        return (deny, false);
    }

    match env
        .pty_manager
        .send_input(pty_id, input, append_nl, use_key)
        .await
    {
        Ok(snap) => {
            (env.emit)(EventMsg::ToolOutputDelta {
                call_id: call.id.clone(),
                stream: "stdout".to_string(),
                chunk: snap.chars().take(1500).collect(),
                speaker: env.default_speaker.clone(),
            });
            (snap, true)
        }
        Err(e) => (format!("pty_send_input error: {e}"), false),
    }
}

pub(crate) async fn execute_pty_snapshot(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let pty_id = args.get("pty_id").and_then(|v| v.as_str()).unwrap_or("");
    let max_lines = args.get("max_lines").and_then(|v| v.as_u64()).unwrap_or(120) as usize;
    match env.pty_manager.snapshot(pty_id, max_lines).await {
        Ok(snap) => (snap, false),
        Err(e) => (format!("pty_snapshot error: {e}"), false),
    }
}

pub(crate) fn execute_pty_kill(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let pty_id = args.get("pty_id").and_then(|v| v.as_str()).unwrap_or("");
    let killed = env.pty_manager.kill(pty_id);
    (format!("PTY `{pty_id}` killed={killed}."), false)
}
