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
  'reviewed',
  'handoff_required',
  'quarantined',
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
              {e.tool === 'computer_act' ||
              e.tool === 'computer_observe' ||
              e.tool === 'browser_task'
                ? t(`machine.${e.tool}`)
                : null}{' '}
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
  const { t, locale } = useI18n();
  const rpc = useAppRuntime().mainRpc;
  const [job, J] = useState(''),
    [bot, Bot] = useState(''),
    [project, P] = useState('');
  const [proof, Proof] = useState(''),
    [reviewId, Review] = useState('');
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
      set(undefined);
      throw Error();
    }
  }
  useEffect(() => {
    void refresh().catch(() => msg(t('machine.failed')));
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
  const publishBatch = (rows: DesktopRule[]) => {
    if (data)
      void save(() =>
        rpc.desktopPublish({
          ...operation(),
          expected_revision: data.revision,
          rules: rows.map((r) => ({ ...r, mode: r.mode as Mode })),
        }),
      );
  };
  const rows = jobTemplate(
    {
      host,
      target,
      identity,
      resource,
      mode,
      actions: selected,
      expires_ms: Date.parse(expiry),
      scope: 'enterprise',
      enabled: true,
      max_steps: steps,
    },
    department,
    job,
    bot,
    project,
  );
  const validBatch = Boolean(
    rows.length &&
    target &&
    resource &&
    identity &&
    selected.length &&
    Number.isInteger(steps) &&
    steps > 0 &&
    steps <= 40 &&
    Date.parse(expiry) > Date.now(),
  );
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
        <button
          className="sand-btn"
          onClick={() => void refresh().catch(() => msg(t('machine.failed')))}
        >
          {t('machine.refresh')}
        </button>
        <span role="status">{message}</span>
      </div>

      {data && (
        <>
          <div className="ea-line">
            <span>
              {t('machine.browser')} · {t(data.browser.enabled ? 'machine.on' : 'machine.off')}
            </span>
            <span>{t('machine.limit', { count: data.browser.slots })}</span>
            <span>{t('machine.policy', { count: data.revision })}</span>
            <span>
              {t('machine.native')} ·{' '}
              {t(
                data.native_ready
                  ? 'machine.ready'
                  : data.desktop.enabled
                    ? 'machine.unavailable'
                    : 'machine.off',
              )}
            </span>
          </div>
          <div className="ea-line">
            <small>
              {t(
                data.desktop.enabled
                  ? 'machine.pilotOnly'
                  : data.native_capable
                    ? 'machine.unpaired'
                    : 'machine.disabledBuild',
              )}
            </small>
            {(data.native_capable || data.desktop.enabled) && (
              <button
                className="sand-btn"
                disabled={
                  busy ||
                  (!data.desktop.enabled &&
                    (!host ||
                      !data.hosts.some(
                        (h) =>
                          h.id === host && h.department === department && h.state !== 'quarantined',
                      )))
                }
                onClick={() =>
                  void save(async () => {
                    const cfg = await rpc.getDaemonConfig();
                    if (
                      !cfg.desktop ||
                      cfg.desktop.enabled !== data.desktop.enabled ||
                      cfg.desktop.host_pool !== data.desktop.host_pool
                    )
                      throw Error();
                    if (
                      !cfg.desktop.enabled &&
                      data.browser.enabled &&
                      host !== cfg.desktop.host_pool
                    )
                      throw Error();
                    await rpc.updateDaemonConfig({
                      ...cfg,
                      desktop: {
                        enabled: !cfg.desktop.enabled,
                        host_pool: cfg.desktop.enabled ? cfg.desktop.host_pool : host,
                      },
                    });
                  })
                }
              >
                {t(data.desktop.enabled ? 'machine.deactivate' : 'machine.activate')}
              </button>
            )}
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
                  if (
                    !cfg.browser ||
                    !cfg.desktop ||
                    cfg.browser.enabled !== data.browser.enabled ||
                    cfg.browser.slots !== data.browser.slots ||
                    cfg.desktop.host_pool !== data.desktop.host_pool ||
                    (!cfg.browser.enabled && cfg.desktop.enabled && host !== cfg.desktop.host_pool)
                  )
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
              {d.seen > 0 && (
                <small>
                  {t('machine.lastSeen')} {new Date(d.seen).toLocaleString(locale)}
                </small>
              )}
              {(['drain', 'isolate', 'disable', 'end_maintenance'] as const).map((command) => (
                <button
                  className="sand-btn"
                  key={command}
                  disabled={
                    blocked ||
                    d.state === 'quarantined' ||
                    (command === 'end_maintenance' && !d.maintenance)
                  }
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
                  {t(command === 'end_maintenance' ? 'machine.enable' : `machine.${command}`)}
                </button>
              ))}
            </div>
          ))}
          <strong>{t('machine.rules')}</strong>
          <div className="ea-line">
            <button
              className="sand-btn"
              onClick={() => {
                T('weekly');
                U(data.egress?.length ? 'https://' + data.egress[0] : '');
                I('anonymous');
                A(['read']);
                M('observe');
              }}
            >
              {t('machine.weekly')}
            </button>
            <button
              className="sand-btn"
              onClick={() => {
                T('fixture');
                U('com.enterpriseagent.fixture');
                I('fixture');
                A(['inspect']);
                M('observe');
              }}
            >
              {t('machine.fixture')}
            </button>
          </div>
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
                  const cause = (
                    [
                      'session_rebuild_required',
                      'device_unavailable',
                      'adapter_unavailable',
                      'origin_unavailable',
                      'tool_scope_denied',
                    ] as const
                  ).find((key) => key === r.reason_code);
                  msg(
                    [
                      t(`machine.${phaseKey(r.verdict)}`),
                      ...r.matched_rule_ids,
                      ...(cause ? [t(`machine.${cause}`)] : []),
                    ].join(' · '),
                  );
                } catch {
                  msg(t('machine.failed'));
                }
              }}
            >
              {t('machine.preview')}
            </button>
          </div>
          <details className="ea-review" data-testid="computer-template">
            <summary>{t('machine.template')}</summary>
            <p>{t('machine.templateHint')}</p>
            <div className="ea-fields">
              <label>
                {t('machine.job')}
                <input className="sand-input" value={job} onChange={(e) => J(e.target.value)} />
              </label>
              <label>
                {t('machine.bot')}
                <input className="sand-input" value={bot} onChange={(e) => Bot(e.target.value)} />
              </label>
              <label>
                {t('machine.project')}
                <input className="sand-input" value={project} onChange={(e) => P(e.target.value)} />
              </label>
            </div>
            {validBatch && (
              <GrantBatch
                rules={rows}
                data={data}
                disabled={blocked}
                onSave={() => publishBatch(rows)}
              />
            )}
          </details>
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
          <details className="ea-review" data-testid="computer-audit">
            <summary>{t('machine.audit')}</summary>
            {(data.audit ?? []).map((row) => (
              <details key={row.revision}>
                <summary>
                  {t('machine.policy', { count: row.revision })} ·{' '}
                  {new Date(row.at).toLocaleString(locale)} · {row.actor}
                </summary>
                <p>{row.reason}</p>
                {row.rules && (
                  <GrantBatch
                    rules={row.rules}
                    data={data}
                    disabled={blocked}
                    onSave={() => publishBatch(row.rules ?? [])}
                  />
                )}
              </details>
            ))}
          </details>
          <strong>{t('machine.recover')}</strong>
          {!data.reviews?.length && <small>{t('machine.noReview')}</small>}
          {data.reviews?.map((row) => (
            <div className="ea-review" key={row.action_id}>
              <button
                className="sand-btn"
                onClick={() => {
                  Review(row.action_id);
                  Proof('');
                }}
              >
                {row.host_id} · {row.action_id} · {new Date(row.updated_ms).toLocaleString(locale)}
              </button>
              {reviewId === row.action_id && (
                <>
                  <small>{t('machine.reviewAck')}</small>
                  <label>
                    {t('machine.proof')}
                    <input
                      className="sand-input"
                      value={proof}
                      onChange={(e) => Proof(e.target.value.trim())}
                    />
                  </label>
                  <div className="ea-line">
                    {(['observed', 'not_observed'] as const).map((disposition) => (
                      <button
                        key={disposition}
                        className="sand-btn"
                        disabled={busy || !/^[0-9a-f]{64}$/i.test(proof)}
                        onClick={() =>
                          void save(() =>
                            rpc.desktopReview({
                              id: row.action_id,
                              operation: crypto.randomUUID(),
                              disposition,
                              proof_digest: proof,
                            }),
                          )
                        }
                      >
                        {t(`machine.${disposition}`)}
                      </button>
                    ))}
                  </div>
                </>
              )}
            </div>
          ))}
          <strong>{t('machine.queue')}</strong>
          {!data.queue.length && <small>{t('machine.noQueue')}</small>}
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

// Apply a complete set in one CAS transaction. No intermediate wider grant.
export function jobTemplate(
  base: DesktopRule,
  department: string,
  job: string,
  bot: string,
  project: string,
) {
  if (
    ![base.host, department, job, bot, project].every(
      (s) => s.trim() === s && s.length > 0 && !s.includes(':'),
    )
  )
    return [];
  return [
    'enterprise',
    `host:${base.host}`,
    `department:${department}`,
    `job:${department}:${job}`,
    `bot:${bot}`,
    `project:${project}`,
  ].map((scope) => ({ ...base, scope }));
}

export function changeKind(old: DesktopRule | undefined, next: DesktopRule) {
  if (!old) return 'newRule';
  return old.enabled === next.enabled &&
    old.host === next.host &&
    old.resource === next.resource &&
    old.identity === next.identity &&
    old.mode === next.mode &&
    old.expires_ms === next.expires_ms &&
    old.max_steps === next.max_steps &&
    JSON.stringify([...old.actions].sort()) === JSON.stringify([...next.actions].sort())
    ? 'same'
    : 'changed';
}

function GrantBatch({
  rules,
  data,
  disabled,
  onSave,
}: {
  rules: DesktopRule[];
  data: DesktopOverview;
  disabled: boolean;
  onSave: () => void;
}) {
  const { t, locale } = useI18n();
  const [accepted, accept] = useState('');
  const digest = JSON.stringify([data.revision, rules]);
  if (!rules.length) return null;
  return (
    <div className="ea-review">
      {rules.map((r) => {
        const prev = data.rules.find((old) => r.scope === old.scope && r.target === old.target);
        const details = (row: DesktopRule) => (
          <span>
            {row.host} · {row.resource} · {row.identity} ·{' '}
            {row.mode === 'dedicated_auto'
              ? t('machine.dedicated_auto')
              : row.mode === 'confirm'
                ? t('machine.confirm')
                : t('machine.observe')}{' '}
            ·{' '}
            {actions
              .filter((op) => row.actions.includes(op))
              .map((op) => t(`machine.${op}`))
              .join(' / ')}{' '}
            · {t('machine.steps')} {row.max_steps} ·{' '}
            {new Date(row.expires_ms).toLocaleString(locale)} ·{' '}
            {t(row.enabled ? 'machine.on' : 'machine.off')}
          </span>
        );
        return (
          <details key={JSON.stringify([r.scope, r.target])}>
            <summary>
              {r.scope} · {r.target} · {t(`machine.${changeKind(prev, r)}`)}
            </summary>
            {prev && (
              <div>
                <del>{details(prev)}</del>
              </div>
            )}
            <div>{details(r)}</div>
          </details>
        );
      })}
      <label>
        <input
          type="checkbox"
          checked={accepted === digest}
          onChange={(e) => accept(e.target.checked ? digest : '')}
        />
        {t('machine.confirmRestore')}
      </label>
      <button
        className="sand-btn"
        disabled={
          disabled ||
          accepted !== digest ||
          rules.some((r) => r.enabled && r.expires_ms <= Date.now())
        }
        onClick={() => {
          accept('');
          onSave();
        }}
      >
        {t('machine.restoreRules')}
      </button>
    </div>
  );
}

export function RestrictedRules({ bot }: { bot?: string }) {
  const { t } = useI18n();
  const rpc = useAppRuntime().mainRpc;
  const [data, set] = useState<Pick<DesktopOverview, 'rules' | 'revision'>>();
  const [reason, R] = useState('');
  const [message, M] = useState('');
  const [busy, B] = useState(false);
  const [rule, select] = useState<DesktopRule>();
  const [limit, L] = useState(0);
  const [ops, O] = useState<string[]>([]);
  const load = async () => {
    B(true);
    select(undefined);
    set(undefined);
    try {
      set(await rpc.desktopRules());
      M('');
    } catch {
      M(t('machine.noGrants'));
    } finally {
      B(false);
    }
  };
  const rows = data?.rules.filter((r) => r.enabled && (!bot || r.scope === 'bot:' + bot)) ?? [];
  const submit = async (disable: boolean) => {
    if (!data || !rule || !reason.trim()) return;
    B(true);
    try {
      await rpc.desktopPublish({
        expected_revision: data.revision,
        operation: crypto.randomUUID(),
        reason,
        rules: [
          { ...rule, mode: rule.mode as Mode, enabled: !disable, actions: ops, max_steps: limit },
        ],
      });
      await load();
      R('');
      M(t('machine.stored'));
    } catch {
      M(t('machine.failed'));
    } finally {
      B(false);
    }
  };
  return (
    <section className="ea-machine ea-review" data-testid="limited-device-rules">
      <div className="ea-line">
        <strong>{t('machine.narrow')}</strong>
        <button className="sand-btn" disabled={busy} onClick={() => void load()}>
          {t('machine.refresh')}
        </button>
      </div>
      <small>{t('machine.onlyReduce')}</small>
      <span role="status">{message}</span>
      {data && !rows.length && <span>{t('machine.noGrants')}</span>}
      {rows.map((r) => (
        <button
          className="sand-btn"
          key={JSON.stringify([r.scope, r.target])}
          onClick={() => {
            select(r);
            L(r.max_steps);
            O(r.actions);
          }}
        >
          {r.scope} · {r.target} · {r.resource}
        </button>
      ))}
      {rule && (
        <>
          <div className="ea-fields">
            <label>
              {t('machine.reason')}
              <input className="sand-input" value={reason} onChange={(e) => R(e.target.value)} />
            </label>
            <label>
              {t('machine.steps')}
              <input
                className="sand-input"
                type="number"
                min={1}
                max={rule.max_steps}
                value={limit}
                onChange={(e) => L(Number(e.target.value))}
              />
            </label>
          </div>
          <div className="ea-line">
            {actions
              .filter((op) => rule.actions.includes(op))
              .map((op) => (
                <label key={op}>
                  <input
                    type="checkbox"
                    checked={ops.includes(op)}
                    onChange={(e) =>
                      O(e.target.checked ? [...ops, op] : ops.filter((x) => x !== op))
                    }
                  />
                  {t(`machine.${op}`)}
                </label>
              ))}
          </div>
          <div className="ea-line">
            {[false, true].map((disable) => (
              <button
                key={String(disable)}
                className="sand-btn"
                disabled={
                  busy ||
                  !reason.trim() ||
                  limit > rule.max_steps ||
                  limit < 1 ||
                  !Number.isInteger(limit)
                }
                onClick={() => void submit(disable)}
              >
                {t(disable ? 'machine.revoke' : 'machine.save')}
              </button>
            ))}
          </div>
        </>
      )}
    </section>
  );
}
