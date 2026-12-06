import React, { useMemo, useState } from 'react';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { resolveMemoryImportTarget } from '../../memory-import-target.js';
import { CardField, CardItems } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export const MemoryImportPanel: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const principal = state.authSession?.principal ?? null;
  const candidates = useMemo(
    () =>
      state.agents.filter(
        (agent) =>
          agent.kind !== 'group' &&
          (agent.kind === 'personal'
            ? agent.owner_id === principal?.id
            : agent.viewer_role !== 'viewer'),
      ),
    [principal?.id, state.agents],
  );
  const defaultTarget =
    resolveMemoryImportTarget(candidates, state.selectedAgentId)?.id ??
    candidates[0]?.id ??
    '';
  const [targetId, setTargetId] = useState(defaultTarget);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  const units = text.length;
  const tooLong = units > 100_000;
  const blank = text.trim().length === 0;
  const prompt =
    'Please export everything you remember about me as a plain-text list. Include long-term preferences, recurring projects, important decisions, and dated events. Do not include passwords, API keys, or private keys.';

  const copyPrompt = async () => {
    try {
      await navigator.clipboard.writeText(prompt);
      setNotice(t('tabs.memories.miPromptTitle'));
    } catch {
      setNotice(prompt);
    }
  };

  const submit = async () => {
    if (busy || blank || tooLong) return;
    setBusy(true);
    setNotice(null);
    try {
      const result = await runtime.importMemory({
        exportedText: text,
        targetAgentId: targetId || undefined,
      });
      setNotice(
        t('tabs.memories.miSuccess', {
          facts: String(result.imported_fact_count),
          skipped: String(result.skipped_credential_count),
        }),
      );
      await runtime.refreshRosterAndSessions().catch(() => {});
      await runtime.selectSession(result.session_id).catch(() => {});
      runtime.openModal(null);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      <CardItems title={t('tabs.memories.miTitle')}>
        <div className="sand-card-inset">
          <div>
            <strong>{t('tabs.memories.miPromptTitle')}</strong>
            <p style={{ color: 'var(--sand-text-secondary)', margin: '4px 0 8px' }}>
              {t('tabs.memories.miPromptDesc')}
            </p>
            <div className="sand-memory-import-prompt">
              <textarea
                className="sand-field-textarea"
                aria-label={t('tabs.memories.miPromptTitle')}
                rows={3}
                readOnly
                value={prompt}
                style={{ flex: 1 }}
              />
              <button type="button" className="sand-btn" data-size="sm" onClick={() => void copyPrompt()}>
                {t('common.copy')}
              </button>
            </div>
          </div>
          <CardField label={t('tabs.memories.miPlaceholder')} asTextarea>
            <textarea
              className="sand-field-textarea"
              rows={9}
              value={text}
              placeholder={t('tabs.memories.miPlaceholder')}
              onChange={(e) => setText(e.target.value)}
            />
          </CardField>
          <div
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              color: tooLong ? 'var(--sand-danger-bright)' : 'var(--sand-text-secondary)',
              gap: '8px',
              flexWrap: 'wrap',
              fontSize: '12px',
            }}
          >
            <span>{t('tabs.memories.miCount', { count: units.toLocaleString() })}</span>
            {tooLong && <span>{t('tabs.memories.miTooLong')}</span>}
            {blank && <span>{t('tabs.memories.miEmpty')}</span>}
          </div>
          <CardField label={t('tabs.memories.miTarget')}>
            <select value={targetId} onChange={(e) => setTargetId(e.target.value)}>
              {candidates.map((agent) => (
                <option key={agent.id} value={agent.id}>
                  {agent.name} (@{agent.handle})
                </option>
              ))}
            </select>
          </CardField>
          {notice && <div className="sand-standing-lock-badge">{notice}</div>}
          <div className="sand-card-actions">
            <button
              type="button"
              className="sand-btn"
              data-variant="primary"
              data-size="sm"
              disabled={busy || blank || tooLong || !targetId}
              onClick={() => void submit()}
            >
              {t('tabs.memories.miSubmit')}
            </button>
          </div>
        </div>
      </CardItems>
    </div>
  );
};
