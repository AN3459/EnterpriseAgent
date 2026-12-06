//! Gateway implementation of the core `update_bot_soul` tool hook.
//!
//! Personal Bot owners and Team Bot Owner/Manager can mutate the live profile directly. Team Bot
//! collaborators are routed into the shared review queue so they cannot poison production identity.

use std::sync::Weak;

use ea_core::tools::{SoulUpdateOutcome, SoulUpdateRequest, SoulUpdater};
use ea_protocol::{AgentKind, BotAccessRole, now_ms};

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
                state.sync_agent_profile_to_live_sessions(&agent);
                let _ = state.audit_store.record(
                    &request.session_id,
                    &caller.id,
                    "soul",
                    &agent.id,
                    "update",
                    "Personal Bot owner updated SOUL",
                );
                state.notify_agent_state_changed(&agent.id, &["soulProfile", "soulDoc"]);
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
                    state.sync_agent_profile_to_live_sessions(&agent);
                    let _ = state.audit_store.record(
                        &request.session_id,
                        &caller.id,
                        "soul",
                        &agent.id,
                        "update",
                        "Team Bot Owner/Manager updated SOUL",
                    );
                    state.notify_agent_state_changed(&agent.id, &["soulProfile", "soulDoc"]);
                    Ok(SoulUpdateOutcome {
                        applied: true,
                        queued_for_review: false,
                        message: "Updated Team Bot SOUL.".to_string(),
                    })
                } else if agent.is_visible_to_principal(&caller) {
                    Err("SOUL_LOCKED: Only System Administrators or Team Bot Managers may modify this Team Bot's SOUL".to_string())
                } else {
                    Err("You cannot access this Team Bot.".to_string())
                }
            }
            AgentKind::Group => Err("Group rooms do not have editable SOUL profiles.".to_string()),
        }
    }
}
