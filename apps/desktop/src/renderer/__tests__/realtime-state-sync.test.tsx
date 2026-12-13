import assert from 'node:assert/strict';
import test from 'node:test';
import { AppRuntime } from '../app-runtime/index.js';
import type { MemoryRecord, TeamContextSummaryView } from '../../shared/ea-types.js';

async function waitFor(predicate: () => boolean, timeoutMs = 2000): Promise<void> {
  const start = Date.now();
  while (!predicate()) {
    if (Date.now() - start > timeoutMs) throw new Error('waitFor timed out');
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

const memory: MemoryRecord = {
  id: 'mem_realtime',
  scope: 'agent',
  agent_id: 'agt_team_sec_fixer',
  key: 'rt_key',
  content: 'realtime content',
  tags: [],
  tier: 'profile',
  learned_at_ms: 1,
  updated_at_ms: 1,
};

const summary: TeamContextSummaryView = {
  agent_id: 'agt_team_sec_fixer',
  memory_version: 4,
  generated_at_ms: 1,
  prose: 'realtime summary',
  summary_model: 'mock',
  approved_fact_count: 1,
  pending_review_count: 0,
};

test('AgentStateChanged updates appStore memories and state revisions for the selected agent', async () => {
  const previousWindow = (globalThis as { window?: unknown }).window;
  const dispatched: string[] = [];
  (globalThis as { window?: unknown }).window = {
    grokDesktop: {
      mainRpc: {
        listGrokBotMemories: async () => [memory],
        getGrokBotMemorySummary: async () => summary,
      },
      isSmokeTest: false,
    },
    dispatchEvent: (event: Event) => {
      dispatched.push((event as CustomEvent).type);
      return true;
    },
  };
  try {
    const runtime = new AppRuntime();
    runtime.appStore.update((prev) => ({
      ...prev,
      activePrincipalId: 'usr_alice',
      selectedAgentId: 'agt_team_sec_fixer',
    }));
    runtime.handleAgentStateChanged('agt_team_sec_fixer', [
      'memoryFacts',
      'teamSummary',
      'memoryDoc',
    ]);
    await waitFor(() => runtime.appStore.get().memories.length === 1);
    assert.equal(runtime.appStore.get().memories[0].key, 'rt_key');
    assert.equal(runtime.appStore.get().stateRevisions.memories >= 1, true);
    assert.equal(
      runtime.appStore.get().stateRevisions.byAgent['agt_team_sec_fixer'] >= 1,
      true,
    );
    assert.ok(dispatched.includes('ea:brain-docs-changed'));
    assert.equal(runtime.getCachedAgentMemory('agt_team_sec_fixer')?.summary.memory_version, 4);
  } finally {
    (globalThis as { window?: unknown }).window = previousWindow;
  }
});

test('unsupported AgentStateChanged families are ignored without revisions', () => {
  const previousWindow = (globalThis as { window?: unknown }).window;
  (globalThis as { window?: unknown }).window = {
    grokDesktop: { mainRpc: {}, isSmokeTest: false },
  };
  try {
    const runtime = new AppRuntime();
    const before = runtime.appStore.get().stateRevisions;
    runtime.handleAgentStateChanged('agt_team_sec_fixer', ['unsupported_family']);
    assert.deepEqual(runtime.appStore.get().stateRevisions, before);
  } finally {
    (globalThis as { window?: unknown }).window = previousWindow;
  }
});

test('P7 AgentStateChanged families bump revisions, refresh state, and logout clears them', async () => {
  const previousWindow = (globalThis as { window?: unknown }).window;
  (globalThis as { window?: unknown }).window = {
    grokDesktop: {
      mainRpc: {
        listDepartments: async () => [
          {
            id: 'dept_eng',
            name: 'Engineering',
            owner_principal_id: 'usr_alice',
            leader_agent_id: 'agt_leader',
            status: 'active',
            revision: 2,
            can_manage: true,
            members: [],
            bots: [],
          },
        ],
        listProactiveMessages: async () => [
          {
            message_id: 'pmsg_1',
            event_key: 'evt_1',
            run_id: 'run_1',
            step_key: 'clarify',
            speaker_agent_id: 'agt_leader',
            recipient_id: 'usr_alice',
            target_session_id: 'sess_dm_1',
            expected_revision: 1,
            action_kind: 'clarify',
            reply_required: true,
            title: 'Need clarification',
            body: 'Confirm rollout window',
            delivery_state: 'delivered',
            reply_state: 'awaiting_reply',
            created_at_ms: 1,
            updated_at_ms: 1,
            items: [],
          },
        ],
        logoutAuthSession: async () => ({ ok: true }),
        setUnreadBadgeCount: async () => ({ ok: true }),
      },
      isSmokeTest: false,
    },
  };
  try {
    const runtime = new AppRuntime();
    runtime.handleAgentStateChanged('*', [
      'departments',
      'workflows',
      'proactiveMessages',
      'ops',
    ]);
    await waitFor(
      () =>
        runtime.appStore.get().departments.length === 1 &&
        runtime.appStore.get().proactiveMessages.length === 1,
    );
    const revs = runtime.appStore.get().stateRevisions;
    assert.equal(revs.departments, 1);
    assert.equal(revs.workflows, 1);
    assert.equal(revs.proactiveMessages, 1);
    assert.equal(revs.ops, 1);

    runtime.setReplyToProactiveMessage({
      messageId: 'pmsg_1',
      runId: 'run_1',
      stepKey: 'clarify',
      sessionId: 'sess_dm_1',
    });
    await runtime.logout();
    const afterLogout = runtime.appStore.get();
    assert.equal(afterLogout.departments.length, 0);
    assert.equal(afterLogout.proactiveMessages.length, 0);
    assert.equal(afterLogout.replyToProactiveMessage, null);
    assert.equal(afterLogout.adminOpsOverview, null);
    assert.equal(afterLogout.stateRevisions.departments, 0);
    assert.equal(afterLogout.stateRevisions.proactiveMessages, 0);
  } finally {
    (globalThis as { window?: unknown }).window = previousWindow;
  }
});
