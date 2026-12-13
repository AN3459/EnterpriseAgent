// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';
import type { NotificationRecord } from '../../shared/ea-types.js';
import { translate } from '../../shared/i18n/index.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { NotificationCenter } from '../components/notification-center.js';
import { setActiveLocale } from '../i18n/index.js';

const notification: NotificationRecord = {
  id: 'profile-notification',
  recipient_principal_id: 'usr_bob',
  kind: 'system',
  priority: 'urgent',
  title: '已将你加入群聊「Release Room」',
  body: '系统管理员已将你加入该群聊，可进入群内查看历史并参与协作。',
  target_session_id: 'group_chat',
  created_at_ms: Date.now(),
};

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it.each([
  ['zh-CN', 'foreground', true, true, 'other_chat', true, false],
  ['zh-CN', 'followed task in foreground', true, true, 'other_chat', true, true],
  ['en-US', 'target conversation', true, true, 'group_chat', false, false],
  ['en-US', 'followed task in target conversation', true, true, 'group_chat', false, true],
  ['ja-JP', 'hidden window', false, false, 'other_chat', false, false],
  ['ja-JP', 'followed task in hidden window', false, false, 'other_chat', false, true],
] as const)(
  'uses one copy for inbox, toast and native delivery in %s (%s)',
  async (locale, _mode, visible, focused, selectedSessionId, expectToast, followedTask) => {
    const record = followedTask
      ? { ...notification, kind: 'team_bot_task_status', title: 'completed', body: 'Release audit' }
      : notification;
    setActiveLocale(locale);
    const showNativeNotification = vi.fn(async () => ({ delivered: true }));
    vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
    vi.stubGlobal('grokDesktop', { isSmokeTest: false, mainRpc: { showNativeNotification } });
    vi.spyOn(document, 'hasFocus').mockReturnValue(focused);
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue(visible ? 'visible' : 'hidden');

    const runtime = new AppRuntime();
    runtime.boot = async () => {};
    runtime.appStore.update((state) => ({
      ...state,
      selectedSessionId,
      notificationCenterOpen: true,
      notifications: [record],
    }));
    const container = document.createElement('div');
    const view = createRoot(container);
    try {
      await act(async () => {
        view.render(
          <AppRuntimeProvider runtime={runtime}>
            <NotificationCenter />
          </AppRuntimeProvider>,
        );
        await runtime['deliverNotification'](record, 1);
      });
      const title = followedTask
        ? translate(locale, 'teamBotQueue.watchedCompleted')
        : translate(locale, 'notifications.adminAddedToGroupTitle', { group: 'Release Room' });
      const body = followedTask ? record.body : translate(locale, 'notifications.adminAddedToGroupBody');
      expect(showNativeNotification).toHaveBeenCalledWith(expect.objectContaining({ title, body }));
      expect(container.querySelector('.sand-notification-card strong')?.textContent).toBe(title);
      expect(container.querySelector('.sand-notification-card p')?.textContent).toBe(body);
      const toast = container.querySelector('.sand-notification-toast');
      if (expectToast) {
        expect(toast?.querySelector('strong')?.textContent).toBe(title);
        expect(toast?.querySelector('p')?.textContent).toBe(body);
      } else {
        expect(toast).toBeNull();
      }
    } finally {
      await act(async () => {
        view.unmount();
      });
    }
  },
);

it.each(['zh-CN', 'en-US', 'ja-JP'] as const)(
  'renders proactive_action_required notification at system level in %s',
  async (locale) => {
    setActiveLocale(locale);
    const showNativeNotification = vi.fn(async () => ({ delivered: true }));
    vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
    vi.stubGlobal('grokDesktop', { isSmokeTest: false, mainRpc: { showNativeNotification } });
    vi.spyOn(document, 'hasFocus').mockReturnValue(true);
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('visible');

    const proactiveRecord: NotificationRecord = {
      id: 'notif_proactive_1',
      recipient_principal_id: 'usr_bob',
      kind: 'proactive_action_required',
      priority: 'urgent',
      title: '',
      body: 'Confirm database migration order',
      target_session_id: 'sess_dm_leader',
      proactive_message_id: 'pmsg_99',
      run_id: 'run_42',
      created_at_ms: Date.now(),
    };

    const runtime = new AppRuntime();
    runtime.boot = async () => {};
    runtime.appStore.update((state) => ({
      ...state,
      selectedSessionId: 'sess_dm_leader',
      notificationCenterOpen: true,
      notifications: [proactiveRecord],
    }));

    const container = document.createElement('div');
    const view = createRoot(container);
    try {
      await act(async () => {
        view.render(
          <AppRuntimeProvider runtime={runtime}>
            <NotificationCenter />
          </AppRuntimeProvider>,
        );
        await runtime['deliverNotification'](proactiveRecord, 1);
      });
      const expectedTitle = translate(locale, 'notifications.proactiveActionTitle');
      expect(showNativeNotification).toHaveBeenCalledWith(
        expect.objectContaining({
          title: expectedTitle,
          body: 'Confirm database migration order',
        }),
      );
      expect(container.querySelector('.sand-notification-kind')?.textContent).toBe(expectedTitle);
      expect(container.querySelector('.sand-notification-card strong')?.textContent).toBe(
        expectedTitle,
      );
    } finally {
      await act(async () => {
        view.unmount();
      });
    }
  },
);
