import test from 'node:test';
import assert from 'node:assert/strict';
import type { MessageAuthor, SessionMeta } from '../src/shared/ea-types.js';
import { createEmptyTranscriptState, TranscriptStoreRegistry } from '../src/renderer/transcript-store/index.js';
import { AppRuntime } from '../src/renderer/app-runtime/index.js';
import {
  humanAvatarColor,
  humanIdentityBadge,
  isSelfHumanMessage,
  sessionIsGroup,
  shouldSendAsSteer,
} from '../src/renderer/chat-stage-identity/index.js';

const alice: MessageAuthor = {
  kind: 'human',
  principal_id: 'usr_alice',
  display_name: 'Alice Chen',
  employee_id: 'E1001',
  role_title: 'SecOps Lead · Platform Admin',
  department: 'SecOps & AI Platform',
};
const bob: MessageAuthor = {
  kind: 'human',
  principal_id: 'usr_bob',
  display_name: 'Bob Wu',
  employee_id: 'E1003',
  role_title: 'Senior Backend Engineer',
  department: 'Backend Engineering',
};

test('multi-employee bubble ownership distinguishes self from colleagues', () => {
  assert.equal(
    isSelfHumanMessage({ author: alice, viewerId: 'usr_alice', isGroupRoom: true }),
    true,
  );
  assert.equal(
    isSelfHumanMessage({ author: bob, viewerId: 'usr_alice', isGroupRoom: true }),
    false,
  );
  assert.equal(
    isSelfHumanMessage({ author: bob, viewerId: 'usr_alice', isGroupRoom: false }),
    false,
  );
  assert.equal(
    isSelfHumanMessage({
      author: undefined,
      viewerId: 'usr_alice',
      isGroupRoom: false,
      sessionCallerId: 'usr_alice',
    }),
    true,
  );
  assert.equal(
    isSelfHumanMessage({
      author: undefined,
      viewerId: 'usr_alice',
      isGroupRoom: true,
      sessionCallerId: 'usr_alice',
    }),
    false,
  );
  assert.match(humanIdentityBadge(bob), /E1003/);
  assert.match(humanIdentityBadge(bob), /Senior Backend Engineer/);
  assert.notEqual(humanAvatarColor('usr_alice'), humanAvatarColor('usr_bob'));
  assert.equal(humanAvatarColor('usr_alice'), humanAvatarColor('usr_alice'));
});

test('group rooms always submit a full UserTurn instead of author-less Steer', () => {
  assert.equal(
    shouldSendAsSteer({ isGroupChat: true, hasNewAttachments: false, turnActive: true }),
    false,
  );
  assert.equal(
    shouldSendAsSteer({ isGroupChat: false, hasNewAttachments: false, turnActive: true }),
    true,
  );
  assert.equal(
    shouldSendAsSteer({ isGroupChat: false, hasNewAttachments: true, turnActive: true }),
    false,
  );
  assert.equal(
    shouldSendAsSteer({ isGroupChat: false, hasNewAttachments: false, turnActive: false }),
    false,
  );
  const groupSession = { agent_kind: 'group' } as SessionMeta;
  const dmSession = { agent_kind: 'team_bot' } as SessionMeta;
  assert.equal(sessionIsGroup(groupSession), true);
  assert.equal(sessionIsGroup(dmSession), false);
});

test('identity switch clears every cached transcript snapshot', () => {
  const registry = new TranscriptStoreRegistry();
  const bobStore = registry.getOrCreate('sess_bob');
  bobStore.update((prev) => ({
    ...prev,
    items: [
      {
        id: 'u-1-turn',
        kind: 'user',
        prompt: '我是 Bob，正在排查订单模块',
        mode: 'execute',
        author: bob,
      },
    ],
  }));
  assert.equal(registry.getOrCreate('sess_bob').get().items.length, 1);

  registry.clear();
  const fresh = registry.getOrCreate('sess_bob');
  assert.deepEqual(fresh.get(), createEmptyTranscriptState('sess_bob'));
  assert.equal(fresh.get().items.length, 0);
});


test('AppRuntime logout flushes the transcript registry before the next employee logs in', async () => {
  const previousWindow = (globalThis as { window?: unknown }).window;
  (globalThis as { window?: unknown }).window = {
    grokDesktop: {
      mainRpc: {
        logoutAuthSession: async () => ({ ok: true }),
        setUnreadBadgeCount: async () => {},
      },
      isSmokeTest: false,
    },
  };
  try {
    const runtime = new AppRuntime();
    runtime.transcripts.getOrCreate('sess_bob').update((prev) => ({
      ...prev,
      items: [
        {
          id: 'u-bob',
          kind: 'user',
          prompt: 'Bob private message',
          mode: 'execute',
          author: bob,
        },
      ],
    }));
    await runtime.logout();
    assert.equal(runtime.transcripts.getOrCreate('sess_bob').get().items.length, 0);
    assert.equal(runtime.appStore.get().sessions.length, 0);
    assert.equal(runtime.appStore.get().selectedSessionId, null);
  } finally {
    (globalThis as { window?: unknown }).window = previousWindow;
  }
});
