// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  AgentWorkSnapshot,
  EventMsg,
  PrincipalRecord,
  TeamBotQueueItemView,
} from '../../shared/ea-types.js';
import { translate } from '../../shared/i18n/index.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { shouldSendAsSteer } from '../chat-stage-identity/index.js';
import { setActiveLocale } from '../i18n/index.js';
import { createEmptyTranscriptState, reduceSessionEvent } from '../transcript-store/index.js';
import { BotDetailsPane } from '../views/bot-details-pane.js';
import { TranscriptStage } from '../views/transcript-stage.js';
import { OverviewTab } from '../views/tabs/overview-tab.js';

const team: AgentProfile = {
  id: 'agt_team_sec_fixer',
  kind: 'team_bot',
  name: 'Dependency Fixer',
  handle: 'sec-fixer',
  description: '',
  instructions: '',
  avatar_shape: 'circle',
  avatar_color: '#407c68',
  owner_id: 'usr_alice',
  owner_display_name: 'Alice Chen',
  managers: [],
  approver_ids: [],
  published: true,
  default_mode: 'execute',
  default_security: 'auto_safe',
  isolate_worktree: false,
  allow_collaborator_routines: false,
  skill_names: [],
  mcp_server_ids: [],
  suggested_prompts: [],
  created_at_ms: 1,
  updated_at_ms: 1,
};

const bob: PrincipalRecord = {
  id: 'usr_bob',
  display_name: 'Bob Wu',
  employee_id: 'E1003',
  email: 'bob@example.test',
  department: 'Engineering',
  role_title: 'Engineer',
  location: 'Shenzhen',
  system_role: 'member',
};

const workspace = '/srv/workspaces/team_bots/agt_team_sec_fixer';
const aliceTask: TeamBotQueueItemView = {
  queue_id: 'tbq_alice',
  agent_id: team.id,
  session_id: 'sess_alice',
  caller_id: 'usr_alice',
  caller_display_name: 'Alice Chen',
  caller_employee_id: 'E1001',
  prompt_summary: 'Fix authentication in repo-alpha',
  status: 'running',
  current_step: 'tool:git',
  position: 0,
  enqueued_at_ms: 1,
  started_at_ms: 2,
  can_cancel: false,
};
const bobTask: TeamBotQueueItemView = {
  ...aliceTask,
  queue_id: 'tbq_bob',
  session_id: 'sess_bob',
  caller_id: bob.id,
  caller_display_name: bob.display_name,
  caller_employee_id: bob.employee_id,
  prompt_summary: 'Review dependency licenses in repo-beta',
  status: 'queued',
  current_step: null,
  position: 1,
  started_at_ms: null,
  can_cancel: true,
};
const carolTask: TeamBotQueueItemView = {
  ...bobTask,
  queue_id: 'tbq_carol',
  session_id: 'sess_carol',
  caller_id: 'usr_carol',
  caller_display_name: 'Carol Lin',
  caller_employee_id: 'E1002',
  prompt_summary: 'Summarize monthly security work',
  position: 2,
  can_cancel: false,
};

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let runtime: AppRuntime;
let snapshot: AgentWorkSnapshot;
const getAgentWork = vi.fn(async () => snapshot);
const cancelAgentQueuedTask = vi.fn(async () => {
  snapshot = {
    ...snapshot,
    queue: { ...snapshot.queue!, queued: [{ ...carolTask, position: 1 }] },
  };
  return { cancelled: true };
});

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  Object.assign(window, {
    grokDesktop: {
      isSmokeTest: false,
      mainRpc: {
        getAgentWork,
        cancelAgentQueuedTask,
        listAgentTasks: async () => [],
        listAgentReviews: async () => [],
        listSessionArtifacts: async () => [],
        listAgentConnectors: async () => ({ can_configure: false, connectors: [] }),
        getBotSoulDoc: async () => null,
        getBotMemoryDoc: async () => null,
      },
    },
  });
  setActiveLocale('zh-CN');
  snapshot = {
    agent_id: team.id,
    generated_at_ms: 1,
    tasks: [],
    subagents: [],
    async_tasks: [],
    routines: [],
    queue: { shared_workspace_cwd: workspace, active: aliceTask, queued: [bobTask, carolTask] },
  };
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  runtime = new AppRuntime();
  runtime.boot = async () => {};
  runtime.sidebarStore.update((state) => ({ ...state, infoPaneOpen: true }));
  runtime.appStore.update((state) => ({
    ...state,
    activePrincipalId: bob.id,
    authSession: {
      session_token: 'fixture',
      principal: bob,
      capabilities: {
        can_configure_system: false,
        can_manage_team_bots: false,
        can_manage_skills: false,
        managed_team_bot_ids: [],
      },
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 2,
      source: 'test',
    },
    agents: [team],
    selectedAgentId: team.id,
  }));
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

function board(testId: string): HTMLElement {
  const element = container.querySelector<HTMLElement>(`[data-testid="${testId}"]`);
  if (!element) throw new Error(`Missing ${testId}`);
  return element;
}

it('shows the same current task and queue in chat and details and lets Bob cancel only his entry', async () => {
  await act(async () =>
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <TranscriptStage />
        <BotDetailsPane />
      </AppRuntimeProvider>,
    ),
  );
  const banner = board('team-bot-queue-banner');
  const details = board('details-team-bot-queue');
  expect(getAgentWork).toHaveBeenCalledTimes(1);
  expect(banner.title).toBe(workspace);
  expect(details.querySelector(`[title="${workspace}"]`)?.textContent).toBe(team.id);
  expect(banner.querySelector('.sand-team-bot-activity-text[data-moving]')?.textContent)
    .toBe('运行工具 git');
  expect(details.querySelector('.sand-team-bot-activity-text')).toBeNull();

  for (const view of [banner, details]) {
    expect(view.textContent).toContain('Alice Chen (E1001)');
    expect(view.textContent).toContain(aliceTask.prompt_summary);
    expect(view.textContent).toContain('运行工具 git');
    const rows = view.querySelectorAll('ol li');
    expect([...rows].map((row) => row.firstElementChild?.textContent)).toEqual(['#1', '#2']);
    expect(rows[0].textContent).toContain('Bob Wu (E1003)');
    expect(rows[0].querySelector('button')?.textContent).toBe('取消排队');
    expect(rows[1].textContent).toContain('Carol Lin (E1002)');
    expect(rows[1].querySelector('button')).toBeNull();
  }

  await act(async () => banner.querySelector<HTMLButtonElement>('li button')?.click());
  expect(cancelAgentQueuedTask).toHaveBeenCalledWith({
    agentId: team.id,
    queueId: bobTask.queue_id,
  });
  expect(details.querySelectorAll('li')).toHaveLength(1);
  expect(details.querySelector('li')?.textContent).toContain('#1Carol Lin');

  snapshot = { ...snapshot, queue: { ...snapshot.queue!, active: null, queued: [] } };
  await act(async () => runtime.handleAgentStateChanged(team.id, ['work', 'queue']));
  expect(getAgentWork).toHaveBeenCalledTimes(3);
  expect(runtime.appStore.get().stateRevisions.work).toBe(2);
  expect(container.querySelector('[data-testid="team-bot-queue-banner"]')).toBeNull();
  expect(details.textContent).toContain('当前空闲');
});

async function mountRunningTeamBot() {
  const sessionId = bobTask.session_id;
  const turnId = 'turn_team';
  snapshot = {
    ...snapshot,
    queue: {
      shared_workspace_cwd: workspace,
      active: { ...bobTask, status: 'running', position: 0 },
      queued: [],
    },
  };
  runtime.appStore.update((state) => ({ ...state, selectedSessionId: sessionId }));
  await act(async () => root.render(
    <AppRuntimeProvider runtime={runtime}><TranscriptStage /></AppRuntimeProvider>,
  ));
  let seq = 0;
  async function emit(msg: EventMsg) {
    await act(async () => runtime.transcripts.applyEvent(sessionId, {
      session_id: sessionId,
      timestamp_ms: 1,
      seq: ++seq,
      msg,
    }));
  }
  await emit({ type: 'turn_started', turn_id: turnId, mode: 'execute', user_prompt: 'Review dependencies.' });
  return { emit, turnId };
}

function inlineActivity() {
  return container.querySelector('.sand-team-bot-turn-activity[role="status"]');
}

it('keeps one activity label through a partial reply, tool use, and an approval pause', async () => {
  const { emit, turnId } = await mountRunningTeamBot();
  expect(inlineActivity()?.textContent).toBe(translate('zh-CN', 'activity.thinking'));
  expect(container.querySelectorAll('.sand-team-bot-activity-text[data-moving]')).toHaveLength(1);

  await emit({ type: 'text_delta', delta: 'I’ll check the dependencies.' });
  expect(inlineActivity()?.textContent).toBe(translate('zh-CN', 'activity.processing'));
  expect(container.textContent).toContain('I’ll check the dependencies.');

  await emit({
    type: 'tool_call_started', call_id: 'call_1', tool_name: 'web_fetch',
    args_summary: 'Example documentation', is_mutating: false,
  });
  expect(inlineActivity()?.textContent).toBe(translate('zh-CN', 'activity.web'));
  expect(inlineActivity()?.querySelector('[data-moving]')).not.toBeNull();

  await emit({
    type: 'approval_required', approval_id: 'apr_1', category: 'network_egress',
    title: 'Fetch documentation', detail: 'Read the external documentation',
    command_or_origin: 'example.test',
  });
  expect(inlineActivity()?.textContent).toBe(translate('zh-CN', 'teamBotQueue.waitingApproval'));
  expect(inlineActivity()?.querySelector('[data-moving]')).toBeNull();
  await emit({ type: 'approval_resolved', approval_id: 'apr_1', decision: { kind: 'approve_once' } });
  expect(inlineActivity()?.querySelector('[data-moving]')).not.toBeNull();

  await emit({
    type: 'turn_completed', turn_id: turnId, status: 'completed',
    usage: { prompt_tokens: 0, completion_tokens: 0, cached_tokens: 0, estimated_context_pct: 0 },
  });
  expect(inlineActivity()).toBeNull();
  expect(container.querySelector('.sand-team-bot-activity-text[data-moving]')).toBeNull();
});

it.each([
  ['en-US', 'interrupted'],
  ['ja-JP', 'failed'],
] as const)('clears the translated %s activity after a turn is %s', async (locale, status) => {
  setActiveLocale(locale);
  const { emit, turnId } = await mountRunningTeamBot();
  expect(inlineActivity()?.textContent).toBe(translate(locale, 'activity.thinking'));
  await emit({ type: 'text_delta', delta: 'I’ll check the dependencies.' });
  expect(inlineActivity()?.textContent).toBe(translate(locale, 'activity.processing'));
  await emit({
    type: 'turn_completed', turn_id: turnId, status,
    usage: { prompt_tokens: 0, completion_tokens: 0, cached_tokens: 0, estimated_context_pct: 0 },
  });
  expect(inlineActivity()).toBeNull();
  expect(container.querySelector('.sand-team-bot-activity-text[data-moving]')).toBeNull();
});

it('saves a server directory and keeps Team Bot submissions on the queued UserTurn path', async () => {
  const directory = '/srv/projects/repo-alpha';
  vi.spyOn(runtime, 'listServerWorkspaces').mockResolvedValue([
    { path: directory, name: 'repo-alpha', kind: 'git_repo', is_git_repo: true },
  ]);
  const auth = runtime.appStore.get().authSession!;
  runtime.appStore.update((state) => ({
    ...state,
    authSession: { ...auth, principal: { ...bob, system_role: 'team_bot_admin' } },
  }));
  const update = vi.spyOn(runtime, 'updateAgent').mockResolvedValue(team);
  await act(async () =>
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <OverviewTab agent={{ ...team, viewer_can_manage: true }} />
      </AppRuntimeProvider>,
    ),
  );
  const path = [...container.querySelectorAll('select')].find((select) =>
    [...select.options].some((option) => option.value === directory),
  )!;
  expect(path).toBeDefined();
  await act(async () => {
    path.value = directory;
    path.dispatchEvent(new Event('change', { bubbles: true }));
  });
  await act(async () =>
    container
      .querySelector('form')
      ?.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true })),
  );
  expect(update).toHaveBeenCalledWith(
    team.id,
    expect.objectContaining({ default_workspace_cwd: directory }),
  );
  expect(
    shouldSendAsSteer({
      isGroupChat: false,
      isTeamBot: true,
      hasNewAttachments: false,
      turnActive: true,
    }),
  ).toBe(false);
});

it('keeps a scoped duplicate reply separate from the real active transcript and replays queued prompts', () => {
  const envelope = { session_id: 'sess_bob', timestamp_ms: 1 };
  const active = reduceSessionEvent(createEmptyTranscriptState('sess_bob'), {
    ...envelope,
    seq: 1,
    msg: { type: 'turn_started', turn_id: 'turn_live', mode: 'execute', user_prompt: 'Live task' },
  });
  const pending = reduceSessionEvent(active, {
    ...envelope,
    seq: 2,
    msg: {
      type: 'turn_queued',
      queue_id: bobTask.queue_id,
      position: 1,
      user_prompt: 'Another task',
      active_caller_name: bob.display_name,
      active_prompt_summary: 'Live task',
    },
  });
  expect(pending.items.at(-1)).toMatchObject({
    kind: 'user',
    prompt: 'Another task',
    queue: { position: 1 },
  });
  const duplicate = reduceSessionEvent(pending, {
    ...envelope,
    seq: 3,
    turn_id: 'dup_live',
    msg: {
      type: 'turn_started',
      turn_id: 'dup_live',
      mode: 'execute',
      user_prompt: 'Same task',
      duplicate_task: {
        caller_name: bob.display_name,
        position: 0,
        prompt_summary: 'Live task',
        status: 'running',
        subscribed: false,
      },
    },
  });
  const withText = reduceSessionEvent(duplicate, {
    ...envelope,
    seq: 4,
    turn_id: 'dup_live',
    msg: { type: 'text_delta', delta: 'Duplicate reply' },
  });
  const closed = reduceSessionEvent(withText, {
    ...envelope,
    seq: 5,
    turn_id: 'dup_live',
    msg: {
      type: 'turn_completed',
      turn_id: 'dup_live',
      status: 'completed',
      usage: { prompt_tokens: 0, completion_tokens: 0, cached_tokens: 0, estimated_context_pct: 0 },
    },
  });
  expect(closed.activeTurnId).toBe('turn_live');
  expect(closed.turnActive).toBe(true);
  expect(closed.items.at(-1)).toMatchObject({
    kind: 'assistant-turn',
    text: 'Duplicate reply',
    status: 'completed',
  });
});
