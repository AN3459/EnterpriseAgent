// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { expect, it, vi } from 'vitest';
import { SUPPORTED_LOCALES, translate } from '../../shared/i18n/index.js';
import { setActiveLocale } from '../i18n/index.js';
import { MemoryReceipts, memoryOnlyFailure } from '../components/memory-receipts.js';
import type { ToolCallEntry } from '../transcript-store/index.js';

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

const old: ToolCallEntry = {
  toolName: 'memory_save', callId: 'call1', argsSummary: 'key=reading', isMutating: true, output: '', stderr: '',
};

it('only replaces a generic verification error for memory-only failures with receipt information', () => {
  const error = 'tool_verification_failed';
  expect(memoryOnlyFailure({ tools: [old], error })).toBe(true);
  expect(memoryOnlyFailure({ tools: [old, { ...old, toolName: 'run_shell' }], error })).toBe(false);
  expect(memoryOnlyFailure({ tools: [old], error: 'duplicate_effect_needs_review' })).toBe(false);
  expect(memoryOnlyFailure({ tools: [], error })).toBe(false);
});

for (const locale of SUPPORTED_LOCALES) {
  it(`shows the current record only on demand in ${locale} and keeps past outcome separate`, async () => {
    setActiveLocale(locale);
    const div = document.createElement('div');
    const root = createRoot(div);
    const row = { key: 'reading', id: 'mem_1', scope: 'user', updated_at_ms: 1720000000000, content: 'Book time' };
    const lookup = vi.fn().mockResolvedValueOnce([{ ...row, key: 'other', content: 'Unrelated' }, row])
      .mockRejectedValueOnce(new Error('offline')).mockResolvedValue([]);
    const saved: ToolCallEntry = { ...old, callId: 'call2', memoryReceipt: {status:'saved', scope:'user', id:'mem_1'} };
    const check = () => act(async () => { div.querySelector('button')!.click(); });
    await act(async () => root.render(<MemoryReceipts tools={[old]} running={false} lookup={lookup} />));
    expect(lookup).not.toHaveBeenCalled();
    expect(div.textContent).toContain(translate(locale, 'chat.receipt.unknown'));
    await check();
    expect(lookup).toHaveBeenCalledWith('reading');
    expect(div.textContent).toContain('Book time');
    expect(div.textContent).not.toContain('Unrelated');
    await act(async () => { div.querySelectorAll('button')[1].click(); });
    expect(div.textContent).not.toContain('Book time');
    expect(div.textContent).not.toMatch(/\{time\}|\{scope\}|chat\.receipt/);
    await check();
    expect(div.textContent).toContain(translate(locale, 'chat.receipt.failed'));
    expect(div.textContent).not.toContain('Book time');
    await act(async () => root.render(<MemoryReceipts tools={[saved]} running={false} lookup={lookup} />));
    await check();
    expect(lookup).toHaveBeenCalledWith('mem_1');
    expect(div.textContent).toContain(translate(locale, 'chat.receipt.empty'));
    expect(div.textContent).toContain(translate(locale, 'chat.receipt.saved'));
    await act(async () => root.render(<MemoryReceipts tools={[old, { ...saved, memoryReceipt: { status: 'denied' } }]} running={false} />));
    expect(div.querySelector('button')).toBeNull();
    expect(div.textContent).toContain(translate(locale, 'chat.receipt.denied'));
    expect(div.querySelector('summary')?.textContent).toContain('2');
    expect(div.textContent).not.toContain('reading');
    await act(async () => root.unmount());
  });
}

for (const locale of SUPPORTED_LOCALES) {
  it(`confirms removal only for the current private revision in ${locale}`, async () => {
    setActiveLocale(locale);
    const div = document.createElement('div');
    const root = createRoot(div);
    const record = { key: 'preference.work_end', id: 'rec', scope: 'user', updated_at_ms: 1234, content: '7 pm' };
    const lookup = vi.fn().mockResolvedValue([record]);
    const forget = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    const tool: ToolCallEntry = { ...old, memoryReceipt: { automatic: true, status: 'updated', scope: 'user', id: 'rec' } };
    await act(async () => root.render(<MemoryReceipts tools={[tool]} running={false} lookup={lookup} forget={forget} />));
    expect(div.textContent).toContain(translate(locale, 'chat.receipt.updated'));
    expect(div.textContent).toContain(translate(locale, 'chat.receipt.auto'));
    const click = async (key: 'chat.receipt.check' | 'chat.receipt.forget' | 'common.cancel') => {
      const button = Array.from(div.querySelectorAll('button')).find(b => b.textContent === translate(locale, key));
      await act(async () => button!.click());
    };
    await click('chat.receipt.check');
    await click('chat.receipt.forget');
    await click('common.cancel');
    expect(forget).not.toHaveBeenCalled();
    await click('chat.receipt.forget');
    await click('chat.receipt.forget');
    expect(forget).toHaveBeenCalledWith(record);
    expect(div.textContent).toContain(translate(locale, 'chat.receipt.changed'));
    await click('chat.receipt.check');
    await click('chat.receipt.forget');
    await click('chat.receipt.forget');
    expect(div.textContent).toContain(translate(locale, 'chat.receipt.forgotten'));
    expect(div.textContent).not.toContain(record.content);
    expect(div.textContent).not.toMatch(/chat\.receipt/);
    await act(async () => root.unmount());
  });
}
