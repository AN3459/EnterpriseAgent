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

use ea_core::read_rollout_events_after;

use ea_core::{SessionHandle, SessionRuntimeConfig};
use ea_protocol::{
    AgentProfile, AttachmentRef, EventMsg, GroupMemberActivity, MessageAuthor, Op, Submission,
    TurnEndStatus, TurnUsage,
};
use uuid::Uuid;

use crate::GatewayState;

/// One human/agent message retained in the in-process room transcript for incremental context.
#[derive(Debug, Clone)]
pub struct RoomSharedMessage {
    /// Monotonic room message sequence (independent from rollout event seq).
    pub seq: u64,
    /// Latest room rollout event sequence associated with this message, when known.
    pub event_seq: u64,
    /// `human` | `agent`
    pub speaker_kind: String,
    pub speaker_id: String,
    pub speaker_handle: String,
    pub speaker_name: String,
    pub text: String,
    /// Only settled turns enter the incremental shared context (never an in-flight human turn).
    pub completed: bool,
}

pub fn append_room_message(
    state: &GatewayState,
    room_session_id: &str,
    event_seq: u64,
    speaker_kind: &str,
    speaker_id: &str,
    speaker_handle: &str,
    speaker_name: &str,
    text: &str,
) -> RoomSharedMessage {
    use std::sync::atomic::Ordering;
    let seq = state.room_message_counter.fetch_add(1, Ordering::SeqCst) + 1;
    let msg = RoomSharedMessage {
        seq,
        event_seq,
        speaker_kind: speaker_kind.to_string(),
        speaker_id: speaker_id.to_string(),
        speaker_handle: speaker_handle.to_string(),
        speaker_name: speaker_name.to_string(),
        text: text.to_string(),
        completed: speaker_kind == "agent",
    };
    state
        .room_shared_messages
        .entry(room_session_id.to_string())
        .or_default()
        .push(msg.clone());
    msg
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn format_room_shared_context(
    state: &GatewayState,
    group: &AgentProfile,
    room_session_id: &str,
    current_member: &AgentProfile,
    members: &[AgentProfile],
    reply_to: Option<&RoomSharedMessage>,
) -> String {
    let cursor = state
        .room_member_cursors
        .get(&(room_session_id.to_string(), current_member.id.clone()))
        .map(|v| *v)
        .unwrap_or(0);
    let messages = state
        .room_shared_messages
        .get(room_session_id)
        .map(|rows| {
            rows.iter()
                .filter(|m| m.seq > cursor && m.completed)
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if messages.is_empty() && reply_to.is_none() {
        return String::new();
    }
    let mut lines = vec![format!(
        "<room_shared_context room_id=\"{}\" room_session_id=\"{}\" room_name=\"{}\">",
        group.id,
        room_session_id,
        xml_escape(&group.name)
    )];
    lines.push("  <peers>".to_string());
    for peer in members {
        lines.push(format!(
            "    <peer id=\"{}\" handle=\"@{}\" name=\"{}\">{}</peer>",
            peer.id,
            xml_escape(&peer.handle),
            xml_escape(&peer.name),
            xml_escape(peer.description.trim())
        ));
    }
    lines.push("  </peers>".to_string());
    lines.push("  <new_messages>".to_string());
    for msg in &messages {
        let is_self = msg.speaker_kind == "agent" && msg.speaker_id == current_member.id;
        lines.push(format!(
            "    <msg speaker_kind=\"{}\" speaker_name=\"{}\" is_self=\"{}\">{}</msg>",
            msg.speaker_kind,
            xml_escape(&msg.speaker_name),
            is_self,
            xml_escape(&msg.text)
        ));
    }
    lines.push("  </new_messages>".to_string());
    if let Some(msg) = reply_to {
        let is_self = msg.speaker_kind == "agent" && msg.speaker_id == current_member.id;
        let speaker_name = if msg.speaker_kind == "agent" {
            format!("@{}", msg.speaker_handle)
        } else {
            msg.speaker_name.clone()
        };
        lines.push(format!(
            "  <reply_to speaker_kind=\"{}\" speaker_name=\"{}\" is_self=\"{}\">{}</reply_to>",
            msg.speaker_kind,
            xml_escape(&speaker_name),
            is_self,
            xml_escape(&msg.text)
        ));
    }
    lines.push("</room_shared_context>".to_string());
    lines.join("\n")
}

pub fn latest_room_message_seq(state: &GatewayState, room_session_id: &str) -> u64 {
    state
        .room_shared_messages
        .get(room_session_id)
        .and_then(|rows| rows.last().map(|m| m.seq))
        .unwrap_or(0)
}

fn find_message_by_event_or_seq(
    state: &GatewayState,
    room_session_id: &str,
    seq: u64,
) -> Option<RoomSharedMessage> {
    state
        .room_shared_messages
        .get(room_session_id)
        .and_then(|rows| {
            rows.iter()
                .rev()
                .find(|m| m.event_seq == seq || m.seq == seq)
                .cloned()
        })
}

fn reply_message_from_event(ev: &ea_protocol::Event) -> Option<RoomSharedMessage> {
    match &ev.msg {
        EventMsg::TurnStarted {
            user_prompt,
            author,
            speaker,
            ..
        } => {
            let (kind, id, handle, name) = match speaker.as_ref().or(author.as_ref())? {
                MessageAuthor::Human {
                    principal_id,
                    display_name,
                    employee_id,
                    ..
                } => {
                    let name = employee_id
                        .as_deref()
                        .filter(|e| !e.trim().is_empty())
                        .map(|e| format!("{display_name} ({e})"))
                        .unwrap_or_else(|| display_name.clone());
                    ("human", principal_id.clone(), String::new(), name)
                }
                MessageAuthor::Agent {
                    agent_id,
                    handle,
                    name,
                } => ("agent", agent_id.clone(), handle.clone(), name.clone()),
            };
            Some(RoomSharedMessage {
                seq: 0,
                event_seq: ev.seq,
                speaker_kind: kind.to_string(),
                speaker_id: id,
                speaker_handle: handle,
                speaker_name: name,
                text: user_prompt.clone(),
                completed: true,
            })
        }
        EventMsg::TextDelta { delta, speaker } => {
            let MessageAuthor::Agent {
                agent_id,
                handle,
                name,
            } = speaker.as_ref()?
            else {
                return None;
            };
            Some(RoomSharedMessage {
                seq: 0,
                event_seq: ev.seq,
                speaker_kind: "agent".to_string(),
                speaker_id: agent_id.clone(),
                speaker_handle: handle.clone(),
                speaker_name: name.clone(),
                text: delta.clone(),
                completed: true,
            })
        }
        _ => None,
    }
}

fn resolve_reply_message(
    state: &GatewayState,
    room_handle: &SessionHandle,
    reply_to_seq: u64,
) -> Option<RoomSharedMessage> {
    let room_session_id = room_handle.meta.lock().session_id.clone();
    if let Some(msg) = find_message_by_event_or_seq(state, &room_session_id, reply_to_seq) {
        return Some(msg);
    }
    read_rollout_events_after(room_handle.rollout_path(), reply_to_seq.saturating_sub(1))
        .into_iter()
        .find(|ev| ev.seq == reply_to_seq)
        .and_then(|ev| reply_message_from_event(&ev))
}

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
    _caller_id: &str,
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
    // Shared group workers serve every human in the room and never belong to one employee.
    worker_meta.caller_id = None;
    worker_meta.caller_display_name = None;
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
            review_store: Some(state.reviews.clone()),
            // Group workers are reused across human speakers; never bake one caller's manager
            // privilege into the shared worker. All Agent-scope learning enters review.
            caller_can_manage_agent: false,
            soul_updater: Some(Arc::new(crate::soul::GatewaySoulUpdater::new(Arc::downgrade(&state)))),
            notify_sink: Some(crate::notifications::notification_sink(Arc::downgrade(&state))),
            approval_notify: Some(crate::notifications::approval_notifier(Arc::downgrade(&state))),
            explicit_notified: Arc::new(std::sync::atomic::AtomicBool::new(false)),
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
            caller_profile: None,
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
    requested_by: &str,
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
            state
                .group_approval_requesters
                .insert(approval_id.clone(), requested_by.to_string());
            room_handle.emit_event_msg(EventMsg::ApprovalRequired {
                approval_id,
                category,
                title,
                detail,
                command_or_origin,
                speaker: Some(speaker.clone()),
                standing_grant_disabled_reason: Some("group-chat".to_string()),
                requested_by: (!requested_by.is_empty()).then(|| requested_by.to_string()),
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
    mentioned_agent_ids: Vec<String>,
    reply_to_seq: Option<u64>,
    attachments: Vec<AttachmentRef>,
) {
    tokio::spawn(async move {
        let principal = state.agent_store.resolve_principal(&caller_id);
        // Never trust a client-supplied author; the gateway already re-stamped the submission and
        // the group room uses the same authenticated principal for its room events.
        let resolved_author = MessageAuthor::from_principal(&principal);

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

        let room_sid = room_handle.meta.lock().session_id.clone();
        let reply_msg = reply_to_seq.and_then(|seq| resolve_reply_message(&state, &room_handle, seq));
        let reply_target = reply_msg.as_ref().and_then(|msg| {
            if msg.speaker_kind == "agent" {
                members.iter().find(|m| m.id == msg.speaker_id).cloned()
            } else {
                None
            }
        });

        let explicit_targets = extract_explicit_mentions(&prompt, &mentioned_agent_ids, &members);
        let has_explicit = !explicit_targets.is_empty();
        let mut mention_ids: Vec<String> = explicit_targets.iter().map(|m| m.id.clone()).collect();
        if let Some(target) = &reply_target
            && !mention_ids.contains(&target.id)
        {
            mention_ids.push(target.id.clone());
        }
        let group_turn_id = format!("gturn_{}", &Uuid::new_v4().to_string()[..8]);
        let room_mode = room_handle.meta.lock().mode;

        room_handle.emit_event_msg(EventMsg::TurnStarted {
            turn_id: group_turn_id.clone(),
            user_prompt: prompt.clone(),
            mode: room_mode,
            author: Some(resolved_author.clone()),
            speaker: None,
            mentioned_agent_ids: mention_ids,
            attachments: attachments.clone(),
            client_turn_id: None,
            display_text: None,
            initiator: Some("group_message".to_string()),
        });
        let human_event_seq = room_handle.meta.lock().last_seq;
        let (human_id, human_name) = match &resolved_author {
            MessageAuthor::Human {
                principal_id,
                display_name,
                employee_id,
                ..
            } => {
                let name = employee_id
                    .as_deref()
                    .filter(|e| !e.trim().is_empty())
                    .map(|e| format!("{display_name} ({e})"))
                    .unwrap_or_else(|| display_name.clone());
                (principal_id.clone(), name)
            }
            MessageAuthor::Agent { agent_id, name, .. } => (agent_id.clone(), name.clone()),
        };
        append_room_message(
            &state,
            &room_sid,
            human_event_seq,
            "human",
            &human_id,
            "",
            &human_name,
            &prompt,
        );

        let targets: Vec<AgentProfile> = if has_explicit {
            explicit_targets
        } else if let Some(target) = reply_target.clone() {
            vec![target]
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

        let route_detail = if !has_explicit && reply_msg.is_some() {
            "Reply-to routing"
        } else if has_explicit {
            "Direct @mention"
        } else {
            "Primary lead triaging"
        };
        let active_init: Vec<GroupMemberActivity> = targets
            .iter()
            .map(|m| GroupMemberActivity {
                agent_id: m.id.clone(),
                handle: m.handle.clone(),
                name: m.name.clone(),
                status: "thinking".to_string(),
                detail: Some(route_detail.to_string()),
            })
            .collect();
        room_handle.emit_event_msg(EventMsg::GroupTurnStateChanged {
            active_members: active_init,
        });

        let author_tag = match &resolved_author {
            MessageAuthor::Human {
                principal_id,
                display_name,
                ..
            } => format!("[Group Message from {display_name} ({principal_id})]"),
            MessageAuthor::Agent { handle, name, .. } => {
                format!("[Group Message from @{handle} ({name})]")
            }
        };
        let speaker_block = match &resolved_author {
            MessageAuthor::Human {
                principal_id,
                display_name,
                employee_id,
                role_title,
                department,
            } => format!(
                "<current_speaker principal_id=\"{}\" employee_id=\"{}\" name=\"{}\" role=\"{}\" department=\"{}\" />",
                xml_escape(principal_id),
                xml_escape(employee_id.as_deref().unwrap_or("")),
                xml_escape(display_name),
                xml_escape(role_title.as_deref().unwrap_or("")),
                xml_escape(department.as_deref().unwrap_or(""))
            ),
            MessageAuthor::Agent {
                agent_id,
                handle,
                name,
            } => format!(
                "<current_speaker agent_id=\"{}\" handle=\"@{}\" name=\"{}\" />",
                xml_escape(agent_id),
                xml_escape(handle),
                xml_escape(name)
            ),
        };
        let context_cursor = latest_room_message_seq(&state, &room_sid);

        let mut futs = Vec::with_capacity(targets.len());
        for target in &targets {
            let st = state.clone();
            let rh = room_handle.clone();
            let gp = group_profile.clone();
            let ms = members.clone();
            let cid = caller_id.clone();
            let target_c = target.clone();
            let atts_c = attachments.clone();
            let reply_for_context = reply_msg.clone();
            let shared_context = format_room_shared_context(
                &state,
                &group_profile,
                &room_sid,
                target,
                &members,
                reply_for_context.as_ref(),
            );
            let room_note = if has_explicit || reply_msg.is_some() {
                String::new()
            } else {
                format!("\n[GroupRoom session_id={room_sid}]")
            };
            let p_str = if shared_context.is_empty() {
                format!("{speaker_block}\n{author_tag}{room_note}\n{prompt}")
            } else {
                format!("{speaker_block}\n{shared_context}\n{author_tag}{room_note}\n{prompt}")
            };
            futs.push((
                target.id.clone(),
                tokio::spawn(async move {
                    run_single_group_member_turn(
                        st,
                        rh,
                        gp,
                        target_c,
                        ms,
                        cid,
                        p_str,
                        atts_c,
                        context_cursor,
                    )
                    .await
                }),
            ));
        }

        let mut combined_usage = TurnUsage {
            prompt_tokens: 0,
            completion_tokens: 0,
            cached_tokens: 0,
            estimated_context_pct: 0,
        };
        let mut final_end = TurnEndStatus::Completed;
        for (target_id, f) in futs {
            if let Ok(Ok(u)) = f.await {
                combined_usage.prompt_tokens += u.prompt_tokens;
                combined_usage.completion_tokens += u.completion_tokens;
                combined_usage.cached_tokens += u.cached_tokens;
                combined_usage.estimated_context_pct = combined_usage
                    .estimated_context_pct
                    .max(u.estimated_context_pct);
                state
                    .room_member_cursors
                    .insert((room_sid.clone(), target_id), context_cursor);
            } else {
                final_end = TurnEndStatus::Failed {
                    error: "One or more group member turns failed".to_string(),
                };
            }
        }

        if let Some(mut rows) = state.room_shared_messages.get_mut(&room_sid)
            && let Some(msg) = rows.iter_mut().find(|m| m.event_seq == human_event_seq && !m.completed)
        {
            msg.completed = true;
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

#[allow(clippy::too_many_arguments)]
async fn run_single_group_member_turn(
    state: Arc<GatewayState>,
    room_handle: SessionHandle,
    group_profile: AgentProfile,
    member: AgentProfile,
    all_members: Vec<AgentProfile>,
    caller_id: String,
    prompt: String,
    attachments: Vec<AttachmentRef>,
    context_cursor: u64,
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
            author: Some(MessageAuthor::from_principal(
                &state.agent_store.resolve_principal(&caller_id),
            )),
            mentioned_agent_ids: Vec::new(),
            reply_to_seq: None,
            attachments,
            client_turn_id: Some(my_client_turn_id.clone()),
            display_text: None,
            initiator: None,
        },
    })?;

    let mut active_turn_id: Option<String> = None;
    let mut final_usage = TurnUsage {
        prompt_tokens: 0,
        completion_tokens: 0,
        estimated_context_pct: 0,
        cached_tokens: 0,
    };
    let mut text_acc = String::new();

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
                                if let EventMsg::TextDelta { ref delta, .. } = other {
                                    text_acc.push_str(delta);
                                }
                                bridge_worker_event_into_room(
                                    &state,
                                    &room_handle,
                                    &worker_sid,
                                    other,
                                    &speaker,
                                    &caller_id,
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

    let room_sid = room_handle.meta.lock().session_id.clone();
    let trimmed = text_acc.trim();
    let status = if trimmed.eq_ignore_ascii_case("[PASS]") {
        "pass"
    } else {
        "completed"
    };
    if status != "pass" && !trimmed.is_empty() {
        let event_seq = room_handle.meta.lock().last_seq;
        append_room_message(
            &state,
            &room_sid,
            event_seq,
            "agent",
            &member.id,
            &member.handle,
            &member.name,
            trimmed,
        );
    }
    room_handle.emit_event_msg(EventMsg::GroupMemberSettlement {
        agent_id: member.id.clone(),
        handle: member.handle.clone(),
        name: member.name.clone(),
        status: status.to_string(),
        detail: (status == "pass").then(|| "silent acknowledgement".to_string()),
    });
    state
        .room_member_cursors
        .insert((room_sid, member.id.clone()), context_cursor);
    Ok(final_usage)
}
