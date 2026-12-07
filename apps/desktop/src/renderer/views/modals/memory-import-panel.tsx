import React, { useState } from 'react';
import { useAppRuntime } from '../../app-runtime/index.js';
import { CardField } from '../../components/card-field.js';
import { useI18n } from '../../i18n/index.js';
import type { ImportedPersonalMemoryDoc } from '../../../shared/ea-types.js';

export function MemoryImportPanel({
  agentId,
  onImported,
  onCancel,
}: {
  agentId: string;
  onImported: (result: ImportedPersonalMemoryDoc) => void;
  onCancel: () => void;
}) {
  const runtime = useAppRuntime();
  const { t, formatNumber } = useI18n();
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const tooLong = text.length > 100_000;

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (busy || !text.trim() || tooLong) return;
    setBusy(true);
    setError(false);
    try {
      const result = await runtime.mainRpc.importPersonalMemoryDoc({ agentId, exportedText: text });
      runtime.handleAgentStateChanged(agentId, ['memoryFacts', 'teamSummary', 'memoryDoc']);
      onImported(result);
    } catch {
      setError(true);
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="sand-memory-inline-import" onSubmit={(event) => void submit(event)}>
      <CardField label={t('tabs.memories.miPlaceholder')} asTextarea>
        <textarea
          className="sand-field-textarea"
          rows={6}
          value={text}
          disabled={busy}
          onChange={(event) => setText(event.target.value)}
        />
      </CardField>
      <div className="sand-memory-import-footer">
        <span>{t('tabs.memories.miCount', { count: formatNumber(text.length) })}</span>
        <div className="sand-card-actions">
          <button
            type="button"
            className="sand-btn"
            data-size="sm"
            disabled={busy}
            onClick={onCancel}
          >
            {t('common.cancel')}
          </button>
          <button
            type="submit"
            className="sand-btn"
            data-size="sm"
            data-variant="primary"
            disabled={busy || tooLong || !text.trim()}
          >
            {t(busy ? 'brainDocs.brainImporting' : 'tabs.memories.miSubmit')}
          </button>
        </div>
      </div>
      {tooLong && <div role="alert">{t('tabs.memories.miTooLong')}</div>}
      {error && <div role="alert">{t('brainDocs.brainImportError')}</div>}
    </form>
  );
}
