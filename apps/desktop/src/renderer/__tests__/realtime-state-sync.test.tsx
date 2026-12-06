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
