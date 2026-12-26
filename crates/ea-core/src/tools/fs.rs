use std::net::ToSocketAddrs;
use std::path::Path;
use std::time::Duration;

use ea_llm::ToolCallSpec;
use ea_policy::PolicyVerdict;
use ea_protocol::{ApprovalCategory, DecisionKind, EventMsg, SecurityPreset};
use regex::Regex;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::repo_ledger::RepoTaskLedger;

use super::{FailureReceipt, ToolExecEnv};

pub(crate) async fn execute_deliver_file(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let result = async {
        let raw = args["path"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("Provide a workspace path"))?;
        let path = ea_workspace::resolve_workspace_path(&env.workspace_cwd, raw, false)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow::anyhow!("Invalid filename"))?
            .to_owned();
        let data = env.data_dir.clone();
        let sid = env.session_id.clone();
        let attachment = tokio::task::spawn_blocking(move || {
            crate::attachments::store_file(&data, &sid, &path, &name, None)
        })
        .await??;
        let label = args["label"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(160).collect::<String>());
        (env.emit)(EventMsg::AssistantAttachmentDelivered {
            attachment: attachment.clone(),
            label,
            speaker: env.default_speaker.clone(),
        });
        Ok::<_, anyhow::Error>(json!({
            "attachment_id": attachment.attachment_id,
            "filename": attachment.filename
        }))
    }
    .await;
    (
        result
            .map(|json| json.to_string())
            .unwrap_or_else(|e| format!("File delivery failed: {e}")),
        false,
    )
}

pub(crate) async fn execute_read_file(
    env: &ToolExecEnv,
    args: &Value,
    failure: &mut Option<FailureReceipt>,
) -> (String, bool) {
    let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
    if let Some(key)=path.strip_prefix("context://"){
        let dir=env.data_dir.join("sessions").join(&env.session_id);
        return (crate::context_planner::page(&dir,key).unwrap_or_else(|_|"Error: context_page_unavailable".into()),false)
    }
    let start = args
        .get("start_line")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let end = args
        .get("end_line")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let trimmed_rel = path.trim().trim_start_matches("./");
    if trimmed_rel.starts_with("shared/")
        && let Some(router) = &env.bot_router
        && (env.is_team_bot || env.agent_id.is_some() || !env.workspace_cwd.join(trimmed_rel).exists())
    {
        let Some(caller_principal) = env.caller_id.as_deref().filter(|s| !s.trim().is_empty())
        else {
            return (
                "read_file error: missing caller identity for shared/ artifact".to_string(),
                false,
            );
        };
        let req = crate::bot_router::SharedReadRequest {
            session_id: env.session_id.clone(),
            agent_id: env.agent_id.clone(),
            caller_principal_id: caller_principal.to_string(),
            logical_path: trimmed_rel.to_string(),
            version: args.get("version").and_then(|v| v.as_i64()),
            conversation_id: args
                .get("conversation_id")
                .and_then(|v| v.as_str())
                .map(ToString::to_string),
            start_line: start,
            end_line: end,
        };
        return match router.shared_read(req).await {
            Ok(resp) => (
                serde_json::to_string_pretty(&resp).unwrap_or(resp.content),
                false,
            ),
            Err(e) => (format!("read_file error: {e}"), false),
        };
    }
    match ea_workspace::fs_tools::read_file_lines_with_roots(
        &env.workspace_cwd,
        &env.extra_read_roots,
        path,
        start,
        end,
    ) {
        Ok(text) => {
            if let Ok(full) = ea_workspace::resolve_readable_path(
                &env.workspace_cwd,
                &env.extra_read_roots,
                path,
            ) && let Ok(bytes) = std::fs::read(&full)
            {
                env.read_file_hashes
                    .insert(full, Some(content_blake3_u64(&bytes)));
            }
            (text, false)
        }
        Err(e) => {
            if let ea_workspace::WorkspaceError::Io(io) = &e
                && io.kind() == std::io::ErrorKind::NotFound
                && let Ok(full) = ea_workspace::resolve_workspace_path(&env.workspace_cwd, path, false)
                && std::fs::symlink_metadata(&full)
                    .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
            {
                // Record absence, not a missing guard. A concurrent re-creation
                // must still fail the pre-write comparison.
                env.read_file_hashes.insert(full, None);
                *failure = Some(FailureReceipt::MissingFile);
            }
            (format!("read_file error: {e}"), false)
        }
    }
}

pub(crate) fn execute_list_dir(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
) -> (String, bool) {
    let path = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
    match ea_workspace::fs_tools::list_dir_tree(&env.workspace_cwd, path, 200) {
        Ok(text) => {
            (env.emit)(EventMsg::ToolOutputDelta {
                call_id: call.id.clone(),
                stream: "stdout".to_string(),
                chunk: text.chars().take(1500).collect(),
                speaker: env.default_speaker.clone(),
            });
            (text, false)
        }
        Err(e) => (format!("list_dir error: {e}"), false),
    }
}

pub(crate) fn execute_search_files(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
    let subpath = args.get("subpath").and_then(|v| v.as_str());
    match ea_workspace::fs_tools::search_files(&env.workspace_cwd, pattern, subpath, 100) {
        Ok(text) => (text, false),
        Err(e) => (format!("search_files error: {e}"), false),
    }
}

pub(crate) fn execute_code_graph_search(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("definitions")
        .trim();
    if action == "repo_status" {
        let summary = ea_workspace::code_graph::inspect_repo_status_budgeted(&env.workspace_cwd);
        return (
            serde_json::to_string_pretty(&summary).unwrap_or_else(|e| e.to_string()),
            false,
        );
    }
    let graph = match ea_workspace::code_graph::WorkspaceCodeGraph::build(&env.workspace_cwd) {
        Ok(g) => g,
        Err(e) => return (format!("code_graph_search index error: {e}"), false),
    };
    match action {
        "definitions" => {
            let symbol = args.get("symbol").and_then(|v| v.as_str()).unwrap_or("").trim();
            if symbol.is_empty() {
                return ("code_graph_search error: `symbol` is required for `definitions`".to_string(), false);
            }
            let hits = graph.find_definitions(symbol);
            (
                serde_json::to_string_pretty(&json!({
                    "action": "definitions",
                    "symbol": symbol,
                    "hits": hits,
                }))
                .unwrap_or_default(),
                false,
            )
        }
        "references" => {
            let symbol = args.get("symbol").and_then(|v| v.as_str()).unwrap_or("").trim();
            if symbol.is_empty() {
                return ("code_graph_search error: `symbol` is required for `references`".to_string(), false);
            }
            let hits = graph.find_references(symbol);
            (
                serde_json::to_string_pretty(&json!({
                    "action": "references",
                    "symbol": symbol,
                    "hits": hits,
                }))
                .unwrap_or_default(),
                false,
            )
        }
        "goto_definition" | "goto_references" => {
            let raw_path = args.get("path").and_then(|v| v.as_str()).unwrap_or("").trim();
            let line = args.get("line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let col = args.get("col").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let resolved = match ea_workspace::resolve_workspace_path(&env.workspace_cwd, raw_path, false) {
                Ok(p) => p,
                Err(e) => return (format!("code_graph_search path error: {e}"), false),
            };
            let res = if action == "goto_definition" {
                graph.goto_definition(&resolved, line, col)
            } else {
                graph.goto_references(&resolved, line, col, true)
            };
            match res {
                Ok(nav) => {
                    let locations: Vec<Value> = nav
                        .locations
                        .into_iter()
                        .map(|loc| json!({ "path": loc.path, "line": loc.line, "symbol": loc.symbol }))
                        .collect();
                    (
                        serde_json::to_string_pretty(&json!({
                            "action": action,
                            "symbol": nav.symbol,
                            "locations": locations,
                        }))
                        .unwrap_or_default(),
                        false,
                    )
                }
                Err(e) => (format!("code_graph_search error: {e}"), false),
            }
        }
        other => (format!("code_graph_search error: unknown action `{other}`"), false),
    }
}

pub(crate) async fn execute_edit_file(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
    confirmed_failure: &mut Option<FailureReceipt>,
) -> (String, bool) {
    let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
    let old_str = args.get("old_str").and_then(|v| v.as_str()).unwrap_or("");
    let new_str = args.get("new_str").and_then(|v| v.as_str()).unwrap_or("");

    // Approval NEVER holds RawDirWriteLock (Core Iron Law #3).
    if let Some(deny_msg) = ensure_write_permitted(env, &call.id, path).await {
        return (deny_msg, false);
    }

    let _raw_guard = acquire_raw_dir_guard(env).await;
    if let Ok(full) = ea_workspace::resolve_workspace_path(&env.workspace_cwd, path, true)
        && let Some(conflict_msg) = check_optimistic_hash(env, &full)
    {
        *confirmed_failure = Some(FailureReceipt::BeforeWrite);
        return (conflict_msg, false);
    }

    let prev_content = ea_workspace::resolve_workspace_path(&env.workspace_cwd, path, true)
        .ok()
        .and_then(|p| std::fs::read_to_string(&p).ok());

    if let Err(reason) = super::begin_effect() {
        return (format!("BLOCKED: {reason}"), false);
    }
    match ea_workspace::fs_tools::edit_file_exact(&env.workspace_cwd, path, old_str, new_str) {
        Ok((rel, diff)) => {
            refresh_hash_for_rel(env, &rel);
            if let Some(ledger) = &env.repo_ledger
                && let Ok(full) = ea_workspace::resolve_workspace_path(&env.workspace_cwd, &rel, false)
                && let Ok(new_content) = std::fs::read_to_string(&full)
            {
                ledger.record_hunk_write(
                    &env.workspace_cwd,
                    &env.session_id,
                    full,
                    new_content,
                    0,
                    prev_content,
                );
            }
            drop(_raw_guard);
            (env.emit)(EventMsg::FileDiffApplied {
                call_id: call.id.clone(),
                path: rel.clone(),
                unified_diff: diff,
                speaker: env.default_speaker.clone(),
            });
            record_touched_and_emit_overlap(env, std::slice::from_ref(&rel));
            (format!("Updated {rel} successfully."), true)
        }
        Err(e) => {
            if matches!(e, ea_workspace::WorkspaceError::Patch(_)) {
                *confirmed_failure = Some(FailureReceipt::BeforeWrite);
            }
            (format!("edit_file error: {e}"), false)
        }
    }
}

pub(crate) async fn execute_apply_patch(
    env: &ToolExecEnv,
    call: &ToolCallSpec,
    args: &Value,
    confirmed_failure: &mut Option<FailureReceipt>,
) -> (String, bool) {
    let patch = args.get("patch").and_then(|v| v.as_str()).unwrap_or("");
    // Approval NEVER holds RawDirWriteLock (Core Iron Law #3).
    if let Some(deny_msg) = ensure_write_permitted(env, &call.id, "apply_patch").await {
        return (deny_msg, false);
    }

    let _raw_guard = acquire_raw_dir_guard(env).await;
    if let Ok(targets) = ea_workspace::patch::patch_modified_paths(&env.workspace_cwd, patch) {
        for target in &targets {
            if let Some(conflict_msg) = check_optimistic_hash(env, target) {
                *confirmed_failure = Some(FailureReceipt::BeforeWrite);
                return (conflict_msg, false);
            }
        }
    }

    if let Err(reason) = super::begin_effect() {
        return (format!("BLOCKED: {reason}"), false);
    }
    match ea_workspace::patch::apply_patch(&env.workspace_cwd, patch) {
        Ok(diffs) => {
            let mut summary = Vec::new();
            for d in &diffs {
                refresh_hash_for_rel(env, &d.path);
                summary.push(d.path.clone());
            }
            drop(_raw_guard);
            for d in diffs {
                (env.emit)(EventMsg::FileDiffApplied {
                    call_id: call.id.clone(),
                    path: d.path,
                    unified_diff: d.unified_diff,
                    speaker: env.default_speaker.clone(),
                });
            }
            record_touched_and_emit_overlap(env, &summary);
            (format!("Applied patch to: {}", summary.join(", ")), true)
        }
        Err(e) => {
            // Patch errors precede the commit loop. I/O failures can be partial.
            if matches!(e, ea_workspace::WorkspaceError::Patch(_)) {
                *confirmed_failure = Some(FailureReceipt::BeforeWrite);
            }
            (format!("apply_patch failed: {e}"), false)
        }
    }
}

pub(crate) async fn execute_web_fetch(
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
                env.policy
                    .log_human_decision(&env.session_id, "web_fetch", host, "approve_once");
            }
            DecisionKind::AllowForSession => {
                if env.is_group_session {
                    env.policy.log_human_decision(
                        &env.session_id,
                        "web_fetch",
                        host,
                        "deny_group_standing_grant",
                    );
                    return format!(
                        "web_fetch ({call_id}) refused: AllowForSession is disabled in group-chat rooms."
                    );
                }
                env.policy.grant_session_egress(host);
                env.policy
                    .log_human_decision(&env.session_id, "web_fetch", host, "allow_session");
            }
            DecisionKind::Deny { reason } => {
                env.policy
                    .log_human_decision(&env.session_id, "web_fetch", host, "deny");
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
    if let Ok(converter) = htmd::HtmlToMarkdown::builder()
        .skip_tags(vec!["script", "style", "noscript"])
        .build()
        .convert(html)
    {
        let trimmed = converter.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let re_script = Regex::new(r"(?is)<(script|style)[^>]*>.*?</(script|style)>").unwrap();
    let without_scripts = re_script.replace_all(html, " ");
    let re_tags = Regex::new(r"(?s)<[^>]+>").unwrap();
    let plain = re_tags.replace_all(&without_scripts, " ");
    let re_ws = Regex::new(r"[ \t\r\n]+").unwrap();
    re_ws.replace_all(&plain, " ").trim().to_string()
}

pub(super) fn execute_render_mermaid(env: &ToolExecEnv, args: &Value) -> (String, bool) {
    let source = args
        .get("source")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if source.is_empty() {
        return ("render_mermaid requires non-empty `source`".to_string(), false);
    }
    let output_rel = args
        .get("output_path")
        .and_then(|v| v.as_str())
        .unwrap_or("diagram.png")
        .trim();
    let dark_theme = matches!(
        args.get("theme").and_then(|v| v.as_str()),
        Some("dark" | "Dark")
    );
    let resolved = match ea_workspace::resolve_workspace_path(&env.workspace_cwd, output_rel, true) {
        Ok(p) => p,
        Err(e) => return (format!("render_mermaid path error: {e}"), false),
    };
    match crate::office::render::render_mermaid_to_png(source, &resolved, dark_theme) {
        Ok((width, height)) => (
            json!({
                "ok": true,
                "path": ea_workspace::relative_display(&env.workspace_cwd, &resolved),
                "width_px": width,
                "height_px": height,
                "engine": "xai-grok-mermaid-pure-rust"
            })
            .to_string(),
            true,
        ),
        Err(e) => (format!("render_mermaid error: {e}"), false),
    }
}

pub(crate) fn content_blake3_u64(bytes: &[u8]) -> u64 {
    let hash = blake3::hash(bytes);
    let b = hash.as_bytes();
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

pub(crate) async fn acquire_raw_dir_guard(
    env: &ToolExecEnv,
) -> Option<tokio::sync::OwnedMutexGuard<()>> {
    if env.is_isolated_worktree {
        return None;
    }
    match &env.repo_ledger {
        Some(ledger) => Some(
            ledger
                .raw_dir_mutex(&env.memory_workspace_cwd)
                .lock_owned()
                .await,
        ),
        None => None,
    }
}

/// Checks if a file previously seen by `read_file` changed on disk outside this session.
pub(crate) fn check_optimistic_hash(env: &ToolExecEnv, full_path: &Path) -> Option<String> {
    let prev_hash = env.read_file_hashes.get(full_path).map(|v| *v)?;
    let changed = match std::fs::read(full_path) {
        Ok(bytes) => Some(content_blake3_u64(&bytes)) != prev_hash,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => prev_hash.is_some()
            || !std::fs::symlink_metadata(full_path)
                .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound),
        Err(_) => true,
    };
    if !changed {
        return None;
    }
    let rel = ea_workspace::relative_display(&env.workspace_cwd, full_path);
    Some(format!(
        "CONCURRENT_MODIFICATION: '{rel}' was modified on disk after you last read it (likely by a concurrent session or external editor). Call read_file('{rel}') to inspect the latest contents before editing again."
    ))
}

pub(crate) fn refresh_hash_for_rel(env: &ToolExecEnv, rel_path: &str) {
    if let Ok(full) = ea_workspace::resolve_workspace_path(&env.workspace_cwd, rel_path, false) {
        if let Ok(bytes) = std::fs::read(&full) {
            env.read_file_hashes
                .insert(full, Some(content_blake3_u64(&bytes)));
        } else {
            env.read_file_hashes.remove(&full);
        }
    }
}

pub(crate) fn record_touched_and_emit_overlap(env: &ToolExecEnv, rel_paths: &[String]) {
    let Some(ledger) = &env.repo_ledger else {
        return;
    };
    let overlap_hint =
        ledger.record_touched_files(&env.memory_workspace_cwd, &env.session_id, rel_paths);
    if overlap_hint.is_some() {
        let repo_cwd = RepoTaskLedger::canonical_repo_key(&env.memory_workspace_cwd);
        let peers = ledger.list_for_repo(&repo_cwd, Some(&env.session_id));
        if !peers.is_empty() {
            (env.emit)(EventMsg::RepoPeerActivity {
                repo_cwd,
                peers,
                overlap_hint,
            });
        }
    }
}

pub(crate) async fn ensure_write_permitted(
    env: &ToolExecEnv,
    call_id: &str,
    target: &str,
) -> Option<String> {
    match env.policy.evaluate_file_write(&env.session_id, target) {
        PolicyVerdict::Allow => None,
        PolicyVerdict::Deny { reason } => Some(format!("DENIED by Sentinel Policy: {reason}")),
        PolicyVerdict::Ask { reason } => {
            let approval_id = format!("apr_{}", Uuid::new_v4());
            super::record_approval(&approval_id);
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
                    env.policy.log_human_decision(
                        &env.session_id,
                        "file_write",
                        target,
                        "approve_once",
                    );
                    None
                }
                DecisionKind::AllowForSession => {
                    if env.is_group_session {
                        env.policy.log_human_decision(
                            &env.session_id,
                            "file_write",
                            target,
                            "deny_group_standing_grant",
                        );
                        return Some(format!(
                            "File modification `{target}` ({call_id}) refused: AllowForSession is disabled in group-chat rooms."
                        ));
                    }
                    env.policy.grant_session_write("*");
                    env.policy.log_human_decision(
                        &env.session_id,
                        "file_write",
                        target,
                        "allow_session",
                    );
                    None
                }
                DecisionKind::Deny { reason } => {
                    env.policy
                        .log_human_decision(&env.session_id, "file_write", target, "deny");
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
