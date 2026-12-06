import test from 'node:test';
import assert from 'node:assert/strict';
import { AppRuntime } from '../src/renderer/app-runtime/index.js';
import type { MemoryRecord, TeamContextSummaryView } from '../src/shared/ea-types.js';

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

async function waitFor(predicate: () => boolean, timeoutMs = 2000): Promise<void> {
  const started = Date.now();
  while (!predicate()) {
    if (Date.now() - started > timeoutMs) throw new Error('waitFor timed out');
    await new Promise((r) => setTimeout(r, 5));
  }
}

function mem(key: string): MemoryRecord {
  return {
    id: `mem_${key}`,
    scope: 'user',
    key,
    content: `${key} content`,
    tags: [],
    tier: 'profile',
    learned_at_ms: 1,
    updated_at_ms: 1,
  };
}

function summary(agentId: string, version = 1): TeamContextSummaryView {
  return {
    agent_id: agentId,
    memory_version: version,
    generated_at_ms: 1,
    prose: `summary ${version}`,
    summary_model: 'mock',
    approved_fact_count: 1,
    pending_review_count: 0,
  };
}

test('AgentStateChanged coalesces overlapping refreshes and isolates principal slots', async () => {
  const firstMemories = deferred<MemoryRecord[]>();
  const firstSummary = deferred<TeamContextSummaryView>();
  let listCalls = 0;
  let summaryCalls = 0;
  const previousWindow = (globalThis as { window?: unknown }).window;
  (globalThis as { window?: unknown }).window = {
    grokDesktop: {
      mainRpc: {
        listGrokBotMemories: async ({ agentId }: { agentId: string }) => {
          listCalls += 1;
          if (listCalls === 1) return firstMemories.promise;
          return [mem(`refresh_${listCalls}_${agentId}`)];
        },
        getGrokBotMemorySummary: async ({ agentId }: { agentId: string }) => {
          summaryCalls += 1;
          if (summaryCalls === 1) return firstSummary.promise;
          return summary(agentId, summaryCalls);
        },
      },
      isSmokeTest: false,
    },
  };
  try {
    const runtime = new AppRuntime();
    runtime.appStore.update((prev) => ({ ...prev, activePrincipalId: 'usr_alice' }));
    runtime.handleAgentStateChanged('agt_team_sec_fixer', ['memoryFacts']);
    runtime.handleAgentStateChanged('agt_team_sec_fixer', ['memoryFacts']);
    runtime.handleAgentStateChanged('agt_team_sec_fixer', ['teamSummary']);
    runtime.handleAgentStateChanged('agt_team_sec_fixer', ['unsupported_family']);

    assert.equal(listCalls, 1);
    assert.equal(summaryCalls, 1);
    firstMemories.resolve([mem('alice_first')]);
    firstSummary.resolve(summary('agt_team_sec_fixer', 1));

    await waitFor(() => listCalls === 2 && summaryCalls === 2);
    await waitFor(() => runtime.getCachedAgentMemory('agt_team_sec_fixer') !== null);
    const aliceSlot = runtime.getCachedAgentMemory('agt_team_sec_fixer')!;
    assert.equal(aliceSlot.memories[0].key, 'refresh_2_agt_team_sec_fixer');
    assert.equal(aliceSlot.summary.memory_version, 2);
    assert.equal(
      runtime.userBotMemoriesCache['usr_alice::agt_team_sec_fixer']?.[0]?.key,
      'refresh_2_agt_team_sec_fixer',
    );
    assert.equal(
      runtime.teamSummaryCache['usr_alice::agt_team_sec_fixer']?.memory_version,
      2,
    );
    // Overlapping events produced at most the initial pass + one extra pass.
    assert.equal(listCalls, 2);
    assert.equal(summaryCalls, 2);

    runtime.appStore.update((prev) => ({ ...prev, activePrincipalId: 'usr_bob' }));
    runtime.handleAgentStateChanged('agt_team_sec_fixer', ['memoryFacts']);
    await waitFor(() => listCalls === 3 && summaryCalls === 3);
    await waitFor(() => runtime.getCachedAgentMemory('agt_team_sec_fixer') !== null);
    const bobSlot = runtime.getCachedAgentMemory('agt_team_sec_fixer')!;
    assert.equal(bobSlot.memories[0].key, 'refresh_3_agt_team_sec_fixer');

    runtime.appStore.update((prev) => ({ ...prev, activePrincipalId: 'usr_alice' }));
    const aliceAgain = runtime.getCachedAgentMemory('agt_team_sec_fixer')!;
    assert.equal(aliceAgain.memories[0].key, 'refresh_2_agt_team_sec_fixer');
    assert.notDeepEqual(aliceAgain.memories, bobSlot.memories);
  } finally {
    (globalThis as { window?: unknown }).window = previousWindow;
  }
});
