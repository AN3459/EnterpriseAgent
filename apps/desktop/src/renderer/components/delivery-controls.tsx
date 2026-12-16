import React, { useEffect, useState } from 'react';
import type { GitRemoteApprovalView, SharedEntryView } from '../../shared/ea-types.js';
import { useAppRuntime } from '../app-runtime/index.js';
import { useI18n } from '../i18n/index.js';

export function GitRequests({ sessionId, canDecide }: { sessionId: string; canDecide: boolean }) {
  const runtime = useAppRuntime();
  const { t, locale } = useI18n();
  const [rows, setRows] = useState<GitRemoteApprovalView[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const [reason, setReason] = useState<Record<string, string>>({});
  useEffect(() => {
    if (busy) return;
    let live = true;
    const refresh = async () => {
      try {
        const results = await runtime.listGitRemoteApprovals?.(sessionId);
        if (live) setRows(results ?? []);
      } catch {
        if (live) setError(true);
      }
    };
    void refresh();
    const timer = setInterval(refresh, 10000);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [runtime, sessionId, busy]);
  async function request(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = event.currentTarget;
    const data = new FormData(form);
    const value = (key: string) => String(data.get(key) ?? '').trim();
    setBusy(true);
    setError(false);
    try {
      const next = await runtime.createGitRemoteApproval({
        sessionId,
        repo: value('repo'),
        target_ref: value('branch'),
        commit_sha: value('commit').toLowerCase(),
        diff_summary: value('summary'),
      });
      form.reset();
      setRows((old) => [next, ...old]);
    } catch {
      setError(true);
    } finally {
      setBusy(false);
    }
  }

  async function decide(
    row: GitRemoteApprovalView,
    action: 'approve' | 'reject' | 'revoke',
    protectedRef: boolean,
  ) {
    setBusy(true);
    setError(false);
    try {
      const options =
        protectedRef && action === 'approve'
          ? { allow_protected_branch: true, reason: reason[row.id]?.trim() }
          : {};
      const next = await runtime.decideGitRemoteApproval(sessionId, row.id, action, options);
      setRows((old) => old.map((r) => (r.id === row.id ? next : r)));
    } catch {
      setError(true);
    } finally {
      setBusy(false);
    }
  }
  return (
    <section className="sand-delivery" data-testid="git-requests">
      <strong>{t('stageF.push')}</strong>
      <details data-testid="git-request-form">
        <summary>{t('stageF.requestPush')}</summary>
        <form className="sand-delivery" onSubmit={request}>
          {(['repo', 'branch', 'commit', 'summary'] as const).map((field) => (
            <label key={field}>
              {t(`stageF.${field}`)}
              <input
                name={field}
                className="sand-input"
                required
                disabled={busy}
                pattern={
                  field === 'commit'
                    ? '[a-fA-F0-9]{40}([a-fA-F0-9]{24})?'
                    : field === 'repo'
                      ? '[^/ ]+/[^/ ]+'
                      : undefined
                }
              />
            </label>
          ))}
          <button className="sand-btn" type="submit" disabled={busy}>
            {t('stageF.requestPush')}
          </button>
        </form>
      </details>
      {error ? (
        <small role="alert">{t('stageF.failed')}</small>
      ) : (
        !rows.length && <small>{t('details.none')}</small>
      )}
      {rows.map((row) => {
        const protectedRef = /^(refs\/heads\/)?(main|master)$/.test(row.target_ref);
        const status =
          row.consumed_at_ms != null
            ? 'consumed'
            : ['pending', 'approved'].includes(row.status) && row.expires_at_ms <= Date.now()
              ? 'expired'
              : row.status;
        const labels: Record<string, string> = {
          pending: t('stageF.pending'),
          approved: t('stageF.approved'),
          rejected: t('stageF.rejected'),
          expired: t('stageF.expired'),
          consumed: t('stageF.consumed'),
          revoked: t('stageF.revoked'),
        };
        return (
          <article key={row.id} className="sand-delivery">
            <strong>
              {row.repo} · {row.target_ref}
            </strong>
            <small>
              {row.requester_id} · {labels[status] ?? status}
            </small>
            <code>{row.commit_sha}</code>
            <span>{row.diff_summary}</span>
            <small>
              {t('stageF.expires', { date: new Date(row.expires_at_ms).toLocaleString(locale) })}
            </small>
            {canDecide && status === 'pending' && (
              <>
                {protectedRef && (
                  <input
                    className="sand-input"
                    aria-label={t('stageF.protectedReason')}
                    placeholder={t('stageF.protectedReason')}
                    value={reason[row.id] ?? ''}
                    onChange={(e) => setReason({ ...reason, [row.id]: e.target.value })}
                  />
                )}
                <div className="sand-workspace-meta-row">
                  <button
                    className="sand-btn"
                    data-testid={'approve-' + row.id}
                    disabled={busy || (protectedRef && !reason[row.id]?.trim())}
                    onClick={() => void decide(row, 'approve', protectedRef)}
                  >
                    {t('details.approve')}
                  </button>
                  <button
                    className="sand-btn"
                    data-testid={'reject-' + row.id}
                    disabled={busy}
                    onClick={() => void decide(row, 'reject', protectedRef)}
                  >
                    {t('details.reject')}
                  </button>
                </div>
              </>
            )}
            {canDecide && status === 'approved' && (
              <button
                className="sand-btn"
                disabled={busy}
                data-testid={'revoke-' + row.id}
                onClick={() => void decide(row, 'revoke', false)}
              >
                {t('stageF.withdraw')}
              </button>
            )}
          </article>
        );
      })}
    </section>
  );
}

export function PublishShared({
  sessionId,
  entries,
  reload,
}: {
  sessionId: string;
  entries: SharedEntryView[];
  reload: () => Promise<void>;
}) {
  const runtime = useAppRuntime();
  const { t } = useI18n();
  const [path, setPath] = useState('shared/');
  const [content, setContent] = useState('');
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState('');
  const [version, setVersion] = useState(0);
  async function publish() {
    setBusy(true);
    try {
      const result = await runtime.publishSharedArtifact({
        session_id: sessionId,
        logical_path: path.trim(),
        content,
        expected_version: version,
      });
      setNotice(t('stageF.published', { path: result.path, version: String(result.version) }));
      setVersion(result.version);
      setContent('');
      await reload();
    } catch {
      setNotice(t('stageF.failed'));
    } finally {
      setBusy(false);
    }
  }
  return (
    <details>
      <summary>{t('stageF.publish')}</summary>
      <div className="sand-delivery">
        <input
          className="sand-input"
          aria-label={t('stageF.path')}
          value={path}
          disabled={busy}
          onChange={(e) => {
            setPath(e.target.value);
            setNotice('');
            setVersion(
              entries.find((r) => r.logical_path === e.target.value.trim())?.latest_version ?? 0,
            );
          }}
        />
        <textarea
          rows={4}
          className="sand-input"
          disabled={busy}
          aria-label={t('stageF.content')}
          placeholder={t('stageF.content')}
          value={content}
          onChange={(e) => setContent(e.target.value)}
        />
        <button
          className="sand-btn"
          data-testid="publish-shared"
          disabled={busy || !/^shared\/.+/.test(path.trim()) || !content.trim()}
          onClick={() => void publish()}
        >
          {t('stageF.publish')} · v{version + 1}
        </button>
        {notice && <small role="status">{notice}</small>}
      </div>
    </details>
  );
}

// Keep one change block, bounded by the common prefix and suffix, in linear space.
export function lineChanges(before: string, after: string) {
  const a = before.split('\n'),
    b = after.split('\n');
  let start = 0;
  while (start < a.length && a[start] === b[start]) start++;
  let endA = a.length,
    endB = b.length;
  while (endA > start && endB > start && a[endA - 1] === b[endB - 1]) {
    endA--;
    endB--;
  }
  return [
    ...a.slice(start, endA).map((line) => '- ' + line),
    ...b.slice(start, endB).map((line) => '+ ' + line),
  ];
}

export function SharedDiff({ entry, sessionId }: { entry: SharedEntryView; sessionId?: string }) {
  const runtime = useAppRuntime();
  const { t } = useI18n();
  const [from, setFrom] = useState(entry.latest_version - 1);
  const [to, setTo] = useState(entry.latest_version);
  const [lines, setLines] = useState<string[]>();
  const [busy, setBusy] = useState(false);
  async function compare() {
    setBusy(true);
    try {
      const [a, b] = await Promise.all(
        [from, to].map((v) =>
          runtime.readSharedArtifactVersion(entry.entry_id, v, undefined, sessionId),
        ),
      );
      setLines(
        a.truncated || b.truncated ? [t('stageF.truncated')] : lineChanges(a.content, b.content),
      );
    } catch {
      setLines([t('stageF.failed')]);
    } finally {
      setBusy(false);
    }
  }
  return (
    <details style={{ width: '100%' }}>
      <summary>{t('stageF.compare')}</summary>
      <div className="sand-workspace-meta-row">
        <input
          type="number"
          aria-label={t('stageF.from')}
          min={1}
          max={to - 1}
          value={from}
          disabled={busy}
          onChange={(e) => {
            setFrom(e.target.valueAsNumber);
            setLines(undefined);
          }}
        />
        <input
          type="number"
          aria-label={t('stageF.to')}
          min={from + 1}
          max={entry.latest_version}
          value={to}
          disabled={busy}
          onChange={(e) => {
            setTo(e.target.valueAsNumber);
            setLines(undefined);
          }}
        />
        <button
          className="sand-btn"
          data-testid={'diff-' + entry.entry_id}
          disabled={
            busy ||
            !(
              Number.isInteger(from) &&
              Number.isInteger(to) &&
              from >= 1 &&
              to > from &&
              to <= entry.latest_version
            )
          }
          onClick={() => void compare()}
        >
          {t('stageF.compare')}
        </button>
      </div>
      {lines && (
        <pre className="sand-diff">
          {lines.length
            ? lines.map((line, i) => (
                <div key={i} data-change={line[0]}>
                  {line}
                </div>
              ))
            : t('stageF.same')}
        </pre>
      )}
    </details>
  );
}
