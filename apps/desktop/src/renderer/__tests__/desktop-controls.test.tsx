// @vitest-environment happy-dom
import { expect, it } from 'vitest';
import { orderedEvents, jobTemplate, changeKind } from '../components/desktop-controls.js';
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
    'desktopReview',
    'desktopRules',
  ]) {
    expect(handlers).toHaveProperty(name);
    expect(createBotMethods()).toHaveProperty(name);
  }
  expect(handlers).not.toHaveProperty('computer_act');
});

const base = {
  scope: 'enterprise', target: 'weekly', host: 'mini', resource: 'https://reports.example.test',
  identity: 'anonymous', mode: 'observe', max_steps: 4, expires_ms: 10000, enabled: true,
  actions: ['read', 'inspect'],
};
it('applies the same limits to all six layers and rejects ambiguous scope components', () => {
  const rows = jobTemplate(base, 'eng', 'qa', 'bot1', 'p');
  expect(rows.map(r => r.scope)).toEqual(['enterprise','host:mini','department:eng','job:eng:qa','bot:bot1','project:p']);
  for (const r of rows) expect(r).toEqual({...base, scope:r.scope});
  for (const invalid of ['', ' qa', 'qa:lead']) expect(jobTemplate(base,'eng',invalid,'bot1','p')).toEqual([]);
});
it('compares actual grants, including identity, expiry and action changes', () => {
  expect(changeKind(undefined, base)).toBe('newRule');
  expect(changeKind(base, {...base, actions:['inspect','read']})).toBe('same');
  for (const diff of [{identity:'other'}, {expires_ms:1}, {actions:['read']}, {enabled:false}, {max_steps:5}, {resource:'other'}, {host:'elsewhere'}, {mode:'edit'}])
    expect(changeKind(base, {...base, ...diff})).toBe('changed');
});
