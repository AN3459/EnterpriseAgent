// @vitest-environment happy-dom
import React, { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { translate } from '../../shared/i18n/index.js';
import { ChatComposer } from '../components/chat-composer.js';
import { setActiveLocale } from '../i18n/index.js';
import { createEmptyTranscriptState, reduceSessionEvent } from '../transcript-store/index.js';

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  setActiveLocale('en-US');
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

it('renders unified composer without delivery mode selectors even while running and allows immediate follow-ups', async () => {
  const sent: string[] = [];
  const onInterrupt = vi.fn();
  function Wrapper() {
    const [draft, setDraft] = useState('');
    return (
      <ChatComposer
        draft={draft}
        onDraftChange={(val) => setDraft(val)}
        stagedAttachments={[]}
        onRemoveAttachment={() => {}}
        onPickFiles={() => {}}
        onBrowserFilesSelected={() => {}}
        onSend={() => {
          const text = draft.trim();
          if (!text) return;
          sent.push(text);
          setDraft('');
        }}
        onInterrupt={onInterrupt}
        isRunning={true}
        placeholder="Message"
        activeModelLabel="Test model"
        canConfigureModels={false}
        onOpenModelSettings={() => {}}
      />
    );
  }

  await act(async () => root.render(<Wrapper />));
  // Zero delivery mode radiogroups or capsules
  expect(container.querySelector('[role="radiogroup"]')).toBeNull();
  expect(container.querySelectorAll('[role="radio"]')).toHaveLength(0);
  expect(container.querySelector('.sand-delivery-capsules')).toBeNull();

  const textarea = container.querySelector('textarea')!;
  const attachBtn = container.querySelector<HTMLButtonElement>('.sand-prompt-attach')!;
  const stopBtn = container.querySelector<HTMLButtonElement>('.sand-prompt-stop')!;
  expect(textarea.disabled).toBe(false);
  expect(attachBtn.disabled).toBe(false);
  expect(stopBtn).not.toBeNull();

  // Send 3 messages rapidly while still running
  for (const msg of ['First check logs', 'Also run lint', 'Do not commit yet']) {
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set?.call(textarea, msg);
      textarea.dispatchEvent(new InputEvent('input', { bubbles: true, data: msg }));
    });
    const sendBtn = container.querySelector<HTMLButtonElement>('.sand-prompt-send')!;
    expect(sendBtn.getAttribute('aria-label')).toBe(translate('en-US', 'composer.send'));
    expect(sendBtn.disabled).toBe(false);
    // Stop button stays independently available alongside Send
    expect(container.querySelector('.sand-prompt-stop')).not.toBeNull();

    await act(async () => {
      textarea.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    });
    expect(textarea.value).toBe('');
    expect(textarea.disabled).toBe(false);
  }

  expect(sent).toEqual(['First check logs', 'Also run lint', 'Do not commit yet']);

  await act(async () => {
    container.querySelector<HTMLButtonElement>('.sand-prompt-stop')?.click();
  });
  expect(onInterrupt).toHaveBeenCalledTimes(1);
});

it('reduces side_question_started and side_question_answered without mutating turnActive', () => {
  let state = createEmptyTranscriptState('sess_test');
  state = reduceSessionEvent(state, {
    seq: 1,
    timestamp_ms: 100,
    session_id: 'sess_test',
    msg: {
      type: 'turn_started',
      turn_id: 't1',
      user_prompt: 'Long task',
      mode: 'execute',
    },
  });
  expect(state.turnActive).toBe(true);

  state = reduceSessionEvent(state, {
    seq: 2,
    timestamp_ms: 110,
    session_id: 'sess_test',
    msg: {
      type: 'side_question_started',
      question_id: 'btw_1',
      question: 'Status check?',
    },
  });
  expect(state.turnActive).toBe(true);
  const runningCard = state.items.find((it) => it.kind === 'side-question');
  expect(runningCard).toMatchObject({
    kind: 'side-question',
    questionId: 'btw_1',
    status: 'running',
  });

  state = reduceSessionEvent(state, {
    seq: 3,
    timestamp_ms: 210,
    session_id: 'sess_test',
    msg: {
      type: 'side_question_answered',
      question_id: 'btw_1',
      question: 'Status check?',
      answer: 'Still running Long task.',
      elapsed_ms: 100,
    },
  });
  expect(state.turnActive).toBe(true);
  const completedCard = state.items.find((it) => it.kind === 'side-question');
  expect(completedCard).toMatchObject({
    kind: 'side-question',
    questionId: 'btw_1',
    status: 'completed',
    answer: 'Still running Long task.',
    elapsedMs: 100,
  });

  // Verify three-locale parity without emojis for continuous chat & composer keys
  for (const loc of ['en-US', 'zh-CN', 'ja-JP'] as const) {
    const keys = [
      'composer.sideQuestionBadge',
      'composer.send',
      'chat.msgSending',
      'chat.msgUploading',
      'chat.msgWaitingBotBusy',
      'chat.msgWaitingPending',
      'chat.msgFailed',
      'chat.msgRetry',
      'chat.msgServerUpgradeRequired',
      'details.runsTitle',
      'details.runCancel',
      'details.runResume',
    ] as const;
    for (const key of keys) {
      const value = translate(loc, key, { count: 2 });
      expect(value).not.toBe(key);
      expect(value.length).toBeGreaterThan(0);
      expect(/\p{Extended_Pictographic}/u.test(value)).toBe(false);
    }
  }
});
