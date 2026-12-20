//! Muse-style `SOUL.md` / `MEMORY.md` document endpoints.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use ea_extensions::memory::{
    EMPTY_DIRECTIVES_HINT, EMPTY_FACTS_HINT, EMPTY_MEMORY_SUMMARY_GROUP,
    EMPTY_MEMORY_SUMMARY_PERSONAL, EMPTY_MEMORY_SUMMARY_TEAM, ParsedMemoryEntry,
    is_placeholder_summary, DocumentEdit, MemoryDocument,
};
use ea_protocol::{
    AgentKind, AgentProfile, BotMarkdownDocView, MemoryScope, MemoryTier, PrincipalRecord, now_ms,
};
use serde::Deserialize;

use crate::GatewayState;
use crate::routes_ext::resolve_caller_principal;

#[derive(Deserialize)]
pub struct PutDocRequest {
    pub markdown: String,
    pub expected_version: Option<u64>,
}

pub fn can_view_brain_doc(agent: &AgentProfile, caller: &PrincipalRecord) -> bool {
    agent.is_visible_to_principal(caller)
}

pub fn can_edit_brain_doc(agent: &AgentProfile, caller: &PrincipalRecord) -> bool {
    agent.can_manage_by(caller)
}

pub fn resolve_doc_memory_agent_id(agent: &AgentProfile) -> String {
    if agent.kind == AgentKind::Group {
        crate::group_room::group_boro_scope_id(&agent.id)
    } else {
        agent.id.clone()
    }
}

fn subtitle_and_hint(agent: &AgentProfile) -> (&'static str, &'static str) {
    match agent.kind {
        AgentKind::Group => (
            "群聊 Boro 专属人设与协作职责",
            "全员可见 · 仅系统管理员与群管理员可编辑",
        ),
        AgentKind::TeamBot => (
            "Team Bot 人设与职责规范",
            "全员可见 · 仅系统管理员与 Team Bot 管理员可编辑",
        ),
        AgentKind::Personal => (
            "私人助手人设配置",
            "仅 Owner 可见 · 仅 Owner 可编辑",
        ),
    }
}

pub fn render_soul_markdown(agent: &AgentProfile) -> BotMarkdownDocView {
    let (subtitle, governance_hint) = subtitle_and_hint(agent);
    let identity_heading = if agent.kind == AgentKind::Group {
        format!("# SOUL.md — Boro · {} (@boro)", agent.name)
    } else {
        format!("# SOUL.md — {} (@{})", agent.name, agent.handle)
    };
    let mut markdown = format!(
        "{identity_heading}\n\n## Identity\n- **Name**: {}\n- **Title**: {}\n- **Role**: {}\n- **Description**: {}\n\n## Instructions\n{}\n",
        agent.name,
        agent.title.as_deref().unwrap_or(""),
        agent.role.as_deref().unwrap_or(""),
        agent.description,
        agent.instructions.trim()
    );
    if let Some(creator) = agent.creator_context.as_deref().filter(|v| !v.trim().is_empty()) {
        markdown.push_str(&format!("\n## Creator Context\n{}\n", creator.trim()));
    }
    let preview = agent
        .instructions
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(90)
        .collect();
    let entry_count = xai_grok_markdown_core::analyze(&markdown)
        .stats
        .headings() as usize;
    BotMarkdownDocView {
        agent_id: agent.id.clone(),
        doc_kind: "soul".to_string(),
        filename: "SOUL.md".to_string(),
        subtitle: subtitle.to_string(),
        markdown,
        preview_excerpt: preview,
        entry_count,
        memory_version: None,
        can_edit: false,
        governance_hint: governance_hint.to_string(),
        updated_at_ms: agent.updated_at_ms,
    }
}

const PRIVATE_HEADING: &str = "## Personal Preferences";

pub fn render_memory_markdown(
    state: &GatewayState,
    agent: &AgentProfile,
) -> Result<BotMarkdownDocView, (StatusCode, String)> {
    let owner = (agent.kind == AgentKind::Personal).then_some(agent.owner_id.as_str());
    let snapshot = state.memory_store.memory_document(&resolve_doc_memory_agent_id(agent), owner)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "memory_unavailable".into()))?;
    Ok(render_snapshot(agent, snapshot))
}

fn render_snapshot(agent: &AgentProfile, snapshot: MemoryDocument) -> BotMarkdownDocView {
    let records = snapshot.records;
    let summary = snapshot.summary;
    let empty_hint = match agent.kind {
        AgentKind::Group => EMPTY_MEMORY_SUMMARY_GROUP,
        AgentKind::TeamBot => EMPTY_MEMORY_SUMMARY_TEAM,
        AgentKind::Personal => EMPTY_MEMORY_SUMMARY_PERSONAL,
    };
    let prose = if is_placeholder_summary(&summary) {
        if records.is_empty() { empty_hint } else { "" }
    } else {
        summary.trim()
    };
    let title = if agent.kind == AgentKind::Group {
        format!("Boro · {}", agent.name)
    } else {
        agent.name.clone()
    };
    let mut markdown = format!("# MEMORY.md — {title}\n");
    if !prose.is_empty() {
        markdown.push_str(&format!("\n## Summary\n{prose}\n"));
    }
    for (profile, heading, hint) in [
        (true, "Standing Directives", EMPTY_DIRECTIVES_HINT),
        (false, "Learned Facts & Timeline", EMPTY_FACTS_HINT),
    ] {
        let mut rows = records.iter().filter(|r| r.scope == MemoryScope::Agent
            && (r.tier == MemoryTier::Profile) == profile).peekable();
        let empty = rows.peek().is_none();
        if empty && agent.kind == AgentKind::Personal && !records.is_empty() && prose.is_empty() { continue; }
        markdown.push_str(&format!("\n## {heading}\n"));
        if empty { markdown.push_str(hint); markdown.push('\n'); }
        for rec in rows {
            markdown.push_str(&format!("- [{}] {}\n", rec.key, rec.content));
        }
    }
    if agent.kind == AgentKind::Personal {
        // A separate section is an access boundary. These entries never
        // participate in shared summaries, including when editing the file.
        markdown.push_str(&format!("\n{PRIVATE_HEADING}\n"));
        for rec in records.iter().filter(|r| r.scope == MemoryScope::User) {
            markdown.push_str(&format!("- [{}] {}\n", encode_field(&rec.key), encode_field(&rec.content)));
        }
    }
    let subtitle = if agent.kind == AgentKind::Group {
        "群聊 Boro 随群讨论自动演进的长期记忆"
    } else if agent.kind == AgentKind::TeamBot {
        "管理员受控的 Team Bot 长期记忆账本"
    } else {
        "私人助手长期记忆"
    };
    let hint = if agent.kind == AgentKind::Personal {
        "仅 Owner 可见 · 仅 Owner 可编辑"
    } else if agent.kind == AgentKind::TeamBot {
        "仅系统管理员与 Team Bot 管理员可编辑"
    } else {
        "仅系统管理员与群管理员可编辑"
    };
    let preview_excerpt = if !summary.trim().is_empty() {
        summary.trim().chars().take(90).collect()
    } else {
        records
            .first()
            .map(|r| r.content.chars().take(90).collect())
            .unwrap_or_else(|| empty_hint.to_string())
    };
    BotMarkdownDocView {
        agent_id: agent.id.clone(),
        doc_kind: "memory".to_string(),
        filename: "MEMORY.md".to_string(),
        subtitle: subtitle.to_string(),
        markdown,
        preview_excerpt,
        entry_count: records.len(),
        memory_version: Some(snapshot.version),
        can_edit: false,
        governance_hint: hint.to_string(),
        updated_at_ms: snapshot.updated_at_ms.max(agent.updated_at_ms),
    }
}

fn section(markdown: &str, headings: &[&str]) -> Option<String> {
    let mut collecting = false;
    let mut out = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            let title = trimmed.trim_start_matches('#').trim();
            if headings.iter().any(|h| title.eq_ignore_ascii_case(h)) {
                collecting = true;
                continue;
            }
            if collecting {
                break;
            }
        }
        if collecting {
            out.push(line);
        }
    }
    let text = out.join("\n").trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn identity_field(markdown: &str, label: &str) -> Option<String> {
    markdown.lines().find_map(|line| {
        let trimmed = line.trim();
        let rest = trimmed.strip_prefix("- **")?;
        let (name, value) = rest.split_once("**:")?;
        name.trim().eq_ignore_ascii_case(label).then(|| value.trim().to_string())
    })
}

fn apply_soul_markdown(agent: &mut AgentProfile, markdown: &str) -> anyhow::Result<()> {
    if let Some(name) = identity_field(markdown, "Name").filter(|v| !v.is_empty()) {
        agent.name = name;
    }
    if let Some(title) = identity_field(markdown, "Title") {
        agent.title = (!title.is_empty()).then_some(title);
    }
    if let Some(role) = identity_field(markdown, "Role") {
        agent.role = (!role.is_empty()).then_some(role);
    }
    if let Some(description) = identity_field(markdown, "Description") {
        agent.description = description;
    }
    let instructions = section(markdown, &["Instructions", "人设指令", "Core Persona"])
        .or_else(|| {
            let mut body = markdown.to_string();
            if let Some(first) = body.lines().next()
                && first.trim_start().starts_with("# SOUL.md")
            {
                body = body.lines().skip(1).collect::<Vec<_>>().join("\n");
            }
            Some(body.trim().to_string()).filter(|v| !v.is_empty())
        })
        .ok_or_else(|| anyhow::anyhow!("SOUL.md contains no instructions"))?;
    agent.instructions = instructions;
    agent.updated_at_ms = now_ms();
    Ok(())
}

fn stable_key(content: &str) -> String {
    let mut hash = 0u64;
    for b in content.as_bytes() {
        hash = hash.wrapping_mul(1099511628211).wrapping_add(u64::from(*b));
    }
    format!("mem_{hash:08x}")
}

fn parse_list_entries(section_text: &str, tier: MemoryTier) -> Vec<ParsedMemoryEntry> {
    let mut seen = BTreeMap::new();
    for line in section_text.lines() {
        let trimmed = line.trim();
        let Some(item) = trimmed.strip_prefix('-') else {
            continue;
        };
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let (key, content) = if let Some(rest) = item.strip_prefix('[')
            && let Some((key, content)) = rest.split_once("] ")
        {
            (key.trim().to_string(), content.trim().to_string())
        } else {
            (stable_key(item), item.to_string())
        };
        seen.insert(
            key.clone(),
            ParsedMemoryEntry {
                key,
                content,
                tier,
                tags: vec!["markdown_sync".to_string()],
            },
        );
    }
    seen.into_values().collect()
}

const SUMMARY_HEADINGS: &[&str] = &["Summary", "摘要"];
const DIRECTIVE_HEADINGS: &[&str] = &["Standing Directives", "长期指令"];
const FACT_HEADINGS: &[&str] = &["Learned Facts & Timeline", "Learned Facts", "学习事实与时间线"];

fn parse_memory_markdown(markdown: &str) -> (String, Vec<ParsedMemoryEntry>) {
    let mut summary_lines = Vec::new();
    let mut entry_lines = Vec::new();
    let mut in_summary = false;
    let mut structured = false;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix('#') {
            let heading = heading.trim_start_matches('#').trim();
            let matches = |headings: &[&str]| headings.iter().any(|h| heading.eq_ignore_ascii_case(h));
            if matches(SUMMARY_HEADINGS) {
                structured = true;
                in_summary = true;
                continue;
            }
            if matches(DIRECTIVE_HEADINGS) || matches(FACT_HEADINGS) {
                structured = true;
                in_summary = false;
            } else if trimmed == "# MEMORY.md" || trimmed.starts_with("# MEMORY.md — ") {
                structured = true;
            }
        }
        if in_summary {
            summary_lines.push(line);
        } else {
            entry_lines.push(line);
        }
    }
    let mut summary = summary_lines.join("\n").trim().to_string();
    if is_placeholder_summary(&summary) {
        summary.clear();
    }
    let entry_markdown = entry_lines.join("\n");
    let directives = section(&entry_markdown, DIRECTIVE_HEADINGS).unwrap_or_default();
    let facts = section(&entry_markdown, FACT_HEADINGS).unwrap_or_default();
    let mut entries = parse_list_entries(&directives, MemoryTier::Profile);
    let profile_keys: std::collections::HashSet<String> =
        entries.iter().map(|e| e.key.clone()).collect();
    entries.extend(
        parse_list_entries(&facts, MemoryTier::Log)
            .into_iter()
            .filter(|e| !profile_keys.contains(&e.key)),
    );
    for entry in parse_list_entries(&entry_markdown, MemoryTier::Log) {
        if !entries.iter().any(|existing| existing.key == entry.key) {
            entries.push(entry);
        }
    }
    if entries.is_empty() && summary.is_empty() && !is_placeholder_summary(markdown) {
        if structured {
            summary = entry_markdown
                .lines()
                .filter(|line| {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        return true;
                    }
                    if let Some(heading) = trimmed.strip_prefix('#') {
                        let heading = heading.trim_start_matches('#').trim();
                        if DIRECTIVE_HEADINGS.iter().chain(FACT_HEADINGS)
                            .any(|name| heading.eq_ignore_ascii_case(name))
                        {
                            return false;
                        }
                    }
                    !is_placeholder_summary(trimmed)
                })
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_string();
        } else {
            summary = markdown.trim().to_string();
        }
    }
    (summary, entries)
}

async fn load_agent_for_doc(
    state: &Arc<GatewayState>,
    headers: &HeaderMap,
    id: &str,
) -> Result<(AgentProfile, PrincipalRecord), (StatusCode, String)> {
    if !state.is_authorized(headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(state, headers)?;
    let agent = state
        .agent_store
        .get(id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if !can_view_brain_doc(&agent, &caller) {
        return Err((StatusCode::FORBIDDEN, "agent is not visible to caller".to_string()));
    }
    Ok((agent, caller))
}

pub async fn get_soul_doc(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<BotMarkdownDocView>, (StatusCode, String)> {
    let (agent, caller) = load_agent_for_doc(&state, &headers, &id).await?;
    let mut view = render_soul_markdown(&agent);
    view.can_edit = can_edit_brain_doc(&agent, &caller);
    Ok(Json(view))
}

pub async fn get_memory_doc(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<BotMarkdownDocView>, (StatusCode, String)> {
    let (agent, caller) = load_agent_for_doc(&state, &headers, &id).await?;
    let mut view = render_memory_markdown(&state, &agent)?;
    view.can_edit = agent.can_edit_memory_by(&caller);
    Ok(Json(view))
}

fn acquire_doc_lock(
    state: &GatewayState,
    agent_id: &str,
) -> Result<xai_grok_file_lock::LockedFile, (StatusCode, String)> {
    let locks_dir = state.data_dir.join("locks");
    std::fs::create_dir_all(&locks_dir)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let opts = xai_grok_file_lock::LockOptions::new()
        .with_poll(std::time::Duration::from_secs(5), std::time::Duration::from_millis(10));
    xai_grok_file_lock::lock_file(&locks_dir.join(format!("doc_{agent_id}.lock")), &opts)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

pub async fn put_soul_doc(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PutDocRequest>,
) -> Result<Json<BotMarkdownDocView>, (StatusCode, String)> {
    let (mut agent, caller) = load_agent_for_doc(&state, &headers, &id).await?;
    if !can_edit_brain_doc(&agent, &caller) {
        return Err((
            StatusCode::FORBIDDEN,
            "Only System Administrators or designated Team Bot / Group Managers may edit SOUL.md or MEMORY.md".to_string(),
        ));
    }
    let _doc_lock = acquire_doc_lock(&state, &agent.id)?;
    let analysis = xai_grok_markdown_core::analyze(&req.markdown);
    if !analysis.issues.is_empty() {
        tracing::debug!(agent_id = %agent.id, issues = ?analysis.issues, "SOUL.md structural markdown notes");
    }
    apply_soul_markdown(&mut agent, &req.markdown)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    state
        .agent_store
        .upsert(&agent)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    state.sync_agent_profile_to_live_sessions(&agent);
    state.notify_agent_state_changed(&agent.id, &["soulProfile", "soulDoc"]);
    let mut view = render_soul_markdown(&agent);
    view.can_edit = true;
    Ok(Json(view))
}

// Keep private rows on a single Markdown line, including imported multiline
// values. They cannot introduce a second section or an extra list item.
fn encode_field(s: &str) -> String {
    s.replace('&', "&amp;").replace(']', "&#93;").replace('\r', "&#13;").replace('\n', "&#10;")
}

fn decode_field(s: &str) -> String {
    s.replace("&#10;", "\n").replace("&#13;", "\r").replace("&#93;", "]").replace("&amp;", "&")
}

fn split_private(markdown: &str) -> anyhow::Result<(String, Option<Vec<ParsedMemoryEntry>>)> {
    let mut rest = Vec::new();
    let mut private = None;
    let mut keys = std::collections::HashSet::new();
    let mut active = false;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case(PRIVATE_HEADING) {
            anyhow::ensure!(private.is_none(), "duplicate private section");
            private = Some(Vec::new());
            active = true;
        } else if active {
            if trimmed.is_empty() { continue; }
            let (key, text) = trimmed.strip_prefix("- [").and_then(|s| s.split_once("] "))
                .ok_or_else(|| anyhow::anyhow!("expected private memory list entry"))?;
            let key = decode_field(key.trim());
            anyhow::ensure!(keys.insert(key.clone()), "duplicate private memory key");
            private.as_mut().unwrap().push(ParsedMemoryEntry {
                key, content: decode_field(text.trim()), tier: MemoryTier::Profile,
                tags: vec!["private".into(), "markdown_sync".into()],
            });
        } else {
            rest.push(line);
        }
    }
    Ok((rest.join("\n"), private))
}

pub async fn put_memory_doc(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<PutDocRequest>,
) -> Result<Json<BotMarkdownDocView>, (StatusCode, String)> {
    let (agent, caller) = load_agent_for_doc(&state, &headers, &id).await?;
    if !agent.can_edit_memory_by(&caller) {
        return Err((StatusCode::FORBIDDEN, "memory_access_denied".into()));
    }
    let _doc_lock = acquire_doc_lock(&state, &agent.id)?;
    let memory_agent_id = resolve_doc_memory_agent_id(&agent);
    let (body, private) = split_private(&req.markdown)
        .map_err(|_| (StatusCode::BAD_REQUEST, "invalid_private_section".into()))?;
    if private.is_some() && agent.kind != AgentKind::Personal {
        return Err((StatusCode::BAD_REQUEST, "private_section_not_allowed".into()));
    }
    if agent.kind == AgentKind::Personal && req.expected_version.is_some() && private.is_none() {
        return Err((StatusCode::BAD_REQUEST, "invalid_private_section".into()));
    }
    let (summary, entries) = parse_memory_markdown(&body);
    let snapshot = state.memory_store.sync_memory_document(DocumentEdit {
        agent: &memory_agent_id,
        actor: &caller.id,
        expected_version: req.expected_version,
        summary: &summary,
        entries: &entries,
        private_entries: private.as_deref(),
    }).map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?
        .ok_or((StatusCode::CONFLICT, "memory_version_conflict".into()))?;
    state.notify_agent_state_changed(
        &agent.id,
        &["memoryFacts", "teamSummary", "memoryDoc", "reviews"],
    );
    let mut view = if agent.kind == AgentKind::Personal && private.is_none() {
        render_memory_markdown(&state, &agent)?
    } else {
        render_snapshot(&agent, snapshot)
    };
    view.can_edit = true;
    Ok(Json(view))
}
