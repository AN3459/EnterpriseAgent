// @vitest-environment happy-dom
import { expect, it } from 'vitest';
import { orderedEvents } from '../components/desktop-controls.js';
import { localizeApproval } from '../transcript-store/index.js';
import { t, setActiveLocale } from '../i18n/index.js';
import { createBotMethods } from '../../shared/desktop-contracts/bots.js';
import { createBotHandlers } from '../../main/ipc-handlers/bots.js';
it('merges replay, completion-only and late events by stable ID and sequence', () => {
  const latest = {
    event_id: 'two',
    event_seq: 2,
    revision: 1,
    run_id: 'a',
    phase: 'verified',
    allowed_commands: [],
    at: 10,
  };
  expect(orderedEvents([latest])).toEqual([latest]);
  const old = { ...latest, event_id: 'one', event_seq: 1, phase: 'active' };
  expect(orderedEvents([latest, old, latest])).toEqual([latest, old]);
});
it('localizes one-time computer approvals without exposing the original detail', () => {
  for (const l of ['zh-CN', 'en-US', 'ja-JP'] as const) {
    setActiveLocale(l);
    const label = localizeApproval(
      {
        approvalId: 'a',
        resolvedDecision: null,
        category: 'computer_action',
        detail: 'secret',
        title: 'report',
        commandOrOrigin: 'demo.example',
      },
      t,
    );
    expect(label.detail).toContain('demo.example');
    expect(label.detail).not.toContain('secret');
    expect(label.title).toBe(t('machine.approve'));
    expect(t('machine.limit', { count: 2 })).toContain('2');
  }
  setActiveLocale('en-US');
});
it('publishes only declared device management IPC calls', () => {
  const handlers = createBotHandlers({ coordinator: { http: {} } } as never);
  for (const name of [
    'desktopOverview',
    'desktopEvents',
    'desktopCommand',
    'desktopPublish',
    'desktopPreview',
  ]) {
    expect(handlers).toHaveProperty(name);
    expect(createBotMethods()).toHaveProperty(name);
  }
  expect(handlers).not.toHaveProperty('computer_act');
});
