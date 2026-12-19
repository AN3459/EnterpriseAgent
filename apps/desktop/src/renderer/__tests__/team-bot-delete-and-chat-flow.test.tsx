// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { AgentProfile, EventMsg, SessionMeta, SystemRole } from '../../shared/ea-types.js';
import { SUPPORTED_LOCALES, translate } from '../../shared/i18n/index.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { setActiveLocale } from '../i18n/index.js';
import { getConversationPreview } from '../transcript-store/index.js';
import { TranscriptStage } from '../views/transcript-stage.js';
import { BotConfigureDialog } from '../views/modals/bot-configure-dialog.js';

const team: AgentProfile = {
  id: 'team',
  kind: 'team_bot',
  name: 'Ops Coordinator',
  handle: 'ops',
  description: '',
  instructions: '',
  avatar_shape: 'circle',
  avatar_color: '#407c68',
  owner_id: 'owner',
  owner_display_name: 'Owner',
  managers: ['manager'],
  approver_ids: [],
  published: true,
  default_mode: 'execute',
  default_security: 'auto_safe',
  isolate_worktree: false,
  allow_collaborator_routines: false,
  skill_names: [],
  mcp_server_ids: [],
  suggested_prompts: [],
  created_at_ms: 0,
  updated_at_ms: 0,
};
const session: SessionMeta = {
  session_id: 'current',
  agent_id: team.id,
  title: 'Ops',
  cwd: '/tmp',
  mode: 'execute',
  security: 'auto_safe',
  provider: {
    kind: 'mock',
    base_url: '',
    model: 'mock',
    context_window: 100000,
    max_output_tokens: 1024,
  },
  created_at_ms: 0,
  updated_at_ms: 0,
  last_seq: 0,
};
const usage = {
  prompt_tokens: 0,
  completion_tokens: 0,
  cached_tokens: 0,
  estimated_context_pct: 0,
};
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let runtime: AppRuntime;
let seq: number;
let resizeTranscript: () => void;
const deleteAgentRpc = vi.fn(async (_args: { agentId: string }) => ({ deleted: true }));

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  Object.assign(window, {
    grokDesktop: {
      mainRpc: {
        getAgentWork: async () => ({ tasks: [], subagents: [], async_tasks: [], routines: [] }),
        deleteGrokBotAgent: deleteAgentRpc,
      },
    },
  });
  resizeTranscript = () => {};
  vi.stubGlobal(
    'ResizeObserver',
    class {
      constructor(callback: () => void) {
        resizeTranscript = callback;
      }
      observe() {}
      disconnect() {}
    },
  );
  setActiveLocale('en-US');
  host = document.createElement('div');
  document.body.append(host);
  root = createRoot(host);
  runtime = new AppRuntime();
  runtime.boot = async () => {};
  vi.spyOn(runtime, 'listServerWorkspaces').mockResolvedValue([]);
  vi.spyOn(runtime, 'refreshRosterAndSessions').mockResolvedValue(undefined);
  seq = 0;
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  deleteAgentRpc.mockReset();
});

function selectRole(role: SystemRole, id: string) {
  runtime.appStore.update((prev) => ({
    ...prev,
    agents: [team],
    selectedAgentId: team.id,
    sessions: [session],
    selectedSessionId: session.session_id,
    authSession: {
      session_token: 'fixture',
      principal: {
        id,
        employee_id: '001',
        email: '',
        department: '',
        role_title: '',
        location: '',
        display_name: id,
        system_role: role,
      },
      capabilities: {
        can_configure_system: role === 'system_admin',
        can_manage_team_bots: role !== 'member',
        can_manage_skills: role !== 'member',
        managed_team_bot_ids: [team.id],
      },
      remember_me: false,
      issued_at_ms: 0,
      expires_at_ms: 1,
      source: 'test',
    },
  }));
}

async function render(content: React.ReactNode) {
  await act(async () =>
    root.render(<AppRuntimeProvider runtime={runtime}>{content}</AppRuntimeProvider>),
  );
}

function find<T extends HTMLElement>(selector: string): T {
  const node = host.querySelector<T>(selector);
  if (!node) throw new Error(`Missing ${selector}`);
  return node;
}

function button(text: string) {
  return [...host.querySelectorAll('button')].find((entry) => entry.textContent?.trim() === text);
}

async function emit(msg: EventMsg) {
  await act(async () =>
    runtime.transcripts.applyEvent(session.session_id, {
      session_id: session.session_id,
      seq: ++seq,
      timestamp_ms: Date.now(),
      msg,
    }),
  );
}

it.each([
  ['team_bot_admin', 'owner'],
  ['member', 'manager'],
  ['member', 'employee'],
] as const)('keeps deletion controls hidden for %s %s', async (role, id) => {
  selectRole(role, id);
  await render(<BotConfigureDialog agentId={team.id} initialTab="overview" />);
  expect(button('Delete Team Bot')).toBeUndefined();
  expect(deleteAgentRpc).not.toHaveBeenCalled();
});

it('requires confirmation, handles failure, and removes the deleted bot from the current selection', async () => {
  selectRole('system_admin', 'admin');
  runtime.openModal({ kind: 'bot-config', agentId: team.id, initialTab: 'overview' });
  deleteAgentRpc
    .mockRejectedValueOnce(new Error('offline'))
    .mockResolvedValueOnce({ deleted: true });
  await render(<BotConfigureDialog agentId={team.id} initialTab="overview" />);
  await act(async () => button('Delete Team Bot')!.click());
  expect(host.textContent).toContain(team.name);
  expect(document.activeElement).toBe(button('Cancel'));
  await act(async () => button('Cancel')!.click());
  expect(deleteAgentRpc).not.toHaveBeenCalled();
  await act(async () => button('Delete Team Bot')!.click());
  await act(async () => button('Confirm deletion')!.click());
  expect(find('[role="alert"]').textContent).toContain('Could not delete');
  await act(async () => button('Confirm deletion')!.click());
  expect(deleteAgentRpc).toHaveBeenLastCalledWith({ agentId: team.id });
  expect(runtime.appStore.get().agents).toEqual([]);
  expect(runtime.appStore.get().selectedSessionId).toBeNull();
  expect(runtime.appStore.get().modal).toBeNull();
});

it('follows a local send and thinking, preserves a history scroll, and jumps to the latest message', async () => {
  selectRole('system_admin', 'admin');
  const send = vi.spyOn(runtime, 'sendOrCreateAndSend').mockResolvedValue(undefined);
  await render(<TranscriptStage />);
  const scroller = find<HTMLDivElement>('.sand-transcript-scroll');
  let height = 500;
  let viewport = 100;
  let top = 0;
  Object.defineProperties(scroller, {
    clientHeight: { get: () => viewport },
    scrollHeight: { get: () => height },
    scrollTop: {
      get: () => top,
      set: (value: number) => {
        top = Math.min(value, height - viewport);
      },
    },
  });
  await act(async () => resizeTranscript());
  await act(async () => {
    scroller.scrollTop = 35;
    scroller.dispatchEvent(new Event('scroll'));
  });
  const draft = find<HTMLTextAreaElement>('textarea.sand-prompt-textarea');
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!.call(
      draft,
      'Review the status',
    );
    draft.dispatchEvent(new Event('input', { bubbles: true }));
  });
  await act(async () =>
    find<HTMLButtonElement>(`button[aria-label="${translate('en-US', 'composer.send')}"]`).click(),
  );
  expect(send).toHaveBeenCalledWith('Review the status', expect.anything());
  expect(scroller.scrollTop).toBe(400);

  height = 650;
  await emit({
    type: 'turn_started',
    turn_id: 'one',
    mode: 'execute',
    user_prompt: 'Review the status',
  });
  expect(scroller.scrollTop).toBe(550);
  height = 710;
  await emit({ type: 'reasoning_delta', delta: 'Check the service metrics.' });
  expect(scroller.scrollTop).toBe(610);
  height = 730;
  await act(async () => resizeTranscript());
  expect(scroller.scrollTop).toBe(630);

  await act(async () => {
    scroller.scrollTop = 100;
    scroller.dispatchEvent(new Event('scroll'));
  });
  height = 800;
  await emit({ type: 'text_delta', delta: 'Everything is healthy.' });
  expect(scroller.scrollTop).toBe(100);
  const jump = find<HTMLButtonElement>('.sand-scroll-bottom-anchor .sand-scroll-bottom-btn');
  await act(async () => jump.click());
  expect(scroller.scrollTop).toBe(700);
  expect(host.querySelector('.sand-scroll-bottom-btn')).toBeNull();
  await act(async () => {
    viewport = 60;
    scroller.dispatchEvent(new Event('scroll'));
  });
  expect(scroller.scrollTop).toBe(740);
  expect(host.querySelector('.sand-scroll-bottom-btn')).toBeNull();
});

it('folds structured and tagged thought content while keeping final Markdown and reasoning-only turns visible', async () => {
  selectRole('system_admin', 'admin');
  await render(<TranscriptStage />);
  await emit({
    type: 'turn_started',
    turn_id: 'one',
    mode: 'execute',
    user_prompt: 'Check the status',
  });
  await emit({ type: 'reasoning_delta', delta: 'Inspect the metrics.' });
  await emit({ type: 'text_delta', delta: 'The service is healthy.\n<think>Recheck alarms' });
  await emit({ type: 'text_delta', delta: '.</think>\nLiteral tag: `<think>`.' });
  await emit({ type: 'turn_completed', turn_id: 'one', status: 'completed', usage });
  const disclosure = find<HTMLDetailsElement>('details.sand-assistant-reasoning');
  expect(disclosure.open).toBe(false);
  expect(find('.sand-agent-bubble').textContent).toContain('The service is healthy.');
  expect(find('.sand-agent-bubble code').textContent).toBe('<think>');
  expect(find('.sand-agent-bubble').textContent).not.toContain('Recheck alarms');
  expect(
    getConversationPreview(runtime.transcripts.getOrCreate(session.session_id).get()).preview,
  ).not.toContain('Recheck alarms');
  const summary = disclosure.querySelector('summary')!;
  await act(async () => {
    summary.focus();
    summary.dispatchEvent(new KeyboardEvent('keydown', { key: ' ', bubbles: true }));
  });
  expect(document.activeElement).toBe(summary);
  await act(async () => summary.click());
  expect(disclosure.open).toBe(true);
  expect(disclosure.textContent).toContain('Inspect the metrics.');
  expect(disclosure.textContent).toContain('Recheck alarms.');

  await emit({ type: 'turn_started', turn_id: 'two', mode: 'execute', user_prompt: 'Look again' });
  await emit({ type: 'reasoning_delta', delta: 'No final message was produced.' });
  await emit({ type: 'turn_completed', turn_id: 'two', status: 'interrupted', usage });
  expect(host.querySelectorAll('.sand-assistant-reasoning')).toHaveLength(2);
});

it('localizes deletion, reasoning, and the scroll shortcut in every shipped locale', () => {
  for (const locale of SUPPORTED_LOCALES) {
    expect(translate(locale, 'tabs.overview.deleteTeamPrompt', { name: team.name })).toContain(
      team.name,
    );
    expect(translate(locale, 'chat.reasoning')).not.toContain('chat.');
    expect(translate(locale, 'chat.scrollLatest')).not.toContain('chat.');
  }
});

it.each(SUPPORTED_LOCALES)('shows one specific failure when replaying a legacy cutoff in %s', async (locale) => {
  setActiveLocale(locale);
  selectRole('system_admin', 'admin');
  await render(<TranscriptStage />);
  const error = 'malformed response: output_truncated';
  await emit({type:'turn_started', turn_id:'one', mode:'execute', user_prompt:'Edit slides'});
  await emit({type:'reasoning_delta', delta:'Planning'});
  await emit({type:'error', message:error});
  await emit({type:'checkpoint_created',checkpoint_id:'cp',label:'step',files_changed:[],created_at_ms:1});
  await emit({type:'turn_completed', turn_id:'one', status:'failed', usage, error});
  expect(host.querySelectorAll('.sand-error-strip')).toHaveLength(1);
  expect(find('.sand-error-strip').textContent).toBe(translate(locale, 'chat.outputTruncated'));
});

it.each(SUPPORTED_LOCALES)('renders a single live progress notice and a distinct call limit in %s', async (locale) => {
  setActiveLocale(locale);
  selectRole('system_admin', 'admin');
  await render(<TranscriptStage />);
  await emit({ type: 'turn_started', turn_id: 'long', mode: 'execute', user_prompt: 'PPT' });
  const update = (status: string, subagent_id = 'long') =>
    emit({ type: 'subagent_update', role: 'task_progress', subagent_id, status });
  await update('continuing');
  expect(find('[data-testid="task-progress"]').textContent).toBe(translate(locale, 'chat.stillRunning'));
  await update('finishing', 'previous');
  expect(find('[data-testid="task-progress"]').textContent).toBe(translate(locale, 'chat.stillRunning'));
  await update('finishing');
  expect(host.querySelectorAll('[data-testid="task-progress"]')).toHaveLength(1);
  expect(find('[data-testid="task-progress"]').textContent).toBe(translate(locale, 'chat.nearLimit'));
  await emit({ type: 'turn_completed', turn_id: 'long', status: 'failed', usage, error: 'budget_exceeded: calls' });
  expect(host.querySelector('[data-testid="task-progress"]')).toBeNull();
  expect(find('.sand-error-strip').textContent).toBe(translate(locale, 'chat.callLimit'));
  await emit({ type: 'turn_started', turn_id: 'other', mode: 'execute', user_prompt: 'Next' });
  expect(host.querySelector('[data-testid="task-progress"]')).toBeNull();
});
