//! Composite Group Chat Room Coordinator (`AgentKind::Group`).
//!
//! Enforces:
//! - Dynamic `<group_roster>` Block 1 injection (never mutating Block 0 KV prefix).
//! - Explicit `@specialist` direct routing (parallelizable, without waking `Primary Bot`).
//! - Default routing to `Primary Bot`, which triages and delegates via `bot_send_prompt(..., room_session_id)`
//!   while specialist events bubble into the shared room `rollout.jsonl`.
//! - Strict `group-chat` standing-grant prohibition (rejects `DecisionKind::AllowForSession`).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use ea_core::{SessionHandle, SessionRuntimeConfig};
use ea_protocol::{
    AgentProfile, AttachmentRef, EventMsg, GroupMemberActivity, MessageAuthor, Op, Submission,
    TurnEndStatus, TurnUsage,
};
use uuid::Uuid;

use crate::GatewayState;

pub fn agent_to_speaker(agent: &AgentProfile) -> MessageAuthor {
    MessageAuthor::Agent {
        agent_id: agent.id.clone(),
        handle: agent.handle.clone(),
        name: agent.name.clone(),
    }
}

/// Builds Block 1 `<group_roster>` context for a group session worker without touching Block 0.
pub fn format_group_roster_block(
    group: &AgentProfile,
    members: &[AgentProfile],
    room_session_id: &str,
) -> String {
    let primary_id = group
        .primary_agent_id
        .as_deref()
        .or_else(|| members.first().map(|m| m.id.as_str()))
        .unwrap_or("");
    let mut lines = vec![format!(
        "<group_roster room_id=\"{}\" room_session_id=\"{}\" room_name=\"{}\" primary_agent_id=\"{}\">",
        group.id, room_session_id, group.name, primary_id
    )];
    for m in members {
        let role = if m.id == primary_id {
            "primary_lead"
        } else {
            "specialist"
        };
        lines.push(format!(
            "  <member id=\"{}\" handle=\"@{}\" name=\"{}\" role=\"{role}\">{}</member>",
            m.id,
            m.handle,
            m.name,
            m.description.trim()
        ));
    }
    lines.push(format!(
        "Coordination rule: If you are the Primary Lead and a request benefits from a specialist, call `bot_send_prompt(agent_id=\"<id>\", prompt=\"...\", mode=\"blocking\", room_session_id=\"{room_session_id}\")` so their work streams live into the group room, then synthesize a clear closing answer."
    ));
    lines.push("</group_roster>".to_string());
    lines.join("\n")
}

/// Resolves explicit mentions from `mentioned_agent_ids` and `@handle` tokens in `prompt`.
pub fn extract_explicit_mentions(
    prompt: &str,
    mentioned_agent_ids: &[String],
    members: &[AgentProfile],
) -> Vec<AgentProfile> {
    let mut seen = HashSet::new();
    let mut chosen = Vec::new();

    for id in mentioned_agent_ids {
        if let Some(m) = members
            .iter()
            .find(|a| a.id == *id || a.handle.eq_ignore_ascii_case(id.trim_start_matches('@')))
            && seen.insert(m.id.clone())
        {
            chosen.push(m.clone());
        }
    }

    for token in prompt.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-' && c != '@') {
        if let Some(raw_handle) = token.strip_prefix('@')
            && !raw_handle.is_empty()
            && let Some(m) = members
                .iter()
                .find(|a| a.handle.eq_ignore_ascii_case(raw_handle))
            && seen.insert(m.id.clone())
        {
            chosen.push(m.clone());
        }
    }

    chosen
}

/// Resolves or lazily creates the per-(room_session, member_agent) worker session sharing the room `cwd`.
pub async fn ensure_group_worker_session(
    state: &Arc<GatewayState>,
    room_handle: &SessionHandle,
    group_profile: &AgentProfile,
    member: &AgentProfile,
    all_members: &[AgentProfile],
    caller_id: &str,
) -> anyhow::Result<SessionHandle> {
    let room_meta = room_handle.meta.lock().clone();
    let cache_key = (
        format!("room_worker:{}", room_meta.session_id),
        member.id.clone(),
    );
    if let Some(existing_sid) = state
        .bot_router
        .worker_session_id(&cache_key)
        .filter(|sid| !sid.is_empty())
        && let Some(h) = state.ensure_session_loaded(&existing_sid).await
    {
        return Ok(h);
    }

    let roster_block =
        format_group_roster_block(group_profile, all_members, &room_meta.session_id);
    let worker_sid = format!("gw_{}", &Uuid::new_v4().to_string()[..10]);
    let mut worker_meta = room_meta.clone();
    worker_meta.session_id = worker_sid.clone();
    worker_meta.title = format!("[Group Worker] @{} in {}", member.handle, group_profile.name);
    worker_meta.mode = member.default_mode;
    worker_meta.security = member.default_security;
    worker_meta.agent_id = Some(member.id.clone());
    worker_meta.agent_kind = Some(member.kind);
    worker_meta.caller_id = Some(caller_id.to_string());
    worker_meta.last_seq = 0;

    let cfg = state.config.read().clone();
    let extra_egress_headers = state.agent_store.build_egress_header_map(&member.id);
    let worker_handle = SessionHandle::spawn(
        worker_meta,
        SessionRuntimeConfig {
            data_dir: state.data_dir.clone(),
            extra_read_roots: vec![
                state
                    .data_dir
                    .join("sessions")
                    .join(&room_meta.session_id)
                    .join("attachments"),
            ],
            allowed_egress_hosts: cfg.allowed_egress_hosts,
            allow_private_egress_ips: cfg.allow_private_egress_ips,
            audit_store: Some(state.audit_store.clone()),
            mcp_hub: Some(state.mcp_hub.clone()),
            memory_store: Some(state.memory_store.clone()),
            hooks: Some(state.hooks.clone()),
            scheduler: Some(state.scheduler.clone()),
            notification_webhook_url: cfg.notification_webhook_url,
            agent_profile: Some(member.clone()),
            extra_egress_headers,
            bot_router: Some(state.bot_router.clone()),
            repo_ledger: Some(state.repo_ledger.clone()),
            is_group_session: true,
            default_speaker: Some(agent_to_speaker(member)),
            group_roster_block: Some(roster_block),
            caller_profile: Some(state.agent_store.resolve_principal(caller_id)),
        },
        state.llm.clone(),
        Arc::new(|_| {}),
    )
    .await?;

    state
        .sessions
        .insert(worker_sid.clone(), worker_handle.clone());
    state
        .bot_router
        .register_worker_session(cache_key, worker_sid);
    Ok(worker_handle)
}

/// Bridges an event emitted inside a worker session onto the composite group room session,
/// stamping `speaker`, enforcing `standing_grant_disabled_reason = "group-chat"`, and recording
/// approval routing back to `worker_session_id`.
pub fn bridge_worker_event_into_room(
    state: &GatewayState,
    room_handle: &SessionHandle,
    worker_session_id: &str,
    msg: EventMsg,
    speaker: &MessageAuthor,
) {
    match msg {
        EventMsg::ReasoningDelta { delta, .. } => {
            room_handle.emit_event_msg(EventMsg::ReasoningDelta {
                delta,
                speaker: Some(speaker.clone()),
            });
        }
        EventMsg::TextDelta { delta, .. } => {
            room_handle.emit_event_msg(EventMsg::TextDelta {
                delta,
                speaker: Some(speaker.clone()),
            });
        }
        EventMsg::ToolCallStarted {
            call_id,
            tool_name,
            args_summary,
            is_mutating,
            ..
        } => {
            room_handle.emit_event_msg(EventMsg::ToolCallStarted {
                call_id,
                tool_name,
                args_summary,
                is_mutating,
                speaker: Some(speaker.clone()),
            });
        }
        EventMsg::ToolOutputDelta {
            call_id,
            stream,
            chunk,
            ..
        } => {
            room_handle.emit_event_msg(EventMsg::ToolOutputDelta {
                call_id,
                stream,
                chunk,
                speaker: Some(speaker.clone()),
            });
        }
        EventMsg::FileDiffApplied {
            call_id,
            path,
            unified_diff,
            ..
        } => {
            room_handle.emit_event_msg(EventMsg::FileDiffApplied {
                call_id,
                path,
                unified_diff,
                speaker: Some(speaker.clone()),
            });
        }
        EventMsg::ApprovalRequired {
            approval_id,
            category,
            title,
            detail,
            command_or_origin,
            ..
        } => {
            state
                .group_pending_approvals
                .insert(approval_id.clone(), worker_session_id.to_string());
            room_handle.emit_event_msg(EventMsg::ApprovalRequired {
                approval_id,
                category,
                title,
                detail,
                command_or_origin,
                speaker: Some(speaker.clone()),
                standing_grant_disabled_reason: Some("group-chat".to_string()),
            });
        }
        _ => {}
    }
}

/// Spawns asynchronous execution of a human turn inside a composite Group Chat Room.
#[allow(clippy::too_many_arguments)]
pub fn spawn_group_user_turn(
    state: Arc<GatewayState>,
    room_handle: SessionHandle,
    group_profile: AgentProfile,
    caller_id: String,
    prompt: String,
    author: Option<MessageAuthor>,
    mentioned_agent_ids: Vec<String>,
    attachments: Vec<AttachmentRef>,
) {
    tokio::spawn(async move {
        let principal = state.agent_store.resolve_principal(&caller_id);
        let resolved_author = author.unwrap_or(MessageAuthor::Human {
            principal_id: principal.id.clone(),
            display_name: principal.display_name.clone(),
        });

        let mut members = Vec::new();
        for mid in &group_profile.member_agent_ids {
            if let Ok(Some(m)) = state.agent_store.get(mid) {
                members.push(m);
            }
        }
        if members.is_empty() {
            room_handle.emit_error("Group room has no valid member bots configured.".to_string());
            return;
        }

        let explicit_targets = extract_explicit_mentions(&prompt, &mentioned_agent_ids, &members);
        let has_explicit = !explicit_targets.is_empty();
        let explicit_ids: Vec<String> = explicit_targets.iter().map(|m| m.id.clone()).collect();
        let group_turn_id = format!("gturn_{}", &Uuid::new_v4().to_string()[..8]);
        let room_mode = room_handle.meta.lock().mode;

        room_handle.emit_event_msg(EventMsg::TurnStarted {
            turn_id: group_turn_id.clone(),
            user_prompt: prompt.clone(),
            mode: room_mode,
            author: Some(resolved_author.clone()),
            speaker: None,
            mentioned_agent_ids: explicit_ids,
            attachments: attachments.clone(),
            client_turn_id: None,
        });

        let targets: Vec<AgentProfile> = if has_explicit {
            explicit_targets
        } else {
            let primary_id = group_profile
                .primary_agent_id
                .as_deref()
                .or_else(|| members.first().map(|m| m.id.as_str()))
                .unwrap_or("");
            match members.iter().find(|m| m.id == primary_id) {
                Some(p) => vec![p.clone()],
                None => vec![members[0].clone()],
            }
        };

        let active_init: Vec<GroupMemberActivity> = targets
            .iter()
            .map(|m| GroupMemberActivity {
                agent_id: m.id.clone(),
                handle: m.handle.clone(),
                name: m.name.clone(),
                status: "thinking".to_string(),
                detail: Some(if !has_explicit {
                    "Primary lead triaging".to_string()
                } else {
                    "Direct @mention".to_string()
                }),
            })
            .collect();
        room_handle.emit_event_msg(EventMsg::GroupTurnStateChanged {
            active_members: active_init,
        });

        let author_tag = match &resolved_author {
            MessageAuthor::Human {
                principal_id,
                display_name,
            } => format!("[Group Message from {display_name} ({principal_id})]"),
            MessageAuthor::Agent { handle, name, .. } => {
                format!("[Group Message from @{handle} ({name})]")
            }
        };
        let room_sid = room_handle.meta.lock().session_id.clone();
        let contextual_prompt = if !has_explicit {
            format!(
                "{author_tag}\n[GroupRoom session_id={room_sid}]\n{prompt}"
            )
        } else {
            format!("{author_tag}\n{prompt}")
        };

        let mut futs = Vec::with_capacity(targets.len());
        for target in &targets {
            let st = state.clone();
            let rh = room_handle.clone();
            let gp = group_profile.clone();
            let ms = members.clone();
            let cid = caller_id.clone();
            let p_str = contextual_prompt.clone();
            let target_c = target.clone();
            let atts_c = attachments.clone();

            futs.push(tokio::spawn(async move {
                run_single_group_member_turn(st, rh, gp, target_c, ms, cid, p_str, atts_c).await
            }));
        }

        let mut combined_usage = TurnUsage {
            prompt_tokens: 0,
            completion_tokens: 0,
            cached_tokens: 0,
            estimated_context_pct: 0,
        };
        let mut final_end = TurnEndStatus::Completed;
        for f in futs {
            if let Ok(Ok(u)) = f.await {
                combined_usage.prompt_tokens += u.prompt_tokens;
                combined_usage.completion_tokens += u.completion_tokens;
                combined_usage.cached_tokens += u.cached_tokens;
                combined_usage.estimated_context_pct = combined_usage
                    .estimated_context_pct
                    .max(u.estimated_context_pct);
            } else {
                final_end = TurnEndStatus::Failed {
                    error: "One or more group member turns failed".to_string(),
                };
            }
        }

        room_handle.emit_event_msg(EventMsg::GroupTurnStateChanged {
            active_members: Vec::new(),
        });
        room_handle.emit_event_msg(EventMsg::TurnCompleted {
            turn_id: group_turn_id,
            usage: combined_usage,
            end: final_end,
            speaker: targets.first().map(agent_to_speaker),
        });
    });
}

async fn run_single_group_member_turn(
    state: Arc<GatewayState>,
    room_handle: SessionHandle,
    group_profile: AgentProfile,
    member: AgentProfile,
    all_members: Vec<AgentProfile>,
    caller_id: String,
    prompt: String,
    attachments: Vec<AttachmentRef>,
) -> anyhow::Result<TurnUsage> {
    let worker_h = ensure_group_worker_session(
        &state,
        &room_handle,
        &group_profile,
        &member,
        &all_members,
        &caller_id,
    )
    .await?;
    let worker_sid = worker_h.meta.lock().session_id.clone();
    let speaker = agent_to_speaker(&member);
    let baseline_seq = worker_h.meta.lock().last_seq;
    let mut rx = worker_h.subscribe();
    let my_client_turn_id = format!("gct_{}", Uuid::new_v4());

    worker_h.submit(Submission {
        id: format!("grp_sub_{}", Uuid::new_v4()),
        session_id: worker_sid.clone(),
        op: Op::UserTurn {
            prompt,
            author: None,
            mentioned_agent_ids: Vec::new(),
            reply_to_seq: None,
            attachments,
            client_turn_id: Some(my_client_turn_id.clone()),
        },
    })?;

    let mut active_turn_id: Option<String> = None;
    let mut final_usage = TurnUsage {
        prompt_tokens: 0,
        completion_tokens: 0,
        cached_tokens: 0,
        estimated_context_pct: 0,
    };

    let _ = tokio::time::timeout(Duration::from_secs(300), async {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if ev.seq <= baseline_seq {
                        continue;
                    }
                    match ev.msg {
                        EventMsg::TurnStarted {
                            turn_id,
                            client_turn_id,
                            ..
                        } => {
                            if active_turn_id.is_none()
                                && client_turn_id.as_deref() == Some(my_client_turn_id.as_str())
                            {
                                active_turn_id = Some(turn_id);
                            }
                        }
                        EventMsg::TurnCompleted { turn_id, usage, .. } => {
                            if active_turn_id.as_deref() == Some(turn_id.as_str()) {
                                final_usage = usage;
                                break;
                            }
                        }
                        other => {
                            if active_turn_id.is_some() {
                                bridge_worker_event_into_room(
                                    &state,
                                    &room_handle,
                                    &worker_sid,
                                    other,
                                    &speaker,
                                );
                            }
                        }
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
    .await;

    Ok(final_usage)
}
