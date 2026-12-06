// @vitest-environment happy-dom
import React, { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { AgentProfile } from '../../shared/ea-types.js';
import { ChatComposer } from '../components/chat-composer.js';

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

async function mount(overrides: Partial<React.ComponentProps<typeof ChatComposer>> = {}) {
  const send = vi.fn();
  function Composer() {
    const [draft, setDraft] = useState('你好，');
    return (
      <ChatComposer
        draft={draft}
        onDraftChange={setDraft}
        stagedAttachments={[]}
        onRemoveAttachment={() => {}}
        onPickFiles={() => {}}
        onBrowserFilesSelected={() => {}}
        onSend={() => send(draft)}
        placeholder="Message"
        activeModelLabel="Test model"
        canConfigureModels={false}
        onOpenModelSettings={() => {}}
        {...overrides}
      />
    );
  }
  await act(async () => root.render(<Composer />));
  const textarea = container.querySelector('textarea');
  if (!textarea) throw new Error('Composer textarea did not mount');
  return { textarea, send };
}

async function press(
  textarea: HTMLTextAreaElement,
  key: string,
  options: KeyboardEventInit = {},
  keyCode = 0,
) {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...options });
  Object.defineProperty(event, 'keyCode', { value: keyCode });
  await act(async () => textarea.dispatchEvent(event));
  return event;
}

it.each([
  { isComposing: true, keyCode: 13 },
  { isComposing: false, keyCode: 229 },
])(
  'commits the IME draft before sending on a later Enter (%o)',
  async ({ isComposing, keyCode }) => {
    const { textarea, send } = await mount();
    const confirmation = await press(textarea, 'Enter', { isComposing }, keyCode);
    expect(confirmation.defaultPrevented).toBe(false);
    expect(send).not.toHaveBeenCalled();

    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set?.call(
        textarea,
        '你好，Alice',
      );
      textarea.dispatchEvent(new InputEvent('input', { bubbles: true, data: 'Alice' }));
    });
    expect(textarea.value).toBe('你好，Alice');
    expect((await press(textarea, 'Enter', { shiftKey: true })).defaultPrevented).toBe(false);
    expect(send).not.toHaveBeenCalled();
    expect((await press(textarea, 'Enter')).defaultPrevented).toBe(true);
    expect(send).toHaveBeenCalledExactlyOnceWith('你好，Alice');
  },
);

it('leaves candidate navigation with the IME when the group mention list is open', async () => {
  const member = { id: 'alice', name: 'Alice', handle: 'alice' } as AgentProfile;
  const applyMention = vi.fn();
  const changeMentionCursor = vi.fn();
  const dismissMention = vi.fn();
  const { textarea, send } = await mount({
    isGroupRoom: true,
    mentionSuggestions: [member],
    onApplyMention: applyMention,
    onMentionCursorChange: changeMentionCursor,
    onDismissMention: dismissMention,
  });
  for (const key of ['ArrowDown', 'ArrowUp', 'Tab', 'Escape', 'Enter']) {
    expect((await press(textarea, key, { isComposing: true })).defaultPrevented).toBe(false);
  }
  expect(changeMentionCursor).not.toHaveBeenCalled();
  expect(dismissMention).not.toHaveBeenCalled();
  expect(applyMention).not.toHaveBeenCalled();
  expect(send).not.toHaveBeenCalled();

  expect((await press(textarea, 'Enter')).defaultPrevented).toBe(true);
  expect(applyMention).toHaveBeenCalledExactlyOnceWith(member);
  expect(send).not.toHaveBeenCalled();
});
