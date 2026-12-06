//! Gateway implementation of the core `update_bot_soul` tool hook.
//!
//! Personal Bot owners and Team Bot Owner/Manager can mutate the live profile directly. Team Bot
//! collaborators are routed into the shared review queue so they cannot poison production identity.

use std::sync::Weak;

use ea_core::tools::{SoulUpdateOutcome, SoulUpdateRequest, SoulUpdater};
use ea_protocol::{AgentKind, BotAccessRole, now_ms};
use serde_json::json;

use crate::GatewayState;

pub struct GatewaySoulUpdater {
    state: Weak<GatewayState>,
}

impl GatewaySoulUpdater {
    pub fn new(state: std::sync::Weak<GatewayState>) -> Self {
        Self { state }
    }

    fn apply(agent: &mut ea_protocol::AgentProfile, request: &SoulUpdateRequest) {
        if let Some(title) = &request.title {
            agent.title = Some(title.trim().to_string()).filter(|v| !v.is_empty());
        }
        if let Some(role) = &request.role {
            agent.role = Some(role.trim().to_string()).filter(|v| !v.is_empty());
        }
        if let Some(description) = &request.description {
            agent.description = description.trim().to_string();
        }
        if let Some(instructions) = &request.instructions {
            agent.instructions = instructions.trim().to_string();
        }
        agent.setup_completed = true;
        agent.updated_at_ms = now_ms();
    }
}

impl SoulUpdater for GatewaySoulUpdater {
    fn update(&self, request: SoulUpdateRequest) -> Result<SoulUpdateOutcome, String> {
        let Some(state) = self.state.upgrade() else {
            return Err("gateway unavailable".to_string());
        };
        let mut agent = state
            .agent_store
            .get(&request.agent_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("agent `{}` not found", request.agent_id))?;
        if request.title.is_none()
            && request.role.is_none()
            && request.description.is_none()
            && request.instructions.is_none()
        {
            return Err("update_bot_soul requires at least one field".to_string());
        }
        let caller = state.agent_store.resolve_principal(&request.caller_id);
        match agent.kind {
            AgentKind::Personal => {
                if agent.owner_id != caller.id {
                    return Err("Only the Personal Bot owner can update its SOUL.".to_string());
                }
                Self::apply(&mut agent, &request);
                state.agent_store.upsert(&agent).map_err(|e| e.to_string())?;
                let _ = state.audit_store.record(
                    &request.session_id,
                    &caller.id,
                    "soul",
                    &agent.id,
                    "update",
                    "Personal Bot owner updated SOUL",
                );
                state.notify_agent_state_changed(&agent.id, &["soulProfile"]);
                Ok(SoulUpdateOutcome {
                    applied: true,
                    queued_for_review: false,
                    message: "Updated Personal Bot SOUL.".to_string(),
                })
            }
            AgentKind::TeamBot => {
                let role = agent.effective_role_for(&caller);
                if matches!(role, Some(BotAccessRole::Owner | BotAccessRole::Manager)) {
                    Self::apply(&mut agent, &request);
                    state.agent_store.upsert(&agent).map_err(|e| e.to_string())?;
                    let _ = state.audit_store.record(
                        &request.session_id,
                        &caller.id,
                        "soul",
                        &agent.id,
                        "update",
                        "Team Bot Owner/Manager updated SOUL",
                    );
                    state.notify_agent_state_changed(&agent.id, &["soulProfile"]);
                    Ok(SoulUpdateOutcome {
                        applied: true,
                        queued_for_review: false,
                        message: "Updated Team Bot SOUL.".to_string(),
                    })
                } else if agent.is_visible_to_principal(&caller) {
                    let proposal = ea_extensions::ReviewProposal {
                        agent_id: agent.id.clone(),
                        kind: "soul".to_string(),
                        key_or_name: "soul".to_string(),
                        summary: "SOUL update proposal".to_string(),
                        proposed_content: json!({
                            "title": request.title,
                            "role": request.role,
                            "description": request.description,
                            "instructions": request.instructions,
                        })
                        .to_string(),
                        tags: vec!["soul".to_string(), "identity".to_string()],
                        proposer_id: Some(caller.id.clone()),
                        proposer_name: Some(caller.display_name.clone()),
                        source_session_id: Some(request.session_id.clone()),
                    };
                    state
                        .reviews
                        .create(proposal)
                        .map_err(|e| format!("soul review error: {e}"))?;
                    Ok(SoulUpdateOutcome {
                        applied: false,
                        queued_for_review: true,
                        message: "Queued SOUL update proposal for Team Bot Owner/Manager approval."
                            .to_string(),
                    })
                } else {
                    Err("You cannot access this Team Bot.".to_string())
                }
            }
            AgentKind::Group => Err("Group rooms do not have editable SOUL profiles.".to_string()),
        }
    }
}
