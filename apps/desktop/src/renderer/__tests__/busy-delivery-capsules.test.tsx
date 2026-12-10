// @vitest-environment happy-dom
import React, { act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { DeliveryMode } from '../../shared/ea-types.js';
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

it('renders busy delivery capsules and updates selected delivery mode cleanly', async () => {
  const onMode = vi.fn();
  function Wrapper() {
    const [draft, setDraft] = useState('What are you working on?');
    const [mode, setMode] = useState<DeliveryMode>('auto');
    return (
      <ChatComposer
        draft={draft}
        onDraftChange={(val) => setDraft(val)}
        stagedAttachments={[]}
        onRemoveAttachment={() => {}}
        onPickFiles={() => {}}
        onBrowserFilesSelected={() => {}}
        onSend={() => {}}
        placeholder="Message"
        activeModelLabel="Test model"
        canConfigureModels={false}
        onOpenModelSettings={() => {}}
        showBusyDelivery={true}
        deliveryMode={mode}
        onDeliveryModeChange={(next) => {
          setMode(next);
          onMode(next);
        }}
        allowedOperations={['queue', 'steer', 'btw']}
      />
    );
  }

  await act(async () => root.render(<Wrapper />));
  const group = container.querySelector('[role="radiogroup"]');
  expect(group).not.toBeNull();
  const radios = Array.from(container.querySelectorAll<HTMLButtonElement>('[role="radio"]'));
  expect(radios).toHaveLength(4);
  expect(radios.map((b) => b.textContent)).toEqual([
    translate('en-US', 'composer.deliveryAuto'),
    translate('en-US', 'composer.deliveryBtw'),
    translate('en-US', 'composer.deliverySteer'),
    translate('en-US', 'composer.deliveryQueue'),
  ]);
  expect(radios[0]?.getAttribute('aria-checked')).toBe('true');

  await act(async () => radios[1]?.click());
  expect(onMode).toHaveBeenCalledWith('btw');
  expect(radios[1]?.getAttribute('aria-checked')).toBe('true');
});

it('disables Steer capsule when caller lacks steer permission or inside group rooms', async () => {
  await act(async () =>
    root.render(
      <ChatComposer
        draft="Hello"
        onDraftChange={() => {}}
        stagedAttachments={[]}
        onRemoveAttachment={() => {}}
        onPickFiles={() => {}}
        onBrowserFilesSelected={() => {}}
        onSend={() => {}}
        placeholder="Message"
        activeModelLabel="Test model"
        canConfigureModels={false}
        onOpenModelSettings={() => {}}
        showBusyDelivery={true}
        deliveryMode="auto"
        onDeliveryModeChange={() => {}}
        allowedOperations={['queue', 'btw']}
      />,
    ),
  );

  const radios = Array.from(container.querySelectorAll<HTMLButtonElement>('[role="radio"]'));
  const steerBtn = radios[2];
  expect(steerBtn?.disabled).toBe(true);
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

  // Verify three-locale parity without emojis
  for (const loc of ['en-US', 'zh-CN', 'ja-JP'] as const) {
    const badge = translate(loc, 'composer.sideQuestionBadge');
    expect(badge.length).toBeGreaterThan(0);
    expect(/\p{Extended_Pictographic}/u.test(badge)).toBe(false);
  }
});
