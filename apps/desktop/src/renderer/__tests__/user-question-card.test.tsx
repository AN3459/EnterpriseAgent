// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { Event, UserQuestionItem, UserQuestionResponse } from '../../shared/ea-types.js';
import { translate } from '../../shared/i18n/index.js';
import { GroupActivity } from '../components/group-activity.js';
import { UserQuestionCard } from '../components/user-question-card.js';
import { setActiveLocale } from '../i18n/index.js';
import { resolveAssistantActivityLabel } from '../transcript-row-actions/index.js';
import {
  createEmptyTranscriptState,
  getConversationPreview,
  getVisibleTranscriptItems,
  reduceSessionEvent,
  type UserQuestionEntry,
} from '../transcript-store/index.js';

const SAMPLE_QUESTIONS: UserQuestionItem[] = [
  {
    id: 'conflict_policy',
    header: 'Exception Policy',
    question: 'How should duplicate employee IDs be handled during batch import?',
    multi_select: false,
    options: [
      {
        label: '(Recommended) Roll back entire batch',
        description: 'Guarantees atomic consistency without partial writes.',
      },
      {
        label: 'Skip conflicting rows and return report',
        description: 'Best for idempotent sync retries.',
      },
    ],
  },
  {
    id: 'notify_channels',
    header: 'Audit & Alerts',
    question: 'Which audit or notification actions should fire on completion?',
    multi_select: true,
    options: [
      {
        label: 'Audit log + initiator inbox (Recommended)',
        description: 'Always record diff summary in audit ledger.',
      },
      {
        label: 'Email department owner',
        description: 'Notify manager when >50 accounts change.',
      },
    ],
  },
];

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  (globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  setActiveLocale('en-US');
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => {
    root.unmount();
  });
  container.remove();
});

it('reduces user_question_required idempotently and updates resolved states and preview', () => {
  let state = createEmptyTranscriptState('sess_uq_1');
  const reqEv: Event = {
    seq: 1,
    timestamp_ms: 1000,
    session_id: 'sess_uq_1',
    turn_id: 'turn_1',
    msg: {
      type: 'user_question_required',
      request_id: 'uq_101',
      call_id: 'call_1',
      questions: SAMPLE_QUESTIONS,
      speaker: {
        kind: 'agent',
        agent_id: 'agt_team_req_analyst',
        handle: 'req-analyst',
        name: 'Requirements & Impact Analyst',
      },
    },
  };
  state = reduceSessionEvent(state, reqEv);
  // Duplicate delivery with higher seq must remain idempotent without adding a second card
  state = reduceSessionEvent(state, { ...reqEv, seq: 2 });
  const visiblePending = getVisibleTranscriptItems(state.items);
  expect(visiblePending).toHaveLength(1);
  expect(visiblePending[0].kind).toBe('user-question');
  expect(getConversationPreview(state, 'en-US').preview).toBe(
    translate('en-US', 'chat.userQuestion.previewWaiting'),
  );

  // Resolve as submitted and confirm card stays visible in history as compact summary
  state = reduceSessionEvent(state, {
    seq: 3,
    timestamp_ms: 2000,
    session_id: 'sess_uq_1',
    turn_id: 'turn_1',
    msg: {
      type: 'user_question_resolved',
      request_id: 'uq_101',
      response: {
        outcome: 'submitted',
        answers: {
          conflict_policy: {
            selected_labels: ['Skip conflicting rows and return report'],
            custom_text: 'Retry transient DB locks twice',
          },
        },
      },
      answered_by: {
        kind: 'human',
        principal_id: 'usr_alice',
        display_name: 'Alice Chen',
      },
    },
  });
  const visibleResolved = getVisibleTranscriptItems(state.items);
  expect(visibleResolved).toHaveLength(1);
  if (visibleResolved[0].kind === 'user-question') {
    expect(visibleResolved[0].questionRequest.resolvedResponse?.outcome).toBe('submitted');
    expect(visibleResolved[0].questionRequest.answeredBy).toMatchObject({
      kind: 'human',
      display_name: 'Alice Chen',
    });
  }

  // Post-clarification assistant text delta renders chronologically AFTER the resolved user-question card
  state = reduceSessionEvent(state, {
    seq: 4,
    timestamp_ms: 2100,
    session_id: 'sess_uq_1',
    turn_id: 'turn_1',
    msg: {
      type: 'text_delta',
      delta: 'Finalized specification ready.',
      speaker: {
        kind: 'agent',
        agent_id: 'agt_team_req_analyst',
        handle: 'req-analyst',
        name: 'Requirements & Impact Analyst',
      },
    },
  });
  const afterReply = getVisibleTranscriptItems(state.items);
  expect(afterReply.map((i) => i.kind)).toEqual(['user-question', 'assistant-turn']);

  // Activity label maps ask_user_question cleanly across all 3 locales
  for (const loc of ['en-US', 'zh-CN', 'ja-JP'] as const) {
    const label = resolveAssistantActivityLabel(
      {
        id: 'a-1',
        kind: 'assistant-turn',
        turnId: 'turn_1',
        reasoning: '',
        text: '',
        tools: [
          {
            callId: 'c1',
            toolName: 'ask_user_question',
            argsSummary: '',
            isMutating: false,
            output: '',
            stderr: '',
          },
        ],
        diffs: [],
        status: 'running',
      },
      loc,
    );
    expect(label).toBe(translate(loc, 'chat.userQuestion.waitingStatus'));
  }
});

it('supports single-select, multi-select, custom input, skip, and read-only resolved rendering across locales', () => {
  const onRespond = vi.fn<(res: UserQuestionResponse) => void>();
  const entry: UserQuestionEntry = {
    requestId: 'uq_dom_1',
    callId: 'call_dom_1',
    turnId: 'turn_dom_1',
    questions: SAMPLE_QUESTIONS,
    resolvedResponse: null,
    speaker: {
      kind: 'agent',
      agent_id: 'agt_team_req_analyst',
      handle: 'req-analyst',
      name: 'Requirements & Impact Analyst',
    },
  };

  act(() => {
    root.render(<UserQuestionCard entry={entry} onRespond={onRespond} />);
  });

  // Recommended single-select option starts pre-selected
  const opt0 = container.querySelector<HTMLButtonElement>(
    '[data-testid="user-question-opt-conflict_policy-0"]',
  )!;
  const opt1 = container.querySelector<HTMLButtonElement>(
    '[data-testid="user-question-opt-conflict_policy-1"]',
  )!;
  expect(opt0.getAttribute('aria-checked')).toBe('true');
  expect(opt1.getAttribute('aria-checked')).toBe('false');

  // Switch single-select to option 1 and select both multi-select checkboxes + custom text
  act(() => {
    opt1.click();
    container
      .querySelector<HTMLButtonElement>('[data-testid="user-question-opt-notify_channels-0"]')!
      .click();
    container
      .querySelector<HTMLButtonElement>('[data-testid="user-question-opt-notify_channels-1"]')!
      .click();
  });
  expect(opt0.getAttribute('aria-checked')).toBe('false');
  expect(opt1.getAttribute('aria-checked')).toBe('true');

  const customInput = container.querySelector<HTMLInputElement>(
    '[data-testid="user-question-custom-conflict_policy"]',
  )!;
  act(() => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
    setter?.call(customInput, '  Include row line numbers in error CSV  ');
    customInput.dispatchEvent(new Event('input', { bubbles: true }));
  });

  // Submit answers
  act(() => {
    container
      .querySelector<HTMLButtonElement>('[data-testid="user-question-submit-uq_dom_1"]')!
      .click();
  });

  expect(onRespond).toHaveBeenCalledTimes(1);
  expect(onRespond).toHaveBeenLastCalledWith({
    outcome: 'submitted',
    answers: {
      conflict_policy: {
        selected_labels: ['Skip conflicting rows and return report'],
        custom_text: 'Include row line numbers in error CSV',
      },
      notify_channels: {
        selected_labels: [
          'Audit log + initiator inbox (Recommended)',
          'Email department owner',
        ],
      },
    },
  });

  // Skip / Use recommended defaults button
  act(() => {
    container
      .querySelector<HTMLButtonElement>('[data-testid="user-question-skip-uq_dom_1"]')!
      .click();
  });
  expect(onRespond).toHaveBeenLastCalledWith({ outcome: 'skipped' });

  // Render resolved states in zh-CN and ja-JP without emojis
  for (const loc of ['zh-CN', 'ja-JP'] as const) {
    act(() => {
      setActiveLocale(loc);
      root.render(
        <UserQuestionCard
          entry={{
            ...entry,
            resolvedResponse: {
              outcome: 'submitted',
              answers: {
                conflict_policy: {
                  selected_labels: ['(Recommended) Roll back entire batch'],
                  custom_text: 'Log transaction ID',
                },
              },
            },
            answeredBy: {
              kind: 'human',
              principal_id: 'usr_alice',
              display_name: 'Alice Chen',
            },
          }}
          onRespond={onRespond}
        />,
      );
    });
    const text = container.textContent ?? '';
    expect(text).toContain(translate(loc, 'chat.userQuestion.resolvedSubmitted'));
    expect(text).toContain('Roll back entire batch');
    expect(text).toContain('Log transaction ID');
    expect(/\p{Extended_Pictographic}/u.test(text)).toBe(false);
  }
});

it('localizes the group owner, advisory role and held specification decision', () => {
  const entry: UserQuestionEntry = {
    requestId: 'spec_cr_test',
    callId: 'ask_user_question',
    turnId: 'turn',
    questions: [{
      id: 'spec_ambiguity',
      header: 'Specification decision',
      question: 'Clarify the requirement.\nWhich limit applies?',
      multi_select: false,
      options: ['Clarify and revise', 'Keep paused'].map((label) => ({ label, description: '' })),
    }],
    resolvedResponse: null,
  };
  for (const locale of ['en-US', 'zh-CN', 'ja-JP'] as const) {
    act(() => {
      setActiveLocale(locale);
      root.render(<>
        <GroupActivity members={[
          { agent_id: '1', handle: 'dev', name: 'Dev', role: 'primary', status: 'thinking' },
          { agent_id: '2', handle: 'qa', name: 'QA', role: 'advisory', status: 'thinking' },
        ]} />
        <UserQuestionCard entry={entry} onRespond={vi.fn()} />
      </>);
    });
    for (const key of ['details.primaryActor', 'details.advisoryReadonly', 'botCollab.specHeading',
      'botCollab.specInstruction', 'botCollab.specClarify', 'botCollab.specHold'] as const) {
      expect(container.textContent).toContain(translate(locale, key));
    }
    expect(container.textContent).toContain('Which limit applies?');
    expect(container.textContent).not.toMatch(/\p{Emoji_Presentation}/u);
  }
});
