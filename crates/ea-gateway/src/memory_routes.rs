//! MEMORY generation pipelines: import, batch promotion, folder/summary views and Dream.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use ea_extensions::memory::contains_credential_pattern;
use chrono::NaiveDate;
use ea_llm::LlmMessage;
use ea_protocol::{
    AgentKind, AgentProfile, BotMarkdownDocView, MemoryRecord, MemoryScope, MemoryTier,
    MessageAuthor, Op, ProviderKind, SessionMeta, Submission, TeamContextSummaryView, now_ms,
};
use serde::{Deserialize, Serialize};

use crate::GatewayState;
use crate::routes_ext::{resolve_caller_principal, actor_is_viewer};

pub const MAX_MEMORY_IMPORT_UTF16_UNITS: usize = 100_000;

#[derive(Deserialize)]
pub struct ImportMemoryRequest {
    pub exported_text: String,
    #[serde(default)]
    pub target_agent_id: Option<String>,
}

#[derive(Serialize)]
pub struct ImportMemoryResponse {
    pub session_id: String,
    pub target_agent_id: String,
    pub imported_char_count: usize,
    pub imported_fact_count: usize,
    pub skipped_credential_count: usize,
}

#[derive(Deserialize)]
pub struct ImportPersonalMemoryDocRequest {
    exported_text: String,
}

#[derive(Serialize)]
pub struct ImportedPersonalMemoryDoc {
    doc: BotMarkdownDocView,
    imported_fact_count: usize,
    skipped_credential_count: usize,
}

fn writable_target(agent: &AgentProfile, caller: &ea_protocol::PrincipalRecord) -> bool {
    if agent.kind == AgentKind::Group || !agent.is_visible_to_principal(caller) {
        return false;
    }
    if agent.kind == AgentKind::Personal {
        return agent.owner_id == caller.id;
    }
    agent.can_manage_by(caller)
}

pub fn resolve_memory_import_target(
    state: &GatewayState,
    caller: &ea_protocol::PrincipalRecord,
    requested: Option<&str>,
) -> Result<AgentProfile, (StatusCode, String)> {
    let agents = state
        .agent_store
        .list_visible_for(&caller.id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    if let Some(id) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        let agent = agents
            .into_iter()
            .find(|a| a.id == id)
            .ok_or((StatusCode::NOT_FOUND, "target agent not found".to_string()))?;
        if !writable_target(&agent, caller) {
            return Err((StatusCode::FORBIDDEN, "no write access to target agent".to_string()));
        }
        return Ok(agent);
    }
    // 1) Personal assistant (`@boro` / any Personal owned by caller).
    if let Some(agent) = agents.iter().find(|a| {
        a.kind == AgentKind::Personal
            && a.owner_id == caller.id
            && (a.handle == "boro" || a.handle.starts_with("boro"))
    }) {
        return Ok(agent.clone());
    }
    // 2) Any writable Personal/Team Bot, preferring recently used agents.
    let mut candidates: Vec<&AgentProfile> = agents
        .iter()
        .filter(|a| a.kind != AgentKind::Group && writable_target(a, caller))
        .collect();
    candidates.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
    candidates
        .into_iter()
        .next()
        .cloned()
        .ok_or((StatusCode::NOT_FOUND, "no writable memory target".to_string()))
}

fn find_existing_session(state: &GatewayState, agent_id: &str, caller_id: &str) -> Option<SessionMeta> {
    state
        .session_store
        .list()
        .ok()?
        .into_iter()
        .filter(|s| {
            s.agent_id.as_deref() == Some(agent_id)
                && s.caller_id.as_deref() == Some(caller_id)
                && !s.session_id.starts_with("gw_")
        })
        .max_by_key(|s| s.updated_at_ms)
}

fn simple_key(text: &str) -> String {
    let mut hash = 0u64;
    for b in text.as_bytes() {
        hash = hash.wrapping_mul(1099511628211).wrapping_add(u64::from(*b));
    }
    format!("import_{hash:016x}")
}

fn classify_tier(line: &str) -> MemoryTier {
    let lower = line.to_ascii_lowercase();
    if lower.contains("prefer")
        || lower.contains("always")
        || lower.contains("never")
        || lower.contains("standing")
        || line.contains("偏好")
        || line.contains("喜欢")
        || line.contains("始终")
        || line.contains("绝不")
    {
        MemoryTier::Profile
    } else {
        MemoryTier::Log
    }
}

fn learned_at_from_line(line: &str) -> i64 {
    for token in line.split(|c: char| c.is_whitespace() || c == ',' || c == '，') {
        let token = token.trim_matches(|c: char| !c.is_ascii_digit() && c != '-');
        if token.len() == 10
            && let Ok(date) = NaiveDate::parse_from_str(token, "%Y-%m-%d")
            && let Some(dt) = date.and_hms_opt(0, 0, 0)
        {
            return dt.and_utc().timestamp_millis();
        }
    }
    now_ms()
}

fn extract_candidates(text: &str) -> (Vec<(String, MemoryTier, i64)>, usize) {
    let mut out = Vec::new();
    let mut skipped = 0usize;
    let mut seen = std::collections::HashSet::new();
    for line in text.lines() {
        let cleaned = line
            .trim()
            .trim_start_matches(|c: char| matches!(c, '-' | '*' | '•' | '·'))
            .trim();
        if cleaned.is_empty() {
            continue;
        }
        if contains_credential_pattern(cleaned) {
            skipped += 1;
            continue;
        }
        if !seen.insert(cleaned.to_string()) {
            continue;
        }
        out.push((
            cleaned.to_string(),
            classify_tier(cleaned),
            learned_at_from_line(cleaned),
        ));
    }
    (out, skipped)
}

fn check_import_text(text: &str) -> Result<usize, (StatusCode, String)> {
    if text.trim().is_empty() {
        return Err((StatusCode::BAD_REQUEST, "exported_text cannot be blank".to_string()));
    }
    let units = text.encode_utf16().count();
    if units > MAX_MEMORY_IMPORT_UTF16_UNITS {
        return Err((
            StatusCode::BAD_REQUEST,
            format!(
                "exported_text exceeds {MAX_MEMORY_IMPORT_UTF16_UNITS} UTF-16 units"
            ),
        ));
    }
    Ok(units)
}

pub async fn import_personal_memory_doc(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<ImportPersonalMemoryDocRequest>,
) -> Result<Json<ImportedPersonalMemoryDoc>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let target = resolve_memory_import_target(&state, &caller, Some(&id))?;
    if target.kind != AgentKind::Personal || target.owner_id != caller.id || target.id != id {
        return Err((
            StatusCode::FORBIDDEN,
            "Only the owner can import personal memory".to_string(),
        ));
    }
    check_import_text(&req.exported_text)?;
    let (candidates, skipped_credential_count) = extract_candidates(req.exported_text.trim());
    let store = &state.memory_store;
    let db_error = |error: anyhow::Error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string());
    if !candidates.is_empty() {
        for (content, tier, learned_at_ms) in &candidates {
            store
                .upsert_detailed(
                    MemoryScope::Agent,
                    None,
                    Some(&target.id),
                    Some(&caller.id),
                    &simple_key(content),
                    content,
                    vec!["imported".to_string(), "private".to_string()],
                    *tier,
                    *learned_at_ms,
                )
                .map_err(db_error)?;
        }
        let summary = store
            .get_team_context_summary(&target.id, 0)
            .map_err(db_error)?;
        if summary.prose.trim().is_empty() || summary.summary_model == "deterministic-v1" {
            store
                .bump_team_context_summary(&target.id)
                .map_err(db_error)?;
        } else {
            store
                .upsert_team_context_summary(&target.id, &summary.prose, &summary.summary_model)
                .map_err(db_error)?;
        }
        state.notify_agent_state_changed(&target.id, &["memoryFacts", "teamSummary", "memoryDoc"]);
    }
    let mut doc = crate::soul_memory_docs::render_memory_markdown(&state, &target);
    doc.can_edit = true;
    Ok(Json(ImportedPersonalMemoryDoc {
        doc,
        imported_fact_count: candidates.len(),
        skipped_credential_count,
    }))
}

pub async fn import_memory(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<ImportMemoryRequest>,
) -> Result<Json<ImportMemoryResponse>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let units = check_import_text(&req.exported_text)?;
    let exported = req.exported_text.trim();
    let target = resolve_memory_import_target(&state, &caller, req.target_agent_id.as_deref())?;
    let (candidates, skipped_credentials) = extract_candidates(exported);
    let mut imported_fact_count = 0usize;
    for (line, tier, learned_at_ms) in &candidates {
        if state
            .memory_store
            .upsert_detailed(
                MemoryScope::User,
                None,
                Some(&target.id),
                Some(&caller.id),
                &simple_key(line),
                line,
                vec!["imported".to_string()],
                *tier,
                *learned_at_ms,
            )
            .is_ok()
        {
            imported_fact_count += 1;
        }
    }

    let session = if let Some(existing) = find_existing_session(&state, &target.id, &caller.id) {
        state
            .ensure_session_loaded(&existing.session_id)
            .await
            .ok_or((StatusCode::INTERNAL_SERVER_ERROR, "session unavailable".to_string()))?
    } else {
        let meta = state
            .create_session_for_agent(
                Some(format!("Memory import · @{}", target.handle)),
                None,
                None,
                None,
                None,
                Some(target.id.clone()),
                Some(caller.id.clone()),
                None,
            )
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        state
            .ensure_session_loaded(&meta.session_id)
            .await
            .ok_or((StatusCode::INTERNAL_SERVER_ERROR, "session unavailable".to_string()))?
    };

    let visible_rich_text = format!(
        "Imported memory from another assistant ({} candidate entries).",
        candidates.len()
    );
    let safe_export = candidates
        .iter()
        .map(|(line, _, _)| line.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let model_prompt = format!(
        "Import durable memory from the external assistant export below.\n\
         For each non-duplicate, non-credential fact call memory_save with scope=\"user\".\n\
         Use tier=\"profile\" for standing identity/preferences and tier=\"log\" or \"journal\" with learned_at_ms for dated events.\n\
         Skip passwords, API keys and private keys.\n\
         ---BEGIN EXPORT---\n{safe_export}\n---END EXPORT---"
    );
    let session_meta = session.meta.lock().clone();
    let sub = Submission {
        id: format!("mem_import_{}", uuid::Uuid::new_v4()),
        session_id: session_meta.session_id.clone(),
        op: Op::UserTurn {
            prompt: model_prompt,
            author: Some(MessageAuthor::from_principal(&caller)),
            mentioned_agent_ids: vec![],
            reply_to_seq: None,
            attachments: vec![],
            client_turn_id: Some(format!("mem_import_{}", uuid::Uuid::new_v4())),
            display_text: Some(visible_rich_text),
            initiator: Some("memory_import".to_string()),
            delivery_mode: None,
            in_reply_to_message_id: None,
            client_stream_id: None,
            client_seq: None,
            pending_attachments: Vec::new(),
        },
    };
    state
        .submit_with_rbac(&session, &caller.id, sub)
        .map_err(|e| (StatusCode::FORBIDDEN, e))?;
    state.notify_agent_state_changed(&target.id, &["memoryFacts"]);

    state.notify_agent_state_changed(
        &target.id,
        &["memoryFacts", "teamSummary", "memoryDoc", "reviews"],
    );
    Ok(Json(ImportMemoryResponse {
        session_id: session_meta.session_id,
        target_agent_id: target.id,
        imported_char_count: units,
        imported_fact_count,
        skipped_credential_count: skipped_credentials,
    }))
}

#[derive(Deserialize)]
pub struct BatchPromoteMemoriesRequest {
    pub fact_ids: Vec<String>,
    pub target_agent_id: String,
}

#[derive(Serialize)]
pub struct BatchPromoteMemoriesResponse {
    pub target_agent_id: String,
    pub created_count: usize,
    pub already_shared_count: usize,
    pub kept_private_count: usize,
    pub queued_for_review: bool,
}

fn private_memory(record: &MemoryRecord) -> bool {
    contains_credential_pattern(&record.content)
        || contains_credential_pattern(&record.key)
        || record.tags.iter().any(|tag| {
            matches!(
                tag.trim().to_ascii_lowercase().as_str(),
                "personal" | "private"
            )
        })
}

pub async fn promote_batch(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    Json(req): Json<BatchPromoteMemoriesRequest>,
) -> Result<Json<BatchPromoteMemoriesResponse>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&req.target_agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "target agent not found".to_string()))?;
    if agent.kind == AgentKind::Group || !agent.is_visible_to_principal(&caller) {
        return Err((StatusCode::FORBIDDEN, "no access to target agent".to_string()));
    }
    if actor_is_viewer(&agent, &caller) {
        return Err((StatusCode::FORBIDDEN, "Viewer access is read-only".to_string()));
    }
    let can_manage = agent.can_manage_by(&caller);
    if !can_manage && agent.kind != AgentKind::TeamBot {
        return Err((StatusCode::FORBIDDEN, "no write access to target agent".to_string()));
    }
    let existing = state
        .memory_store
        .list_for_context(None, Some(&agent.id), None, 1000)
        .unwrap_or_default();
    let pending = state.reviews.list(&agent.id, Some("pending")).unwrap_or_default();
    let mut created_count = 0usize;
    let mut already_shared_count = 0usize;
    let mut kept_private_count = 0usize;
    for fact_id in req.fact_ids {
        let Some(source) = state.memory_store.get(&fact_id).ok().flatten() else {
            continue;
        };
        if private_memory(&source)
            || (source.scope == MemoryScope::User
                && source.author_id.as_deref() != Some(caller.id.as_str()))
        {
            kept_private_count += 1;
            continue;
        }
        let duplicate = existing.iter().any(|m| {
            m.scope == MemoryScope::Agent
                && m.agent_id.as_deref() == Some(agent.id.as_str())
                && (m.key == source.key || m.content == source.content)
        }) || pending.iter().any(|p| {
            p.kind == "memory" && (p.key_or_name == source.key || p.proposed_content == source.content)
        });
        if duplicate {
            already_shared_count += 1;
            continue;
        }
        if can_manage {
            if state
                .memory_store
                .upsert_detailed(
                    MemoryScope::Agent,
                    None,
                    Some(&agent.id),
                    Some(&caller.id),
                    &source.key,
                    &source.content,
                    source.tags.clone(),
                    source.tier,
                    source.learned_at_ms,
                )
                .is_ok()
            {
                created_count += 1;
            }
        } else if crate::review_routes::enqueue_memory_proposal(
            &state,
            &agent.id,
            &caller,
            &source.key,
            &source.content,
            source.tags.clone(),
            None,
        )
        .is_ok()
        {
            created_count += 1;
        }
    }
    if created_count > 0 {
        let _ = state.memory_store.bump_team_context_summary(&agent.id);
        state
            .notify_agent_state_changed(&agent.id, &["memoryFacts", "teamSummary"]);
    }
    state.notify_agent_state_changed(
        &agent.id,
        &["memoryFacts", "teamSummary", "memoryDoc", "reviews"],
    );
    Ok(Json(BatchPromoteMemoriesResponse {
        target_agent_id: agent.id,
        created_count,
        already_shared_count,
        kept_private_count,
        queued_for_review: !can_manage && created_count > 0,
    }))
}

pub async fn memory_summary(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
) -> Result<Json<TeamContextSummaryView>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if !agent.is_visible_to_principal(&caller) {
        return Err((StatusCode::FORBIDDEN, "no access to target agent".to_string()));
    }
    let memory_agent_id = if agent.kind == AgentKind::Group {
        crate::group_room::group_boro_scope_id(&agent_id)
    } else {
        agent_id.clone()
    };
    let pending = state
        .reviews
        .list(&memory_agent_id, Some("pending"))
        .map(|rows| rows.len())
        .unwrap_or(0);
    let mut summary = state
        .memory_store
        .get_team_context_summary(&memory_agent_id, pending)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    summary.agent_id = agent_id;
    Ok(Json(summary))
}

pub async fn memory_folder(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
) -> Result<Json<ea_protocol::MemoryFolderView>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if !agent.is_visible_to_principal(&caller) {
        return Err((StatusCode::FORBIDDEN, "no access to target agent".to_string()));
    }
    let memory_agent_id = if agent.kind == AgentKind::Group {
        crate::group_room::group_boro_scope_id(&agent_id)
    } else {
        agent_id.clone()
    };
    let mut folder = state
        .memory_store
        .get_memory_folder(&memory_agent_id, Some(&caller.id))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    folder.agent_id = agent_id;
    Ok(Json(folder))
}

#[derive(Deserialize)]
pub struct DreamRequest {
    #[serde(default)]
    pub kind: Option<String>,
}

pub async fn dream(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
    Json(req): Json<DreamRequest>,
) -> Result<Json<TeamContextSummaryView>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if agent.kind == AgentKind::Group || !agent.is_visible_to_principal(&caller) {
        return Err((StatusCode::FORBIDDEN, "no access to target agent".to_string()));
    }
    let allowed = match agent.kind {
        AgentKind::Personal => agent.owner_id == caller.id,
        AgentKind::TeamBot => agent.can_manage_by(&caller),
        AgentKind::Group => false,
    };
    if !allowed {
        return Err((
            StatusCode::FORBIDDEN,
            "Only the Personal Bot owner or Team Bot Owner/Manager may run Dream".to_string(),
        ));
    }
    let lock = state
        .dream_locks
        .entry(agent.id.clone())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone();
    let _guard = lock.lock().await;
    let provider = state.config.read().provider.clone();
    let revision=state.memory_store.fact_revision(&agent.id).map_err(|e|(StatusCode::INTERNAL_SERVER_ERROR,e.to_string()))?;
    let deterministic = state
        .memory_store
        .render_deterministic_summary(&agent.id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let prose = if provider.kind == ProviderKind::Mock {
        deterministic
    } else {
        let memories = state
            .memory_store
            .list_for_context(None, Some(&agent.id), None, 200)
            .unwrap_or_default()
            .into_iter()
            .map(|m| format!("[{:?} {:?}] {}: {}", m.scope, m.tier, m.key, m.content))
            .collect::<Vec<_>>()
            .join("\n");
        let input: String = memories.chars().take(32_000).collect();
        let prompt = vec![
            LlmMessage::System {
                content: "You are the Dream memory consolidator. Merge duplicate facts, resolve contradictions in favor of the most recent truth, convert relative dates to absolute YYYY-MM-DD dates, remove greetings and temporary progress noise, and return a concise Markdown team context summary. Never invent facts.".to_string(),
            },
            LlmMessage::user(format!("Approved memory entries:\n{input}")),
        ];
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut run = ea_llm::Run::new(ea_llm::Purpose::Dream);
        run.context.principal_id = Some(caller.id.clone());
        run.context.agent_id = Some(agent.id.clone());
        match run.scope(state
            .llm
            .metered(ea_llm::Purpose::Dream,
                &provider,
                &prompt,
                &[],
                tx,
                tokio_util::sync::CancellationToken::new(),
            ))
            .await
        {
            Ok(response) if !response.content.trim().is_empty() => response.content.trim().to_string(),
            _ => {
                if let Ok(previous)=state.memory_store.get_team_context_summary(&agent.id,0)
                    && !previous.prose.trim().is_empty(){
                    return Ok(Json(previous))
                }
                deterministic
            },
        }
    };
    let model = provider.model.clone();
    let changed=state.memory_store.commit_dream(&agent.id,&revision,&prose,&model)
        .map_err(|_|(StatusCode::CONFLICT,"memory changed or unsafe".into()))?;
    let mut summary = state
        .memory_store
        .get_team_context_summary(&agent.id,0)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    summary.pending_review_count = state
        .reviews
        .list(&agent.id, Some("pending"))
        .map(|rows| rows.len())
        .unwrap_or(0);
    let _ = req.kind;
    if !changed{return Ok(Json(summary))}
    state.notify_agent_state_changed(
        &agent.id,
        &["memoryFacts", "teamSummary"],
    );
    Ok(Json(summary))
}

#[derive(Deserialize)]
pub struct IsolationRequest {
    action:String,
    id:Option<String>,
    revision:Option<String>,
}
pub async fn memory_isolation(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
    Json(req):Json<IsolationRequest>
)->Result<Json<Vec<serde_json::Value>>,(StatusCode,String)>{
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let agent = state
        .agent_store
        .get(&agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if agent.kind == AgentKind::Group || !agent.is_visible_to_principal(&caller) {
        return Err((StatusCode::FORBIDDEN, "no access to target agent".to_string()));
    }
    let allowed = match agent.kind {
        AgentKind::Personal => agent.owner_id == caller.id,
        AgentKind::TeamBot => agent.can_manage_by(&caller),
        AgentKind::Group => false,
    };
    if !allowed {
        return Err((
            StatusCode::FORBIDDEN,
            "Only the Personal Bot owner or Team Bot Owner/Manager may manage memory isolation".to_string(),
        ));
    }

    match req.action.as_str(){
        "preview"=>{},
        "isolate"|"restore"=>{
            let (Some(id),Some(revision))=(req.id,req.revision) else{return Err((StatusCode::BAD_REQUEST,"missing revision".into()))};
            state.memory_store.isolate_fact(&agent_id,&caller.id,&id,&revision,req.action=="restore")
                .map_err(|_|(StatusCode::CONFLICT,"memory changed or unavailable".into()))?;
            state.notify_agent_state_changed(&agent_id,&["memoryFacts","teamSummary","memoryDoc"]);
        },
        _=>return Err((StatusCode::BAD_REQUEST,"invalid action".into()))
    }
    state.memory_store.isolation_preview(&agent_id).map(Json).map_err(|_|(StatusCode::INTERNAL_SERVER_ERROR,"preview unavailable".into()))
}
