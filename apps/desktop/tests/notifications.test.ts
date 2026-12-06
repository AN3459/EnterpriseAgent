import test from 'node:test';
import assert from 'node:assert/strict';
import {
  decideNotificationDelivery,
  planNotificationDelivery,
} from '../src/renderer/notification-delivery.js';
import fs from 'node:fs';
import { translate } from '../src/shared/i18n/index.js';
import {
  createEmptyTranscriptState,
  reduceSessionEvent,
} from '../src/renderer/transcript-store/index.js';

test('notification delivery splits foreground toast, target read and background native', () => {
  assert.equal(
    decideNotificationDelivery({
      isVisible: false,
      isFocused: false,
      activeSessionId: 'sess_other',
      targetSessionId: 'sess_main',
      doNotDisturb: false,
      desktopNotifications: true,
    }),
    'native',
  );
  assert.equal(
    decideNotificationDelivery({
      isVisible: true,
      isFocused: true,
      activeSessionId: 'sess_main',
      targetSessionId: 'sess_main',
      doNotDisturb: false,
      desktopNotifications: true,
    }),
    'read',
  );
  assert.equal(
    decideNotificationDelivery({
      isVisible: true,
      isFocused: true,
      activeSessionId: 'sess_other',
      targetSessionId: 'sess_main',
      doNotDisturb: false,
      desktopNotifications: true,
    }),
    'toast',
  );
  assert.equal(
    decideNotificationDelivery({
      isVisible: false,
      isFocused: false,
      activeSessionId: null,
      targetSessionId: 'sess_main',
      doNotDisturb: true,
      desktopNotifications: true,
    }),
    'none',
  );
});

test('proactive routine turn renders a delivery badge and assistant bubble without empty user bubble', () => {
  const base = createEmptyTranscriptState('sess_main');
  const next = reduceSessionEvent(base, {
    seq: 1,
    timestamp_ms: 1700000000000,
    session_id: 'sess_main',
    turn_id: 'turn_proactive',
    msg: {
      type: 'turn_started',
      turn_id: 'turn_proactive',
      user_prompt: '',
      mode: 'execute',
      display_text: 'Scheduled update: Ten minute reminder',
      initiator: 'proactive_routine',
      author: null,
      speaker: { kind: 'agent', agent_id: 'agt_personal_muse', handle: 'boro', name: 'Boro' },
      attachments: [],
    },
  });
  assert.equal(next.items.some((item) => item.kind === 'user'), false);
  assert.equal(next.items.some((item) => item.kind === 'proactive'), true);
  const badge = next.items.find((item) => item.kind === 'proactive');
  assert.equal(badge?.kind === 'proactive' ? badge.title : '', 'Ten minute reminder');
  assert.equal(next.items.some((item) => item.kind === 'assistant-turn'), true);
});

test('logout clears notification state and resets the OS badge before account switch', async () => {
  const { AppRuntime } = await import('../src/renderer/app-runtime/index.js');
  const previousWindow = (globalThis as { window?: unknown }).window;
  let badge = -1;
  (globalThis as { window?: unknown }).window = {
    grokDesktop: {
      mainRpc: {
        logoutAuthSession: async () => ({ ok: true }),
        setUnreadBadgeCount: async ({ count }: { count: number }) => {
          badge = count;
        },
      },
      isSmokeTest: false,
    },
  };
  try {
    const runtime = new AppRuntime();
    runtime.appStore.update((prev) => ({
      ...prev,
      notifications: [
        {
          id: 'ntf_1',
          recipient_principal_id: 'usr_bob',
          kind: 'reminder',
          priority: 'info',
          title: 'Bob reminder',
          body: 'private to Bob',
          created_at_ms: Date.now(),
        },
      ],
      unreadNotificationCount: 4,
    }));
    await runtime.logout();
    assert.equal(runtime.appStore.get().notifications.length, 0);
    assert.equal(runtime.appStore.get().unreadNotificationCount, 0);
    assert.equal(badge, 0);
  } finally {
    (globalThis as { window?: unknown }).window = previousWindow;
  }
});


test('notification UI strings and relative-time labels are localized in Chinese and Japanese', () => {
  assert.equal(translate('zh-CN', 'notifications.title'), '通知中心');
  assert.equal(translate('zh-CN', 'notifications.dismiss'), '关闭提醒');
  assert.equal(translate('zh-CN', 'notifications.openChat'), '打开对话');
  assert.equal(
    translate('zh-CN', 'notifications.proactiveDelivery', { title: '服务巡检' }),
    '定时报告送达 · 服务巡检',
  );
  assert.equal(translate('zh-CN', 'notifications.minutesAgo', { count: '5' }), '5 分钟前');
  assert.equal(translate('ja-JP', 'notifications.title'), '通知センター');
  assert.equal(translate('ja-JP', 'notifications.typeApproval'), '承認待ち');
});


test('reminders, routine reports and approvals always trigger OS notifications even in the foreground', () => {
  for (const kind of ['reminder', 'routine_report', 'approval_required', 'system']) {
    const plan = planNotificationDelivery({
      kind,
      isVisible: true,
      isFocused: true,
      activeSessionId: 'sess_main',
      targetSessionId: 'sess_main',
      doNotDisturb: false,
      desktopNotifications: true,
    });
    assert.equal(plan.sendNativeOsNotification, true);
    assert.equal(plan.showInAppToast, false);
  }
  const completion = planNotificationDelivery({
    kind: 'turn_completed',
    isVisible: true,
    isFocused: true,
    activeSessionId: 'sess_main',
    targetSessionId: 'sess_main',
    doNotDisturb: false,
    desktopNotifications: true,
  });
  assert.equal(completion.sendNativeOsNotification, false);
  assert.equal(completion.autoMarkReadInActiveChat, true);
});

test('sidebar no longer renders the legacy background routine log section', () => {
  const source = fs.readFileSync(
    new URL('../src/renderer/views/sidebar-pane.tsx', import.meta.url),
    'utf8',
  );
  assert.equal(source.includes('routineSessions'), false);
  assert.equal(source.includes('routineLogs'), false);
});
