import React, { useState } from 'react';
import type { MemoryRecord } from '../../shared/ea-types.js';
import { useI18n } from '../i18n/index.js';
import { isMemoryChange, type AssistantTurnEntry, type ToolCallEntry } from '../transcript-store/index.js';

export function memoryOnlyFailure(turn: Pick<AssistantTurnEntry, 'tools' | 'error'>): boolean {
  return turn.error === 'tool_verification_failed' && turn.tools.length > 0
    && turn.tools.every(isMemoryChange) && turn.tools.some(tool => !tool.memoryReceipt || tool.memoryReceipt.status === 'error');
}

type Lookup = (exact: string) => Promise<MemoryRecord[]>;

type Forget = (row: MemoryRecord) => Promise<boolean>;

function MemoryRow({ tool, lookup, forget }: { tool: ToolCallEntry; lookup?: Lookup; forget?: Forget }) {
  const { t, locale } = useI18n();
  const [result, setResult] = useState<MemoryRecord[] | 'loading' | 'failed'>();
  const [confirming, setConfirming] = useState(false);
  const [removal, setRemoval] = useState<'forgotten' | 'changed' | 'forgetFailed'>();
  const receipt = tool.memoryReceipt;
  const id = receipt && 'id' in receipt ? receipt.id : undefined;
  const key = tool.argsSummary.startsWith('key=') ? tool.argsSummary.slice(4).trim() : '';
  const exact = id ?? key;
  async function remove(row: MemoryRecord) {
    if (!forget || row.scope !== 'user' || row.id !== id) return;
    setConfirming(false);
    setResult('loading');
    try {
      setRemoval(await forget(row) ? 'forgotten' : 'changed');
    } catch {
      setRemoval('forgetFailed');
    }
    setResult(undefined);
  }
  async function verify() {
    setConfirming(false);
    setRemoval(undefined);
    if (!lookup || !exact) return;
    setResult('loading');
    try {
      // Older daemons may ignore the exact filter. Never render unrelated rows.
      const records = await lookup(exact);
      setResult(records.filter(row => id ? row.id === id : row.key === key || row.id === key));
    } catch {
      setResult('failed');
    }
  }
  return <div className="sand-memory-receipt">
    <div className="sand-memory-receipt__line">
      {receipt?.automatic && <span>{t('chat.receipt.auto')}</span>}
      <strong>{t(`chat.receipt.${receipt?.status ?? 'unknown'}`)}</strong>
      {receipt && 'scope' in receipt && <span>{t(`chat.receipt.${receipt.scope}`)}</span>}
      {lookup && !id && /^[a-z][a-z0-9_]{0,63}$/.test(key) && <code>{key}</code>}
      {lookup && exact && <button type="button" disabled={result === 'loading'} onClick={verify}>
        {t(result === 'loading' ? 'chat.receipt.loading' : 'chat.receipt.check')}
      </button>}
      {lookup && Array.isArray(result) && result.length > 0 &&
        <button type="button" onClick={() => { setConfirming(false); setResult(undefined); }}>{t('chat.receipt.hide')}</button>}
    </div>
    {lookup && <div aria-live="polite">
      {removal && t(`chat.receipt.${removal}`)}
      {result === 'failed' && t('chat.receipt.failed')}
      {Array.isArray(result) && (result.length === 0 ? t('chat.receipt.empty') : result.map(row =>
        <div key={row.id}>
          <span>{t('chat.receipt.current', { scope: t(`chat.receipt.${row.scope}`),
            time: new Date(row.updated_at_ms).toLocaleString(locale) })}</span>
          <div className="sand-memory-receipt__content">{row.content}</div>
          {forget && row.scope === 'user' && row.id === id && <div className="sand-memory-receipt__line">
            {confirming ? <>
              <span>{t('chat.receipt.confirmForget')}</span>
              <button type="button" onClick={() => remove(row)}>{t('chat.receipt.forget')}</button>
              <button type="button" onClick={() => setConfirming(false)}>{t('common.cancel')}</button>
            </> : <button type="button" onClick={() => setConfirming(true)}>{t('chat.receipt.forget')}</button>}
          </div>}
        </div>))}
    </div>}
  </div>;
}

export function MemoryReceipts({ tools, running, lookup, forget }: {
  tools: ToolCallEntry[]; running: boolean; lookup?: Lookup; forget?: Forget;
}) {
  const { t } = useI18n();
  const changes = tools.filter(tool => isMemoryChange(tool) && (!running || tool.memoryReceipt));
  if (!changes.length) return null;
  const rows = changes.map((tool, index) =>
    <MemoryRow key={JSON.stringify([index, tool.callId, tool.memoryReceipt])} tool={tool} lookup={lookup} forget={forget} />);
  if (changes.length === 1) return rows[0];
  const status = changes[0].memoryReceipt?.status ?? 'unknown';
  const same = changes.every(tool => (tool.memoryReceipt?.status ?? 'unknown') === status);
  return <details className="sand-memory-list">
    <summary>{changes.every(tool => tool.memoryReceipt?.automatic) && <strong>{t('chat.receipt.auto')} </strong>}
      {t(lookup ? 'chat.receipt.expand' : 'chat.receipt.list', { count: String(changes.length) })}
      {same && <span>{t(`chat.receipt.${status}`)}</span>}</summary>
    {rows}
  </details>;
}
