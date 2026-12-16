import React, { useEffect, useState } from 'react';
import { useAppRuntime } from '../app-runtime/index.js';
import { useI18n } from '../i18n/index.js';
import type { DesktopOverview, DesktopEvent, DesktopRule } from '../../shared/ea-types.js';

const phases = [
  'offline',
  'draining',
  'quarantined',
  'active',
  'completed',
  'verified',
  'denied',
  'interrupted',
  'approval_required',
  'queued',
  'ready',
  'busy',
  'reserving',
  'cleaning',
  'cancelled',
  'unknown_effect',
  'failed',
  'allow',
  'ask',
  'deny',
  'handoff',
] as const;
function phaseKey(s: string) {
  return phases.find((p) => p === s) ?? 'unavailable';
}
export function orderedEvents(rows: DesktopEvent[]) {
  return [...new Map(rows.map((row) => [row.event_id, row])).values()].sort((a, b) =>
    a.run_id === b.run_id ? b.event_seq - a.event_seq : b.at - a.at,
  );
}
export function DesktopHistory({ sessionId }: { sessionId: string }) {
  const { t, locale } = useI18n();
  const rpc = useAppRuntime().mainRpc;
  const [events, set] = useState<DesktopEvent[]>([]);
  const [failed, fail] = useState(false);
  useEffect(() => {
    let mounted = true;
    let timer: ReturnType<typeof setTimeout>;
    async function load() {
      try {
        const rows = await rpc.desktopEvents?.({ sessionId });
        if (mounted) set(orderedEvents(rows ?? []));
      } catch {
        if (mounted) set([]);
      }
      if (mounted) timer = setTimeout(load, 3500);
    }
    void load();
    return () => {
      mounted = false;
      clearTimeout(timer);
    };
  }, [sessionId, rpc]);
  const last = events[0];
  if (!last) return null;
  const stop = async (command: 'stop' | 'handoff') => {
    try {
      await rpc.desktopCommand({
        target: 'runs',
        id: last.run_id,
        expected_revision: last.revision,
        reason: command,
        operation: crypto.randomUUID(),
        command,
      });
      set([]);
    } catch {
      fail(true);
    }
  };
  return (
    <div className="ea-machine ea-history" data-testid="computer-history">
      <div className="ea-line">
        <details>
          <summary>
            {t('machine.history')} · {t(`machine.${phaseKey(last.phase)}`)}
          </summary>
          {events.map((e) => (
            <div key={e.event_id}>
              {new Date(e.at).toLocaleTimeString(locale)} · {t(`machine.${phaseKey(e.phase)}`)}
            </div>
          ))}
        </details>
        {(['stop', 'handoff'] as const).map(
          (c) =>
            last.allowed_commands.includes(c) && (
              <button key={c} className="sand-btn" onClick={() => void stop(c)}>
                {t(`machine.${c}`)}
              </button>
            ),
        )}
      </div>
      {failed && <span role="alert">{t('machine.failed')}</span>}
    </div>
  );
}
const actions = ['read', 'download', 'inspect', 'edit_copy', 'export'] as const;
type Mode = 'observe' | 'confirm' | 'dedicated_auto';
export function DesktopPanel() {
  const { t } = useI18n();
  const rpc = useAppRuntime().mainRpc;
  const [slots, setSlots] = useState(2);
  const [kind, setKind] = useState('enterprise');
  const [data, set] = useState<DesktopOverview>();
  const [message, msg] = useState('');
  const [host, H] = useState(''),
    [department, D] = useState(''),
    [reason, R] = useState('');
  const [target, T] = useState(''),
    [scope, S] = useState('enterprise'),
    [identity, I] = useState('anonymous'),
    [resource, U] = useState(''),
    [sid, Y] = useState('');
  const [mode, M] = useState<Mode>('observe'),
    [selected, A] = useState<string[]>(['read']),
    [steps, N] = useState(10),
    [expiry, E] = useState('');
  const [busy, B] = useState(false);
  async function refresh() {
    try {
      const d = await rpc.desktopOverview();
      set(d);
      setSlots(d.browser.slots);
      H((old) => old || d.desktop.host_pool);
    } catch {
      msg(t('machine.failed'));
    }
  }
  useEffect(() => {
    void refresh();
  }, [rpc]);
  const operation = () => ({ reason, operation: crypto.randomUUID() });
  async function save(fn: () => Promise<unknown>) {
    B(true);
    msg('');
    try {
      await fn();
      await refresh();
      msg(t('machine.stored'));
    } catch {
      msg(t('machine.failed'));
    } finally {
      B(false);
    }
  }
  function publish(rule: DesktopRule) {
    if (!data) return;
    void save(() =>
      rpc.desktopPublish({
        ...operation(),
        expected_revision: data.revision,
        rules: [{ ...rule, mode: rule.mode as Mode }],
      }),
    );
  }
  const blocked = busy || !reason.trim();
  const field = (
    key:
      'host' | 'department' | 'scopeId' | 'target' | 'resource' | 'identity' | 'reason' | 'session',
    value: string,
    change: (v: string) => void,
    placeholder?: string,
  ) => (
    <label>
      {t(`machine.${key}`)}
      <input
        className="sand-input"
        value={value}
        placeholder={placeholder}
        onChange={(e) => change(e.target.value)}
      />
    </label>
  );
  return (
    <div className="sand-admin-list ea-machine" data-testid="computer-panel">
      <div className="ea-line">
        <strong>{t('machine.title')}</strong>
        <button className="sand-btn" onClick={() => void refresh()}>
          {t('machine.refresh')}
        </button>
        <span role="status">{message}</span>
      </div>
      <small>{t('machine.unpaired')}</small>
      {data && (
        <>
          <div className="ea-line">
            <span>
              {t('machine.browser')} · {t(data.browser.enabled ? 'machine.on' : 'machine.off')}
            </span>
            <span>{t('machine.limit', { count: data.browser.slots })}</span>
            <span>{t('machine.policy', { count: data.revision })}</span>
          </div>
          <div className="ea-line">
            <select
              className="sand-input"
              aria-label={t('machine.browser')}
              value={slots}
              onChange={(e) => setSlots(Number(e.target.value))}
            >
              {[1, 2].map((n) => (
                <option key={n} value={n}>
                  {t('machine.limit', { count: n })}
                </option>
              ))}
            </select>
            <button
              className="sand-btn"
              disabled={busy || (!data.browser.enabled && !host)}
              onClick={() =>
                void save(async () => {
                  const cfg = await rpc.getDaemonConfig();
                  if (!cfg.browser || !cfg.desktop || cfg.browser.enabled !== data.browser.enabled)
                    throw Error();
                  await rpc.updateDaemonConfig({
                    ...cfg,
                    desktop: {
                      ...cfg.desktop,
                      host_pool: data.browser.enabled ? cfg.desktop.host_pool : host,
                    },
                    browser: { enabled: !data.browser.enabled, slots },
                  });
                })
              }
            >
              {t(data.browser.enabled ? 'machine.disableBrowser' : 'machine.enableBrowser')}
            </button>
          </div>
          <div className="ea-fields">
            {field('host', host, H)}
            {field('department', department, D)}
            {field('reason', reason, R)}
          </div>
          <div>
            <button
              className="sand-btn"
              disabled={blocked || !host || !department}
              onClick={() =>
                void save(() =>
                  rpc.desktopCommand({
                    ...operation(),
                    target: 'hosts',
                    id: host,
                    department,
                    expected_revision: 0,
                    command: 'register',
                  }),
                )
              }
            >
              {t('machine.register')}
            </button>
          </div>
          {data.hosts.map((d) => (
            <div className="ea-line" key={d.id}>
              <strong>
                {d.id} · {d.department}
              </strong>
              {t(`machine.${phaseKey(d.state)}`)}
              {(['drain', 'isolate', 'disable'] as const).map((command) => (
                <button
                  className="sand-btn"
                  key={command}
                  disabled={blocked || d.state === 'quarantined'}
                  onClick={() =>
                    void save(() =>
                      rpc.desktopCommand({
                        ...operation(),
                        target: 'hosts',
                        id: d.id,
                        expected_revision: d.revision,
                        command,
                      }),
                    )
                  }
                >
                  {t(`machine.${command}`)}
                </button>
              ))}
            </div>
          ))}
          <strong>{t('machine.rules')}</strong>
          <div className="ea-fields">
            <label>
              {t('machine.scope')}
              <select
                className="sand-input"
                value={kind}
                onChange={(e) => {
                  const k = e.target.value;
                  setKind(k);
                  S(
                    k === 'enterprise'
                      ? k
                      : k === 'host'
                        ? host
                        : k === 'department'
                          ? department
                          : '',
                  );
                }}
              >
                {(
                  ['enterprise', 'host', 'department', 'job', 'bot', 'project', 'task'] as const
                ).map((k) => (
                  <option key={k} value={k}>
                    {t(`machine.${k}`)}
                  </option>
                ))}
              </select>
            </label>
            {kind !== 'enterprise' && field('scopeId', scope, S)}
            {field('target', target, T)}
            {field('resource', resource, U, 'https://reports.example.test')}
            {field('identity', identity, I)}
            <label>
              {t('machine.mode')}
              <select
                className="sand-input"
                value={mode}
                onChange={(e) => M(e.target.value as Mode)}
              >
                {(['observe', 'confirm', 'dedicated_auto'] as const).map((m) => (
                  <option key={m} value={m}>
                    {t(`machine.${m}`)}
                  </option>
                ))}
              </select>
            </label>
            <label>
              {t('machine.steps')}
              <input
                className="sand-input"
                type="number"
                min="1"
                max="40"
                value={steps}
                onChange={(e) => N(e.target.valueAsNumber)}
              />
            </label>
            <label>
              {t('machine.expires')}
              <input
                className="sand-input"
                type="datetime-local"
                value={expiry}
                onChange={(e) => E(e.target.value)}
              />
            </label>
            {field('session', sid, Y)}
          </div>
          <div className="ea-line">
            {actions.map((op) => (
              <label key={op}>
                <input
                  type="checkbox"
                  checked={selected.includes(op)}
                  onChange={(e) =>
                    A(e.target.checked ? [...selected, op] : selected.filter((v) => v !== op))
                  }
                />
                {t(`machine.${op}`)}
              </label>
            ))}
          </div>
          <div className="ea-line">
            <button
              className="sand-btn"
              disabled={
                blocked ||
                !target ||
                !resource ||
                !host ||
                !scope ||
                (kind === 'job' && !department) ||
                !identity ||
                !Number.isInteger(steps) ||
                steps < 1 ||
                steps > 40 ||
                !(Date.parse(expiry) > Date.now())
              }
              onClick={() =>
                publish({
                  host,
                  target,
                  resource,
                  scope:
                    kind === 'enterprise'
                      ? 'enterprise'
                      : kind === 'job'
                        ? `job:${department}:${scope}`
                        : `${kind}:${scope}`,
                  identity,
                  mode,
                  enabled: true,
                  max_steps: steps,
                  actions: selected,
                  expires_ms: Date.parse(expiry),
                })
              }
            >
              {t('machine.save')}
            </button>
            <button
              className="sand-btn"
              disabled={!sid || !host || !target || !selected.length}
              onClick={async () => {
                try {
                  const r = await rpc.desktopPreview({
                    session_id: sid,
                    target,
                    host,
                    op: selected[0],
                  });
                  msg([t(`machine.${phaseKey(r.verdict)}`), ...r.matched_rule_ids].join(' · '));
                } catch {
                  msg(t('machine.failed'));
                }
              }}
            >
              {t('machine.preview')}
            </button>
          </div>
          {data.rules.map((r) => (
            <div key={JSON.stringify([r.scope, r.target])} className="ea-line">
              {r.scope} · {r.target} · {r.resource} · {t(r.enabled ? 'machine.on' : 'machine.off')}
              <button
                className="sand-btn"
                disabled={blocked || !r.enabled}
                onClick={() => publish({ ...r, enabled: false })}
              >
                {t('machine.revoke')}
              </button>
            </div>
          ))}
          <strong>{t('machine.queue')}</strong>
          {data.queue.map((q, i) => (
            <div key={i}>
              {q.host} · {q.run} · {t(`machine.${phaseKey(q.phase)}`)}
            </div>
          ))}
        </>
      )}
    </div>
  );
}
