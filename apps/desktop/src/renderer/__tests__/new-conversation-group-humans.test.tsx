// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { AgentProfile, AuthSessionInfo, PrincipalRecord } from '../../shared/ea-types.js';
import { translate } from '../../shared/i18n/index.js';
import { AppRuntime, AppRuntimeProvider, resolveTeamEntry, resolvePrimaryBoroAgent } from '../app-runtime/index.js';
import { t } from '../i18n/index.js';
import { NewConversationStage } from '../views/new-conversation-stage.js';

const alice = {
  id: 'usr_alice',
  employee_id: 'E1001',
  display_name: 'Alice Chen',
  email: 'alice@example.com',
  role_title: 'Admin',
  department: 'Platform',
  system_role: 'system_admin',
} as PrincipalRecord;
const bob = {
  id: 'usr_bob',
  employee_id: 'E1003',
  display_name: 'Bob Wu',
  email: 'bob@example.com',
  role_title: 'Engineer',
  department: 'Platform',
  system_role: 'member',
} as PrincipalRecord;
const carol = {
  id: 'usr_carol',
  employee_id: 'E1002',
  display_name: 'Carol Lin',
  email: 'carol@example.com',
  role_title: 'Manager',
  department: 'SRE',
  system_role: 'team_bot_admin',
} as PrincipalRecord;

const boro = {
  id: 'agt_boro',
  kind: 'personal',
  name: 'Boro',
  handle: 'boro',
  description: 'Personal assistant',
  instructions: '',
  avatar_shape: 'boro',
  avatar_color: '#1884fc',
  owner_id: 'usr_alice',
  owner_display_name: 'Alice Chen',
  owner_department: 'Platform',
  managers: [],
  published: true,
  visibility: 'organization',
  access_grants: [],
  allow_member_add_bot: true,
  title: null,
  role: null,
  creator_context: null,
  template_id: null,
  setup_completed: true,
  setup_handled_by_server: true,
  memory_migration_receipt: null,
  default_mode: 'execute',
  default_security: 'auto_safe',
  isolate_worktree: false,
  service_account_label: null,
  skill_names: [],
  mcp_server_ids: [],
  mcp_inheritance: { mode: 'all' },
  allow_bot_collaboration: true,
  allow_collaborator_routines: false,
  approver_ids: [],
  suggested_prompts: [],
  is_group: false,
  member_agent_ids: [],
  primary_agent_id: null,
  human_member_ids: [],
  running_session_ids: [],
  awaiting_session_ids: [],
  active_group_room_ids: [],
  last_publish_receipt: null,
  created_at_ms: 1,
  updated_at_ms: 1,
} as AgentProfile;

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let runtime: AppRuntime;

function makeRuntime() {
  const windowMock = {
    grokDesktop: {
      mainRpc: {
        listServerWorkspaces: vi.fn(async () => []),
        listBotTemplates: vi.fn(async () => [
          {
            id: 'tpl_1',
            name: 'Sec Ops Template',
            description: 'Security operations starter',
            instructions: 'Help with security',
            suggested_prompts: [],
            skill_names: [],
            mcp_server_ids: [],
            routines: [],
            memories: [],
            trusted: true,
            tags: [],
          },
        ]),
        listEnterprisePrincipals: vi.fn(async () => [alice, bob, carol]),
        refreshRepoActiveClaims: vi.fn(async () => {}),
        pickAttachmentFiles: vi.fn(async () => []),
        readLocalFileForAttachment: vi.fn(async () => null),
      },
      isSmokeTest: false,
    },
  };
  Object.assign(globalThis.window as object, windowMock);
  const rt = new AppRuntime();
  rt.boot = async () => {};
  rt.appStore.update((prev) => ({
    ...prev,
    authSession: {
      session_token: 'test',
      principal: alice,
      capabilities: {
        can_configure_system: true,
        can_manage_team_bots: true,
        can_manage_skills: true,
        managed_team_bot_ids: [],
      },
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 2,
      source: 'test',
    } as AuthSessionInfo,
    activePrincipalId: 'usr_alice',
    principals: [alice, bob, carol],
    agents: [boro],
  }));
  vi.spyOn(rt, 'sendOrCreateAndSend').mockResolvedValue(undefined as never);
  return rt;
}

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  runtime = makeRuntime();
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
});

async function mount() {
  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <NewConversationStage />
      </AppRuntimeProvider>,
    );
  });
  await act(async () => {
    await Promise.resolve();
  });
}

async function click(testId: string) {
  const button = container.querySelector(`[data-testid="${testId}"]`);
  if (!button) throw new Error(`missing ${testId}`);
  await act(async () => {
    (button as HTMLButtonElement).click();
  });
}

it('renders human colleagues and creates a group with one human plus Boro', async () => {
  const createGroup = vi
    .spyOn(runtime, 'createGroup')
    .mockResolvedValue({ ...boro, id: 'group_1', kind: 'group' } as AgentProfile);
  await mount();
  expect(container.textContent).toContain('Bob Wu');
  expect(container.textContent).toContain('Carol Lin');
  const templatePicker = container.querySelector('details.sand-new-chat-templates');
  expect(templatePicker).toBeTruthy();
  expect(templatePicker?.hasAttribute('open')).toBe(false);
  await click('new-chat-human-usr_bob');
  await click('new-chat-bot-agt_boro');
  await click('new-chat-create-group');
  expect(createGroup).toHaveBeenCalled();
  const input = createGroup.mock.calls.at(-1)?.[0];
  expect(input).toBeTruthy();
  if (!input) return;
  expect(input.human_member_ids).toEqual(['usr_alice', 'usr_bob']);
  expect(input.member_agent_ids).toEqual(['agt_boro']);
  expect(input.visibility).toBe('organization');
});

it('auto-adds Boro when only human colleagues are selected', async () => {
  const createGroup = vi
    .spyOn(runtime, 'createGroup')
    .mockResolvedValue({ ...boro, id: 'group_2', kind: 'group' } as AgentProfile);
  await mount();
  await click('new-chat-human-usr_bob');
  expect(container.textContent).toContain('auto-added group assistant');
  expect(
    container.querySelector('.sand-new-group-lead-strip [aria-pressed="true"]')?.textContent,
  ).toBe('@boro');
  await click('new-chat-create-group');
  expect(createGroup).toHaveBeenCalled();
  const input = createGroup.mock.calls.at(-1)?.[0];
  expect(input).toBeTruthy();
  if (!input) return;
  expect(input.member_agent_ids).toEqual(['agt_boro']);
  expect(input.human_member_ids).toEqual(['usr_alice', 'usr_bob']);
});

it('sets the group name, lead and visibility using the labeled creation controls', async () => {
  const teamBot: AgentProfile = {
    ...boro,
    id: 'release-bot',
    kind: 'team_bot',
    name: 'Release Coordinator',
    handle: 'release',
  };
  runtime.appStore.update((state) => ({
    ...state,
    composingGroupMode: true,
    agents: [boro, teamBot],
  }));
  const createGroup = vi
    .spyOn(runtime, 'createGroup')
    .mockResolvedValue({ ...boro, id: 'group_3', kind: 'group' });
  await mount();
  expect(container.querySelector('.sand-new-chat-header-identity h1')).toBeTruthy();
  expect(
    container.querySelector('.sand-new-chat-to-input')?.closest('.sand-field-control'),
  ).toBeTruthy();
  await click('new-chat-bot-release-bot');

  const nameInput = Array.from(container.querySelectorAll<HTMLInputElement>('input')).find(
    (input) => input.labels?.[0]?.textContent === t('groupModal.name'),
  );
  const visibility = Array.from(container.querySelectorAll('select')).find(
    (select) => select.labels?.[0]?.textContent === t('newChat.visibility'),
  );
  const lead = Array.from(
    container.querySelectorAll<HTMLButtonElement>('.sand-lead-choice-pill'),
  ).find((button) => button.textContent === '@release');
  if (!nameInput || !visibility || !lead) throw new Error('Missing group settings controls');

  const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
  await act(async () => {
    setValue?.call(nameInput, 'Release review');
    nameInput.dispatchEvent(new Event('input', { bubbles: true }));
    visibility.value = 'restricted';
    visibility.dispatchEvent(new Event('change', { bubbles: true }));
    lead.click();
  });
  expect(container.querySelector('h1')?.textContent).toBe('Release review');
  expect(lead.getAttribute('aria-pressed')).toBe('true');
  await click('new-chat-create-group');
  expect(createGroup).toHaveBeenCalledWith(
    expect.objectContaining({
      name: 'Release review',
      primary_agent_id: teamBot.id,
      visibility: 'restricted',
      member_agent_ids: [boro.id, teamBot.id],
    }),
  );
});

it('localizes the creation fields and interpolates the suggested group name', () => {
  for (const locale of ['zh-CN', 'en-US', 'ja-JP'] as const) {
    expect(translate(locale, 'newChat.groupNamePlaceholder', { name: 'Boro' })).toContain('Boro');
    expect(translate(locale, 'newChat.noMatchingBots')).not.toBe('newChat.noMatchingBots');
    expect(translate(locale, 'workspace.customPath')).not.toBe('workspace.customPath');
  }
});

it('only selects an accessible recent employee chat or the visible primary Leader', () => {
  const agents: AgentProfile[] = ['qa', 'lead'].map((id) => ({ ...boro, id, handle: id, kind: 'team_bot' }));
  const rows = [
    { session_id: 'other', agent_id: 'lead', caller_id: 'bob', updated_at_ms: 10, title: 'Other' },
    { session_id: 'old', agent_id: 'lead', caller_id: 'alice', updated_at_ms: 1, title: 'Old' },
    { session_id: 'new', agent_id: 'qa', caller_id: 'alice', updated_at_ms: 2, title: 'Recent' },
  ];
  expect(resolvePrimaryBoroAgent(agents)).toBeNull();
  expect(resolveTeamEntry(agents, rows, 'alice', 'lead')).toBe('qa');
  expect(resolveTeamEntry(agents, [], 'alice', 'lead')).toBe('lead');
  expect(resolveTeamEntry(agents, [], 'alice', 'removed')).toBeNull();
  expect(resolveTeamEntry([], rows, 'alice', 'lead')).toBeNull();
});
