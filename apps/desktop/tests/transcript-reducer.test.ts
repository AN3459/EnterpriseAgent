import test from 'node:test';
import assert from 'node:assert/strict';
import type { Event } from '../src/shared/ea-types.js';
import {
  TranscriptStoreRegistry,
  createEmptyTranscriptState,
  getVisibleTranscriptItems,
  reduceSessionEvent,
} from '../src/renderer/transcript-store/index.js';

function ev(seq: number, msg: Event['msg']): Event {
  return {
    seq,
    timestamp_ms: 1700000000000 + seq,
    session_id: 'ses_test',
    turn_id: 'turn_1',
    msg,
  };
}

test('reduceSessionEvent deduplicates monotonic seq and builds full turn transcript', () => {
  let state = createEmptyTranscriptState('ses_test');

  const events: Event[] = [
    ev(1, { type: 'turn_started', turn_id: 'turn_1', user_prompt: 'Fix CVE', mode: 'execute' }),
    ev(2, { type: 'reasoning_delta', delta: 'Checking ' }),
    ev(3, { type: 'reasoning_delta', delta: 'Cargo.lock' }),
    ev(4, { type: 'text_delta', delta: 'Upgrading crate.' }),
    ev(5, {
      type: 'tool_call_started',
      call_id: 'call_1',
      tool_name: 'Shell',
      args_summary: 'cargo audit',
      is_mutating: false,
    }),
    ev(6, { type: 'tool_output_delta', call_id: 'call_1', stream: 'stdout', chunk: '0 vulns\n' }),
    ev(7, {
      type: 'file_diff_applied',
      call_id: 'call_2',
      path: 'Cargo.toml',
      unified_diff: '+openssl = "0.10.66"',
    }),
    ev(8, {
      type: 'approval_required',
      approval_id: 'apr_1',
      category: 'shell_command',
      title: 'Run cargo test',
      detail: 'Execute unit tests',
      command_or_origin: 'cargo test',
    }),
    ev(9, {
      type: 'approval_resolved',
      approval_id: 'apr_1',
      decision: { kind: 'allow_for_session' },
    }),
    ev(10, {
      type: 'checkpoint_created',
      checkpoint_id: 'cp_1',
      label: 'after fix',
      files_changed: ['Cargo.toml'],
      created_at_ms: 1700000000010,
    }),
    ev(11, {
      type: 'turn_completed',
      turn_id: 'turn_1',
      status: 'completed',
      usage: {
        prompt_tokens: 100,
        completion_tokens: 50,
        cached_tokens: 20,
        estimated_context_pct: 12.5,
      },
    }),
  ];

  for (const item of events) {
    state = reduceSessionEvent(state, item);
  }

  // Replaying duplicate seq must be a no-op
  const afterReplay = reduceSessionEvent(state, events[3]);
  assert.equal(afterReplay, state);

  assert.equal(state.maxSeq, 11);
  assert.equal(state.turnActive, false);
  assert.equal(state.silentCompactionCount, 0);
  assert.equal(state.checkpoints.length, 1);

  // Silent background compaction updates seq and silentCompactionCount without adding noisy chat items
  const beforeLen = state.items.length;
  state = reduceSessionEvent(
    state,
    ev(12, {
      type: 'context_compacted',
      before_tokens: 92000,
      after_tokens: 18000,
      summary: 'Silent background summary',
    }),
  );
  assert.equal(state.silentCompactionCount, 1);
  assert.equal(state.items.length, beforeLen);

  // Mid-turn steer interjections render cleanly as natural user messages
  state = reduceSessionEvent(
    state,
    ev(13, { type: 'steer_applied', message: 'Please also double check the release notes.' }),
  );
  const steerAsUser = state.items.at(-1);
  assert.equal(steerAsUser?.kind, 'user');
  if (steerAsUser?.kind === 'user') {
    assert.equal(steerAsUser.prompt, 'Please also double check the release notes.');
  }

  assert.equal(state.items[0].kind, 'user');
  const assistant = state.items[1];
  assert.equal(assistant.kind, 'assistant-turn');
  if (assistant.kind === 'assistant-turn') {
    assert.equal(assistant.reasoning, 'Checking Cargo.lock');
    assert.equal(assistant.text, 'Upgrading crate.');
    assert.equal(assistant.tools.length, 1);
    assert.equal(assistant.tools[0].output, '0 vulns\n');
    assert.equal(assistant.diffs.length, 1);
    assert.equal(assistant.status, 'completed');
  }

  const approval = state.items[2];
  assert.equal(approval.kind, 'approval');
  if (approval.kind === 'approval') {
    assert.deepEqual(approval.approval.resolvedDecision, { kind: 'allow_for_session' });
  }

  const reg = new TranscriptStoreRegistry();
  reg.applyEvent('ses_test', events[0]);
  assert.equal(reg.getOrCreate('ses_test').get().turnActive, true);
  reg.delete('ses_test');
  assert.equal(reg.getOrCreate('ses_test').get().turnActive, false);
});

test('getVisibleTranscriptItems hides resolved approval cards and empty settled placeholders', () => {
  let state = createEmptyTranscriptState('ses_ux');

  state = reduceSessionEvent(
    state,
    ev(1, {
      type: 'turn_started',
      turn_id: 'turn_1',
      user_prompt: 'Check remote API',
      mode: 'execute',
    }),
  );
  state = reduceSessionEvent(
    state,
    ev(2, {
      type: 'approval_required',
      approval_id: 'apr_net_1',
      category: 'network_egress',
      title: 'Allow web_fetch to example.com',
      detail: 'Outbound fetch',
      command_or_origin: 'example.com',
    }),
  );

  // Pending approval card is visible while awaiting user decision
  const whilePending = getVisibleTranscriptItems(state.items);
  assert.equal(
    whilePending.some((it) =>
      it.kind === 'approval' && it.approval.approvalId === 'apr_net_1' &&
      it.approval.turnId === 'turn_1',
    ),
    true,
  );

  // Once approved, the permission card vanishes from visible chat history immediately
  state = reduceSessionEvent(
    state,
    ev(3, {
      type: 'approval_resolved',
      approval_id: 'apr_net_1',
      decision: { kind: 'approve_once' },
    }),
  );
  const afterApproved = getVisibleTranscriptItems(state.items);
  assert.equal(
    afterApproved.some((it) => it.kind === 'approval'),
    false,
  );

  // Empty settled assistant placeholder is also pruned from visible stream
  state = reduceSessionEvent(
    state,
    ev(4, {
      type: 'turn_completed',
      turn_id: 'turn_1',
      status: 'completed',
      usage: {
        prompt_tokens: 10,
        completion_tokens: 0,
        cached_tokens: 0,
        estimated_context_pct: 1,
      },
    }),
  );
  const afterEmptyComplete = getVisibleTranscriptItems(state.items);
  assert.equal(
    afterEmptyComplete.some((it) => it.kind === 'assistant-turn'),
    false,
  );
});

test('reduceSessionEvent updates and clears repo_peer_activity', () => {
  let state = createEmptyTranscriptState('ses_self');
  assert.equal(state.peerActivity, null);

  state = reduceSessionEvent(
    state,
    ev(1, {
      type: 'repo_peer_activity',
      repo_cwd: '/tmp/repo',
      overlap_hint: 'Alice Chen (@sec-fixer) may have an overlapping task',
      peers: [
        {
          session_id: 'ses_peer_alice',
          agent_id: 'agt_team_sec_fixer',
          agent_handle: 'sec-fixer',
          caller_id: 'usr_alice',
          caller_display_name: 'Alice Chen',
          isolated_worktree: true,
          status: 'running',
          prompt_summary: 'Patch lodash vulnerability',
          touched_files: ['package.json'],
          started_at_ms: 1700000000000,
          updated_at_ms: 1700000000001,
        },
      ],
    }),
  );

  assert.equal(state.peerActivity?.repoCwd, '/tmp/repo');
  assert.equal(state.peerActivity?.peers.length, 1);
  assert.equal(state.peerActivity?.peers[0].caller_display_name, 'Alice Chen');
  assert.match(state.peerActivity?.overlapHint ?? '', /Alice Chen/);

  state = reduceSessionEvent(
    state,
    ev(2, {
      type: 'repo_peer_activity',
      repo_cwd: '/tmp/repo',
      overlap_hint: null,
      peers: [],
    }),
  );
  assert.equal(state.peerActivity, null);
});

test('only scheduled turns can localize the generated routine fallback', () => {
  const raw = 'Routine **Release report** finished with status `completed`.';
  const started = reduceSessionEvent(
    createEmptyTranscriptState('ses_test'),
    ev(1, {
      type: 'turn_started',
      turn_id: 'turn_1',
      user_prompt: raw,
      mode: 'execute',
      initiator: 'proactive_routine',
    }),
  );
  const proactive = started.items.find((item) => item.kind === 'proactive');
  assert.equal(proactive?.title, '');
  const assistant = reduceSessionEvent(
    started,
    ev(2, { type: 'text_delta', delta: raw }),
  ).items.find((item) => item.kind === 'assistant-turn');
  assert.equal(assistant?.proactiveRoutine, true);
  assert.equal(assistant?.text, raw);
  const userChat = reduceSessionEvent(
    createEmptyTranscriptState('ses_test'),
    ev(1, {
      type: 'turn_started',
      turn_id: 'turn_1',
      user_prompt: raw,
      mode: 'execute',
    }),
  );
  assert.equal(
    userChat.items.find((item) => item.kind === 'assistant-turn')?.proactiveRoutine,
    undefined,
  );
});

const failedUsage = { prompt_tokens: 24861, completion_tokens: 4096, cached_tokens: 0, estimated_context_pct: 91 };
const cutoff = 'malformed response: output_truncated';

test('legacy failure across checkpoint and speakers settles once and retains independent warnings', () => {
  const events: Event['msg'][] = [
    { type: 'turn_started', turn_id: 'turn_1', user_prompt: 'Review', mode: 'execute' },
    { type: 'text_delta', delta: 'Checking', speaker: {kind:'agent',agent_id:'a',handle:'a',name:'A'} },
    { type: 'reasoning_delta', delta: 'Draft', speaker: {kind:'agent',agent_id:'b',handle:'b',name:'B'} },
    { type: 'error', message: 'memory_write_failed' },
    { type: 'error', message: cutoff },
    { type: 'checkpoint_created', checkpoint_id: 'cp', label: 'step', files_changed: [], created_at_ms: 1 },
    { type: 'turn_completed', turn_id: 'turn_1', status: 'failed', error: cutoff, usage: failedUsage },
  ];
  let state = createEmptyTranscriptState('ses_test');
  for (const [i, msg] of events.entries()) {
    state = reduceSessionEvent(state, {...ev(i+1, msg), turn_id: undefined});
  }
  state = reduceSessionEvent(state, ev(8, {type: 'error', message: cutoff}));
  const turns = state.items.filter(t => t.kind === 'assistant-turn');
  assert.deepEqual(turns.map(t => t.status), ['failed', 'failed']);
  assert.deepEqual(turns.map(t => t.error), [undefined, cutoff]);
  assert.deepEqual(turns.map(t => t.usage), [undefined, failedUsage]);
  assert.deepEqual(state.items.filter(t => t.kind === 'error').map(t => t.message), ['memory_write_failed']);
});

test('duplicate starts and delayed events never settle or append to the newer turn', () => {
  let state = createEmptyTranscriptState('ses_test');
  const first = {type: 'turn_started', turn_id:'turn_1', user_prompt:'one', mode:'execute'} as const;
  const done = {type:'turn_completed', turn_id:'turn_1', status:'failed', error:cutoff, usage:failedUsage} as const;
  for (const event of [
    ev(1, first), ev(2, first), ev(3, done),
    {...ev(4, {...first, turn_id:'two', user_prompt:'two'}), turn_id:'two'},
    ev(5, done), ev(6, {type:'text_delta',delta:'late'}),
    {...ev(7, {type:'turn_completed', turn_id:'missing', status:'completed', usage:failedUsage}), turn_id:undefined},
  ]) state = reduceSessionEvent(state, event);
  assert.equal(state.activeTurnId, 'two');
  assert.equal(state.turnActive, true);
  assert.deepEqual(state.items.filter(t=>t.kind==='assistant-turn').map(t=>[t.status,t.text]), [['failed',''],['running','']]);
  state = reduceSessionEvent(state, {...ev(8, {...done, turn_id:'two'}), turn_id:'two'});
  assert.equal(state.items.filter(t=>t.kind==='assistant-turn' && t.error===cutoff).length,2);
});

test('replayed final input receipts are never shown as still waiting', () => {
  let state = createEmptyTranscriptState('ses_test');
  for (const [i, status] of (['completed','rejected','cancelled'] as const).entries()) {
    state = reduceSessionEvent(state, ev(i+1, {
      type:'input_accepted',session_id:'ses_test',client_turn_id:String(i),server_seq:i+1,
      state:status,reason_code:'settled',
    }));
  }
  assert.deepEqual(state.items.filter(t=>t.kind==='user').map(t=>t.deliveryState), ['consumed','failed','failed']);
});

test('new segments and completed turns clear pressure without dropping the active turn', () => {
  let state = createEmptyTranscriptState('ses_test');
  state = reduceSessionEvent(state, ev(1, {
    type: 'turn_started', turn_id: 'turn_1', user_prompt: 'work', mode: 'execute',
  }));
  const update = { type: 'subagent_update', subagent_id: 'turn_1', role: 'task_progress', status: 'finishing' } as const;
  state = reduceSessionEvent(state, ev(2, update));
  assert.equal(state.taskPhase, 'finishing');
  state = reduceSessionEvent(state, ev(3, { ...update, role: 'task_segment', status: '2' }));
  assert.equal(state.taskPhase, undefined);
  assert.equal(state.segment, 2);
  assert.equal(state.activeTurnId, 'turn_1');
  state = reduceSessionEvent(state, ev(4, update));
  state = reduceSessionEvent(state, ev(5, {
    type: 'turn_completed', turn_id: 'turn_1', status: 'completed', usage: failedUsage,
  }));
  assert.equal(state.taskPhase, undefined);
  assert.equal(state.turnActive, false);
});

test('replayed task metadata calls remain one tool entry without a chat message', () => {
  const first = reduceSessionEvent(createEmptyTranscriptState('ses_test'),
    ev(1, { type: 'turn_started', turn_id: 'turn_1', user_prompt: '继续', mode: 'execute' }));
  const lookup = ev(2, { type: 'tool_call_started', call_id: 'lookup',
    tool_name: 'task_state', args_summary: '', is_mutating: false });
  const state = reduceSessionEvent(reduceSessionEvent(first, lookup), lookup);
  assert.equal(state.items.length, 2);
  const assistant = state.items[1];
  assert.equal(assistant.kind, 'assistant-turn');
  if (assistant.kind === 'assistant-turn') {
    assert.deepEqual(assistant.tools.map(t => t.toolName), ['task_state']);
    assert.equal(assistant.text, '');
  }
});

test('memory receipt survives replay without assistant prose and only binds to its call', () => {
  let state = createEmptyTranscriptState('ses_test');
  const call = { type: 'tool_call_started', tool_name: 'memory_save', args_summary: 'key=test', is_mutating: true } as const;
  const delta = { type: 'tool_output_delta', stream: 'memory_receipt', call_id: 'second' } as const;
  const receipt = { status: 'saved', scope: 'user', id: 'mem_1' };
  for (const event of [
    ev(1, {type:'turn_started', turn_id:'turn_1', user_prompt:'remember', mode:'execute'}),
    ev(2, {...call, call_id:'first'}),
    ev(3, {...call, call_id:'second'}),
    ev(4, {...delta, call_id:'first', chunk:'{"status":"saved"}'}),
    ev(5, {...delta, chunk:JSON.stringify({...receipt, content:'never persist this field'})}),
    ev(5, {...delta, chunk:'{"status":"denied"}'}),
    ev(6, {type:'turn_completed', turn_id:'turn_1', status:'completed', usage:failedUsage}),
  ]) state = reduceSessionEvent(state, event);
  const turn = getVisibleTranscriptItems(state.items).find(item => item.kind === 'assistant-turn');
  assert.ok(turn?.kind === 'assistant-turn');
  assert.equal(turn.tools[0].memoryReceipt, undefined);
  assert.deepEqual(turn.tools[1].memoryReceipt, receipt);
  assert.equal(turn.tools[1].output, '');
  assert.ok(!JSON.stringify(turn).includes('never persist'));
});

test('automatic preference updates remain scoped and verifiable after replay', () => {
  let state = createEmptyTranscriptState('ses_test');
  const receipt = { automatic: true, status: 'updated', scope: 'user', id: 'mem_7' };
  for (const event of [
    ev(1, {type:'turn_started', turn_id:'turn_1', user_prompt:'I now leave work at 7 pm', mode:'execute'}),
    ev(2, {type:'text_delta',delta:'OK'}),
    ev(3, {type:'tool_call_started',call_id:'pref',tool_name:'memory_save',args_summary:'key=preference.work_end',is_mutating:true}),
    ev(4, {type:'tool_output_delta',call_id:'pref',stream:'memory_receipt',chunk:JSON.stringify(receipt)}),
    ev(5, {type:'turn_completed',turn_id:'turn_1',status:'completed',usage:failedUsage}),
  ]) state = reduceSessionEvent(state,event);
  const turn = state.items.find(i => i.kind === 'assistant-turn');
  assert.ok(turn?.kind === 'assistant-turn');
  assert.deepEqual(turn.tools[0].memoryReceipt,receipt);
  assert.equal(turn.text,'OK');
});
