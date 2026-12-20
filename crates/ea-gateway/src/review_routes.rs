//! Team Bot shared-memory / skill review queue APIs.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use ea_extensions::{ReviewProposal, SkillRegistry};
use ea_protocol::{MemoryScope, TeamReviewItem};
use serde::Deserialize;

use crate::GatewayState;
use crate::routes_ext::resolve_caller_principal;

#[derive(Deserialize)]
pub struct ReviewListQuery {
    pub status: Option<String>,
}

#[derive(Deserialize)]
pub struct ResolveReviewRequest {
    pub decision: String,
    pub note: Option<String>,
}

fn require_manager(
    state: &GatewayState,
    caller: &ea_protocol::PrincipalRecord,
    agent_id: &str,
) -> Result<ea_protocol::AgentProfile, (StatusCode, String)> {
    let agent = state
        .agent_store
        .get(agent_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "agent not found".to_string()))?;
    if !agent.can_manage_by(caller) {
        return Err((
            StatusCode::FORBIDDEN,
            "Only the Team Bot owner/managers may review shared-learning proposals".to_string(),
        ));
    }
    Ok(agent)
}

pub async fn list_reviews(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath(agent_id): AxumPath<String>,
    Query(q): Query<ReviewListQuery>,
) -> Result<Json<Vec<TeamReviewItem>>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    require_manager(&state, &caller, &agent_id)?;
    let status = q.status.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let rows = state
        .reviews
        .list(&agent_id, status)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(rows))
}

pub async fn resolve_review(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    AxumPath((agent_id, review_id)): AxumPath<(String, String)>,
    Json(req): Json<ResolveReviewRequest>,
) -> Result<Json<TeamReviewItem>, (StatusCode, String)> {
    if !state.is_authorized(&headers, None) {
        return Err((StatusCode::UNAUTHORIZED, "unauthorized".to_string()));
    }
    let caller = resolve_caller_principal(&state, &headers)?;
    let mut agent = require_manager(&state, &caller, &agent_id)?;
    let item = state
        .reviews
        .get(&review_id)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "review item not found".to_string()))?;
    if item.agent_id != agent_id {
        return Err((StatusCode::NOT_FOUND, "review item not found".to_string()));
    }
    let approve = match req.decision.as_str() {
        "approve" | "approved" => true,
        "reject" | "rejected" | "deny" => false,
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                "decision must be `approve` or `reject`".to_string(),
            ));
        }
    };
    if item.status != "pending" {
        return Err((StatusCode::CONFLICT, "review item is already resolved".to_string()));
    }

    if approve {
        match item.kind.as_str() {
            "memory" => {
                if !agent.can_edit_memory_by(&caller) {
                    return Err((StatusCode::FORBIDDEN, "memory_admin_required".into()));
                }
                state
                    .memory_store
                    .upsert_with_agent(
                        MemoryScope::Agent,
                        None,
                        Some(&agent_id),
                        item.proposer_id.as_deref(),
                        &item.key_or_name,
                        &item.proposed_content,
                        item.tags.clone(),
                    )
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                let _ = state.memory_store.bump_team_context_summary(&agent_id);
                state.notify_agent_state_changed(
                    &agent_id,
                    &["memoryFacts", "teamSummary"],
                );
            }
            "skill" => {
                let saved = SkillRegistry::save_skill(
                    &state.data_dir,
                    &item.key_or_name,
                    &item.summary,
                    &item.proposed_content,
                )
                .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
                if !agent.skill_names.contains(&saved.name) {
                    agent.skill_names.push(saved.name);
                    agent.updated_at_ms = ea_protocol::now_ms();
                    state
                        .agent_store
                        .upsert(&agent)
                        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                }
            }
            "soul" => {
                let update: serde_json::Value = serde_json::from_str(&item.proposed_content)
                    .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid soul proposal: {e}")))?;
                if let Some(title) = update.get("title").and_then(|v| v.as_str()) {
                    agent.title = Some(title.trim().to_string()).filter(|v| !v.is_empty());
                }
                if let Some(role) = update.get("role").and_then(|v| v.as_str()) {
                    agent.role = Some(role.trim().to_string()).filter(|v| !v.is_empty());
                }
                if let Some(description) = update.get("description").and_then(|v| v.as_str()) {
                    agent.description = description.trim().to_string();
                }
                if let Some(instructions) = update.get("instructions").and_then(|v| v.as_str()) {
                    agent.instructions = instructions.trim().to_string();
                }
                agent.setup_completed = true;
                agent.updated_at_ms = ea_protocol::now_ms();
                state
                    .agent_store
                    .upsert(&agent)
                    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
                state.notify_agent_state_changed(&agent_id, &["soulProfile"]);
            }
            other => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    format!("unsupported review kind `{other}`"),
                ));
            }
        }
    }

    let resolved = state
        .reviews
        .resolve(
            &review_id,
            approve,
            &caller.id,
            &caller.display_name,
            req.note.as_deref(),
        )
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .ok_or((StatusCode::NOT_FOUND, "review item not found".to_string()))?;
    state.notify_agent_state_changed(
        &agent_id,
        &[
            "reviews",
            "memoryFacts",
            "teamSummary",
            "memoryDoc",
            "soulProfile",
            "soulDoc",
            "skills",
        ],
    );
    Ok(Json(resolved))
}

/// Creates a pending memory/skill proposal for a collaborator.
pub fn enqueue_memory_proposal(
    state: &GatewayState,
    agent_id: &str,
    caller: &ea_protocol::PrincipalRecord,
    key: &str,
    content: &str,
    tags: Vec<String>,
    source_session_id: Option<String>,
) -> anyhow::Result<TeamReviewItem> {
    state.reviews.create(ReviewProposal {
        agent_id: agent_id.to_string(),
        kind: "memory".to_string(),
        key_or_name: key.to_string(),
        summary: format!("Shared memory proposal: {key}"),
        proposed_content: content.to_string(),
        tags: {
            let mut tags = tags;
            if !tags.iter().any(|t| t == "untrusted_team_memory") {
                tags.push("untrusted_team_memory".to_string());
            }
            tags
        },
        proposer_id: Some(caller.id.clone()),
        proposer_name: Some(caller.display_name.clone()),
        source_session_id,
    })
}
