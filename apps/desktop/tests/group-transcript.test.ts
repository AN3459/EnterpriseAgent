import test from 'node:test';
import assert from 'node:assert/strict';
import type { Event, MessageAuthor } from '../src/shared/ea-types.js';
import {
  createEmptyTranscriptState,
  reduceSessionEvent,
} from '../src/renderer/transcript-store/index.js';

function gev(seq: number, msg: Event['msg']): Event {
  return {
    seq,
    timestamp_ms: 1700000100000 + seq,
    session_id: 'ses_group',
    turn_id: 'gturn_1',
    msg,
  };
}

const boroSpeaker: MessageAuthor = {
  kind: 'agent',
  agent_id: 'agt_personal_muse',
  handle: 'boro',
  name: 'Boro · 波拉桑',
};

const secSpeaker: MessageAuthor = {
  kind: 'agent',
  agent_id: 'agt_security',
  handle: 'security',
  name: 'OSS Security Engineer',
};

const humanAuthor: MessageAuthor = {
  kind: 'human',
  principal_id: 'usr_owner',
  display_name: 'Alice',
};

test('reduceSessionEvent groups interleaved multi-bot group chat events by speaker', () => {
  let state = createEmptyTranscriptState('ses_group');

  const events: Event[] = [
    gev(1, {
      type: 'turn_started',
      turn_id: 'gturn_1',
      user_prompt: 'Inspect CVE and summarize release readiness',
      mode: 'execute',
      author: humanAuthor,
      mentioned_agent_ids: [],
    }),
    gev(2, {
      type: 'group_turn_state_changed',
      active_members: [
        {
          agent_id: 'agt_personal_muse',
          handle: 'boro',
          name: 'Boro · 波拉桑',
          status: 'thinking',
          detail: 'Primary lead triaging',
        },
        {
          agent_id: 'agt_security',
          handle: 'security',
          name: 'OSS Security Engineer',
          status: 'running_tool',
          detail: 'Scanning lockfile',
        },
      ],
    }),
    gev(3, { type: 'text_delta', delta: 'Delegating scan to ', speaker: boroSpeaker }),
    gev(4, { type: 'text_delta', delta: 'Checking Cargo.lock ', speaker: secSpeaker }),
    gev(5, { type: 'text_delta', delta: '@security.', speaker: boroSpeaker }),
    gev(6, {
      type: 'tool_call_started',
      call_id: 'c_sec_1',
      tool_name: 'Shell',
      args_summary: 'cargo audit',
      is_mutating: false,
      speaker: secSpeaker,
    }),
    gev(7, { type: 'text_delta', delta: '-> 0 critical CVEs.', speaker: secSpeaker }),
    gev(8, {
      type: 'approval_required',
      approval_id: 'apr_group_1',
      category: 'shell_command',
      title: 'Run cargo update',
      detail: 'Update dependencies in shared workspace',
      command_or_origin: 'cargo update',
      speaker: secSpeaker,
      standing_grant_disabled_reason: 'group-chat',
    }),
    gev(9, {
      type: 'turn_completed',
      turn_id: 'gturn_1',
      status: 'completed',
      usage: {
        prompt_tokens: 240,
        completion_tokens: 90,
        cached_tokens: 40,
        estimated_context_pct: 18,
      },
    }),
  ];

  for (const e of events) {
    state = reduceSessionEvent(state, e);
  }

  assert.equal(state.turnActive, false);
  assert.equal(state.groupActiveMembers.length, 0);

  const userItems = state.items.filter((i) => i.kind === 'user');
  assert.equal(userItems.length, 1);
  assert.deepEqual(userItems[0].author, humanAuthor);

  const assistantTurns = state.items.filter((i) => i.kind === 'assistant-turn');
  assert.equal(assistantTurns.length, 2);

  assert.equal(assistantTurns[0].speaker?.kind, 'agent');
  if (assistantTurns[0].speaker?.kind === 'agent') {
    assert.equal(assistantTurns[0].speaker.agent_id, 'agt_personal_muse');
  }
  assert.equal(assistantTurns[0].text, 'Delegating scan to @security.');
  assert.equal(assistantTurns[0].status, 'completed');

  assert.equal(assistantTurns[1].speaker?.kind, 'agent');
  if (assistantTurns[1].speaker?.kind === 'agent') {
    assert.equal(assistantTurns[1].speaker.agent_id, 'agt_security');
  }
  assert.equal(assistantTurns[1].text, 'Checking Cargo.lock -> 0 critical CVEs.');
  assert.equal(assistantTurns[1].tools.length, 1);
  assert.equal(assistantTurns[1].status, 'completed');

  const approvalItem = state.items.find((i) => i.kind === 'approval');
  assert.ok(approvalItem && approvalItem.kind === 'approval');
  assert.equal(approvalItem.approval.standingGrantDisabledReason, 'group-chat');
  assert.equal(approvalItem.approval.speaker?.kind, 'agent');
});
