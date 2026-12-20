// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { AdminSystemOverview, AgentProfile, BotMarkdownDocView, PrincipalRecord } from '../../shared/ea-types.js';
import { SUPPORTED_LOCALES, translate } from '../../shared/i18n/index.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { AppShell } from '../app-shell.js';
import { CardItem, FileStageModal, SoulMemoryDocModal } from '../components/index.js';
import { setActiveLocale } from '../i18n/index.js';
import { BotDetailsPane } from '../views/bot-details-pane.js';
import { BotConfigureDialog } from '../views/modals/bot-configure-dialog.js';
import { SettingsModal } from '../views/modals/settings-modal.js';
import { SidebarPane } from '../views/sidebar-pane.js';
import { AccessTab } from '../views/tabs/access-tab.js';

const alice = {
  id: 'usr_alice',
  display_name: 'Alice Chen',
  employee_id: 'E1001',
  email: 'alice@example.test',
  department: 'Platform',
  role_title: 'Administrator',
  location: 'Shanghai',
  system_role: 'system_admin',
} as PrincipalRecord;
const bob = {
  ...alice,
  id: 'bob',
  display_name: 'Bob Wu',
  employee_id: 'E1002',
  email: 'bob@example.test',
  department: 'Research',
  role_title: 'Engineer',
  system_role: 'member',
} as PrincipalRecord;
const principals = [alice, bob];
const overview: AdminSystemOverview = {
  users: principals.map((principal) => ({
    principal,
    managed_bot_ids: [],
    managed_group_ids: [],
    approver_agent_ids: [],
    joined_group_ids: [],
    has_personal_boro: true,
  })),
  stats: {
    total_users: 2,
    system_admin_count: 1,
    team_bot_admin_count: 0,
    bot_scoped_manager_count: 0,
    total_team_bots: 1,
    published_team_bots: 1,
    total_groups: 0,
    total_personal_bots: 2,
  },
  virtual_employees: [],
  groups: [],
  personal_bots: [],
  generated_at_ms: 1,
};
const team: AgentProfile = {
  id: 'team',
  kind: 'team_bot',
  name: 'Release Coordinator',
  handle: 'release-coordinator',
  description: '',
  instructions: '',
  avatar_shape: 'circle',
  avatar_color: '#407c68',
  owner_id: alice.id,
  owner_display_name: alice.display_name,
  managers: [],
  approver_ids: [],
  access_grants: [{ subject_kind: 'user', subject_id: bob.id, role: 'viewer' }],
  published: true,
  default_mode: 'execute',
  default_security: 'auto_safe',
  isolate_worktree: false,
  skill_names: [],
  mcp_server_ids: [],
  allow_collaborator_routines: false,
  suggested_prompts: [],
  created_at_ms: 1,
  updated_at_ms: 1,
};

const boro: AgentProfile = { ...team, id: 'boro', kind: 'personal', name: 'Boro', handle: 'boro' };
const group: AgentProfile = { ...team, id: 'group', kind: 'group', name: 'Group room' };
const memory: BotMarkdownDocView = {
  agent_id: boro.id,
  doc_kind: 'memory',
  filename: 'MEMORY.md',
  markdown: '# MEMORY.md',
  can_edit: true,
  memory_version: 1,
  entry_count: 0,
  preview_excerpt: '',
  subtitle: '',
  governance_hint: '',
  updated_at_ms: 1,
};
const getBotMemoryDoc = vi.fn(async () => memory);
const importedSkill = {
  name: 'weekly-release',
  title: 'Weekly Release',
  description: 'Review tags and changelogs.',
  instructions: '# Review\n\nCheck the tags.',
};
const previewSkillDocument = vi.fn(async (_input: { filename: string; content: string }) => importedSkill);
const importPersonalMemoryDoc = vi.fn(async () => ({
  doc: { ...memory, markdown: '# MEMORY.md\n\n- Uses Rust at work', memory_version: 2, entry_count: 1 },
  imported_fact_count: 1,
  skipped_credential_count: 0,
}));

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let runtime: AppRuntime;
const upsert = vi.fn(async () => bob);
const patchProfile = vi.fn(async () => alice);
const updateMyProfile = vi.fn(async ({ email }: { email: string }) => ({ ...bob, email }));
const updateNotificationPreferences = vi.fn(async () => ({
  minimizeToTray: true,
  desktopNotifications: true,
  notificationSound: false,
  doNotDisturb: false,
}));

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  Object.assign(window, {
    grokDesktop: {
      isSmokeTest: false,
      mainRpc: {
        getAdminSystemOverview: async () => overview,
        getHostDaemonLogs: async () => [],
        upsertEnterprisePrincipal: upsert,
        patchUserRoleAndProfile: patchProfile,
        updateMyProfile,
        getBotMemoryDoc,
        putBotMemoryDoc: vi.fn(),
        manageMemoryIsolation: vi.fn(),
        getBotSoulDoc: async () => ({ ...memory, doc_kind: 'soul', filename: 'SOUL.md' }),
        importPersonalMemoryDoc,
        listAgentConnectors: async () => ({ can_configure: true, connectors: [] }),
        listMcpPresets: async () => [],
        previewSkillDocument,
        checkMcpRuntimes: async () => [],
        listSentinelAudit: async () => [],
        listAgentTasks: async () => [],
        getAgentWork: async () => ({ subagents: [], async_tasks: [] }),
        listAgentReviews: async () => [],
      },
    },
  });
  setActiveLocale('zh-CN');
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
  runtime = new AppRuntime();
  runtime.boot = async () => {};
  vi.spyOn(runtime, 'refreshAuthAndCatalog').mockResolvedValue();
  runtime.updateNotificationPreferences = updateNotificationPreferences;
  runtime.appStore.update((state) => ({
    ...state,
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
    },
    activePrincipalId: alice.id,
    agents: [boro, team, group],
    principals,
  }));
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

async function render(element: React.ReactNode) {
  await act(async () =>
    root.render(<AppRuntimeProvider runtime={runtime}>{element}</AppRuntimeProvider>),
  );
}

function get<T extends Element>(selector: string, parent: ParentNode = container): T {
  const element = parent.querySelector<T>(selector);
  if (!element) throw new Error(`Missing ${selector}`);
  return element;
}

async function type(input: HTMLInputElement, value: string) {
  const valueSetter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
  await act(async () => {
    valueSetter?.call(input, value);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

it('renders a single organization console and keeps search and user creation in that console', async () => {
  await render(<SettingsModal initialSection="principals" />);
  const search = get<HTMLInputElement>('input[type="search"]');
  expect(search.closest('.sand-field-control')).not.toBeNull();
  expect(container.querySelectorAll('[data-testid="admin-user-card"]')).toHaveLength(2);
  await type(search, 'E1002');
  expect(container.querySelectorAll('[data-testid="admin-user-card"]')).toHaveLength(1);
  expect(container.textContent).toContain(bob.display_name);
  expect(container.querySelectorAll('form')).toHaveLength(0);

  await act(async () => get<HTMLButtonElement>('[data-testid="admin-add-user"]').click());
  const form = get<HTMLFormElement>('form');
  expect(form.querySelectorAll('select')).toHaveLength(1);
  expect(form.querySelector('input[type="password"]')).not.toBeNull();
  const fields = form.querySelectorAll<HTMLInputElement>('input');
  await type(fields[0], 'new-user');
  await type(fields[2], 'New user');
  await type(get('input[type="password"]', form), 'test-password');
  const role = get<HTMLSelectElement>('select', form);
  await act(async () => {
    role.value = 'team_bot_admin';
    role.dispatchEvent(new Event('change', { bubbles: true }));
  });
  await act(async () => get<HTMLButtonElement>('button[type="submit"]', form).click());
  expect(upsert).toHaveBeenCalledWith(
    expect.objectContaining({
      id: 'new-user',
      system_role: 'team_bot_admin',
      password: 'test-password',
    }),
  );
});

it('keeps notification preferences and admin lifecycle hooks without duplicate settings navigation', async () => {
  await render(<SettingsModal initialSection="notifications" />);
  const navigation = get('nav.sand-settings-nav');
  expect(navigation.textContent).not.toContain(translate('zh-CN', 'settings.sections.memory'));
  expect(navigation.textContent).not.toContain(translate('zh-CN', 'settings.sections.mcp'));
  expect(container.querySelectorAll('input[type="checkbox"]')).toHaveLength(4);
  await act(async () => get<HTMLInputElement>('input[type="checkbox"]').click());
  expect(updateNotificationPreferences).toHaveBeenCalledTimes(1);

  await render(<SettingsModal key="security" initialSection="security" />);
  const limit = get<HTMLSelectElement>('[data-testid="segment-limit"]');
  expect(limit.value).toBe('1');
  const controls = container.querySelectorAll<HTMLInputElement>('[data-testid="conversation-controls"] input');
  expect([...controls].map(c => c.checked)).toEqual([true, true, true]);
  await act(async () => controls[0]!.click());
  expect([...controls].map(c => c.checked)).toEqual([false, true, true]);
  await act(async () => controls[1]!.click());
  expect([...controls].map(c => c.checked)).toEqual([false, false, false]);
  expect(controls[2]!.disabled).toBe(true);
  await act(async () => controls[1]!.click());
  await act(async () => controls[2]!.click());
  expect([...controls].map(c => c.checked)).toEqual([false, true, false]);
  expect(limit.value).toBe('1');
  expect([...limit.options].map(o => o.value)).toEqual(['1','2','3','4']);
  expect(container.textContent).toContain(translate('zh-CN', 'settings.mcp.hooksTitle'));
  expect([...container.querySelectorAll('option')].map((option) => option.value)).toEqual(
    expect.arrayContaining(['PreToolUse', 'PostToolUse', 'SessionStart', 'Stop']),
  );
});

it('keeps only the core docs and distinct configuration entries in personal Boro', async () => {
  runtime.appStore.update((state) => ({ ...state, selectedAgentId: boro.id }));
  runtime.sidebarStore.update((state) => ({ ...state, infoPaneOpen: true }));
  await render(<BotDetailsPane />);
  expect(get('[data-testid="brain-card-soul"]').textContent).toContain('SOUL.md');
  expect(get('[data-testid="brain-card-memory"]').textContent).toContain('MEMORY.md');
  expect(container.textContent).not.toContain(translate('zh-CN', 'details.persona'));
  expect([...container.querySelectorAll('button')].map((button) => button.textContent)).not.toContain(
    translate('zh-CN', 'botConfig.tabs.memories'),
  );
  await act(async () => get<HTMLButtonElement>('[data-testid="brain-card-memory"]').click());
  expect(runtime.appStore.get().modal).toEqual({ kind: 'brain-doc', agentId: boro.id, docKind: 'memory' });

  await render(<BotConfigureDialog agentId={boro.id} />);
  expect([...container.querySelectorAll('[role="tab"]')].map((el) => el.textContent)).toEqual(
    (['connectors', 'automations', 'skills'] as const).map((key) => translate('zh-CN', `botConfig.tabs.${key}` as const)),
  );
  await render(<BotConfigureDialog key="group" agentId={group.id} initialTab="automations" />);
  expect([...container.querySelectorAll('[role="tab"]')].map((el) => el.textContent)).toEqual([
    translate('zh-CN', 'botConfig.tabs.automations'),
  ]);
});

it('keeps Team Bot runtime controls with a SOUL.md shortcut and moves shared MCP policy to connectors', async () => {
  await render(<BotConfigureDialog agentId={team.id} />);
  const text = container.textContent;
  expect(text).toContain(translate('zh-CN', 'botConfig.tabs.teamRuntime'));
  expect(text).toContain(translate('zh-CN', 'tabs.overview.defaultSecurity'));
  expect(text).not.toContain(translate('zh-CN', 'botConfig.tabs.sharedMemories'));
  expect(text).not.toContain(translate('zh-CN', 'tabs.overview.instructionsTeam'));
  expect(text).not.toContain(translate('zh-CN', 'tabs.overview.mcpInheritance'));
  const soulLink = [...container.querySelectorAll('button')].find(
    (button) => button.textContent === translate('zh-CN', 'tabs.overview.openSoul'),
  )!;
  await act(async () => soulLink.click());
  expect(runtime.appStore.get().modal).toEqual({ kind: 'brain-doc', agentId: team.id, docKind: 'soul' });

  runtime.appStore.update((state) => ({ ...state, mcpServers: [{
    server: { id: 'shared', name: 'Workspace Docs', enabled: true, created_at_ms: 1, spec: { transport: 'http', url: 'https://example.test', headers: {} } },
    connected: true,
    tools: [],
  }] }));
  const update = vi.spyOn(runtime, 'updateAgent').mockResolvedValue(team);
  await render(<BotConfigureDialog key="connectors" agentId={team.id} initialTab="connectors" />);
  const shared = get<HTMLInputElement>('section[aria-label="工作区自动发现的共享 MCP"] input[type="checkbox"]');
  expect(shared.checked).toBe(true);
  await act(async () => shared.click());
  expect(update).toHaveBeenCalledWith(team.id, { mcp_inheritance: { mode: 'except', servers: ['shared'] } });

  await act(async () => runtime.appStore.update((state) => ({
    ...state, authSession: { ...state.authSession!, principal: bob },
  })));
  expect(get<HTMLInputElement>('section[aria-label="工作区自动发现的共享 MCP"] input[type="checkbox"]').disabled)
    .toBe(true);
});

it.each(['system_admin', 'team_bot_admin', 'scoped_manager', 'member'] as const)(
  'shows shared Skill actions according to %s access and keeps workspace documents read-only',
  async (role) => {
    const principal: PrincipalRecord = {
      ...bob,
      system_role: role === 'scoped_manager' ? 'member' : role,
    };
    const agent = role === 'scoped_manager' ? { ...team, managers: [bob.id] } : team;
    runtime.appStore.update((state) => ({
      ...state,
      agents: [agent],
      authSession: { ...state.authSession!, principal },
      skills: [
        { ...importedSkill, scope: 'global', path: '/catalog/weekly-release/SKILL.md' },
        { ...importedSkill, name: 'workspace', title: 'Workspace Report', scope: 'workspace', path: '/workspace/SKILL.md' },
      ],
    }));
    await render(<BotConfigureDialog agentId={agent.id} initialTab="skills" />);
    expect(container.querySelectorAll('input[type="file"]')).toHaveLength(role === 'member' ? 0 : 1);
    expect(container.querySelectorAll('button[aria-label="删除 Weekly Release"]'))
      .toHaveLength(role === 'member' ? 0 : 1);
    expect(container.querySelector('button[aria-label="删除 Workspace Report"]')).toBeNull();
    expect(get<HTMLInputElement>('input[aria-label="为此 Bot 启用 Weekly Release"]').disabled)
      .toBe(role === 'member');
  },
);

it('previews a Skill file, saves the extracted fields, and requires confirmation to delete', async () => {
  const save = vi.spyOn(runtime, 'saveSkill').mockResolvedValue('saved');
  const remove = vi.spyOn(runtime, 'deleteSkill').mockResolvedValue();
  runtime.appStore.update((state) => ({
    ...state,
    skills: [{ ...importedSkill, scope: 'global', path: '/catalog/weekly-release/SKILL.md' }],
  }));
  await render(<BotConfigureDialog agentId={team.id} initialTab="skills" />);
  const file = get<HTMLInputElement>('input[type="file"]');
  const markdown = '---\nname: weekly-release\n---\n# Weekly Release';
  const upload = new File([markdown], 'SKILL.md', { type: 'text/markdown' });
  Object.defineProperty(file, 'files', { configurable: true, value: [upload] });
  await act(async () => file.dispatchEvent(new Event('change', { bubbles: true })));
  expect(previewSkillDocument).toHaveBeenCalledWith({ filename: 'SKILL.md', content: markdown });
  expect([...container.querySelectorAll<HTMLInputElement>('.sand-skills-form input:not([type="file"])')]
    .map((input) => input.value)).toEqual([importedSkill.title, importedSkill.name, importedSkill.description, '', '', '']);
  expect(get<HTMLTextAreaElement>('.sand-skills-form textarea').value).toBe(importedSkill.instructions);
  expect(save).not.toHaveBeenCalled();
  await act(async () => get<HTMLFormElement>('.sand-skills-form').dispatchEvent(
    new Event('submit', { bubbles: true, cancelable: true }),
  ));
  expect(save).toHaveBeenCalledWith(importedSkill);

  const startDelete = get<HTMLButtonElement>('button[aria-label="删除 Weekly Release"]');
  await act(async () => startDelete.click());
  expect(remove).not.toHaveBeenCalled();
  expect(get('.sand-skill-confirm p').textContent).toContain(importedSkill.title);
  await act(async () => get<HTMLButtonElement>('.sand-skill-confirm button[data-variant="danger"]').click());
  expect(remove).toHaveBeenCalledWith(importedSkill.name);

  for (const locale of SUPPORTED_LOCALES) {
    expect(translate(locale, 'tabs.skills.deleteConfirm', { name: 'Weekly Release' }))
      .toContain('Weekly Release');
    expect(translate(locale, 'tabs.skills.enable', { name: 'Weekly Release' }))
      .toContain('Weekly Release');
    expect(translate(locale, 'tabs.skills.upload')).not.toBe('tabs.skills.upload');
  }
});

it.each([['overview', 'soul'], ['memories', 'memory']] as const)(
  'redirects legacy %s links to %s even with the details pane closed',
  async (initialTab, docKind) => {
    runtime.sidebarStore.update((state) => ({ ...state, infoPaneOpen: false }));
    runtime.appStore.update((state) => ({
      ...state, authChecked: true, booting: false,
      modal: { kind: 'bot-config', agentId: boro.id, initialTab },
    }));
    await render(<AppShell />);
    expect(runtime.appStore.get().modal).toEqual({ kind: 'brain-doc', agentId: boro.id, docKind });
    expect(get('[data-testid="brain-doc-modal"]').textContent).toContain(docKind.toUpperCase() + '.md');
  },
);

it('refreshes the open memory document without overwriting an edited preference', async () => {
  const save = vi.mocked(runtime.mainRpc.putBotMemoryDoc).mockRejectedValue(new Error('HTTP 409: memory_version_conflict'));
  const updated = { ...memory, memory_version: 3, markdown: '## Personal Preferences\n- [work_end] 19:00' };
  getBotMemoryDoc.mockResolvedValueOnce(updated);
  await render(<SoulMemoryDocModal agent={boro} kind="memory" initialDoc={memory} onClose={() => {}} />);
  const refresh = () => window.dispatchEvent(new CustomEvent('ea:brain-docs-changed', {
    detail: { agentId: boro.id, families: ['memoryDoc'] },
  }));
  await act(async () => { refresh(); });
  expect(get('[data-testid="brain-doc-preview"]').textContent).toContain('19:00');
  const click = (key: 'brainEdit' | 'brainSave') =>
    [...container.querySelectorAll('button')].find(b => b.textContent === translate('zh-CN', `brainDocs.${key}`))!.click();
  await act(async () => click('brainEdit'));
  const editor = get<HTMLTextAreaElement>('[data-testid="brain-doc-editor"]');
  const draft = updated.markdown.replace('19:00', '20:00');
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set?.call(editor, draft);
    editor.dispatchEvent(new Event('input', { bubbles: true }));
  });
  await act(async () => { refresh(); });
  await act(async () => click('brainSave'));
  expect(save).toHaveBeenCalledWith({ agentId: boro.id, expectedVersion: 3, markdown: draft });
  expect(editor.value).toBe(draft);
  expect(get('.sand-brain-error').textContent).toContain(translate('zh-CN', 'brainDocs.memoryConflict'));
});

it('imports memory within the personal document and refreshes the rendered version', async () => {
  await render(<SoulMemoryDocModal agent={boro} kind="memory" initialDoc={memory} onClose={() => {}} />);
  const openImport = [...container.querySelectorAll('button')].find(
    (button) => button.textContent === translate('zh-CN', 'brainDocs.brainImport'),
  )!;
  await act(async () => openImport.click());
  const textarea = get<HTMLTextAreaElement>('.sand-memory-inline-import textarea');
  await act(async () => {
    const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
    set?.call(textarea, 'Uses Rust at work');
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
  });
  await act(async () => get<HTMLButtonElement>('.sand-memory-inline-import button[type="submit"]').click());
  expect(importPersonalMemoryDoc).toHaveBeenCalledWith({ agentId: boro.id, exportedText: 'Uses Rust at work' });
  expect(get('[data-testid="brain-doc-preview"]').textContent).toContain('Uses Rust at work');
  expect(get('.sand-brain-memory-actions').textContent).toContain('v2');
});

it('refreshes the Team Bot memory document after Dream', async () => {
  const dream = vi.spyOn(runtime, 'dreamAgentMemory').mockImplementation(async () => {
    getBotMemoryDoc.mockResolvedValueOnce({ ...memory, agent_id: team.id, markdown: 'Regenerated summary', memory_version: 3 });
    return {} as Awaited<ReturnType<typeof runtime.dreamAgentMemory>>;
  });
  await render(<SoulMemoryDocModal agent={team} kind="memory" initialDoc={memory} onClose={() => {}} />);
  const runDream = [...container.querySelectorAll('button')].find(
    (button) => button.textContent === translate('zh-CN', 'brainDocs.brainDream'),
  )!;
  await act(async () => runDream.click());
  expect(dream).toHaveBeenCalledWith(team.id);
  expect(getBotMemoryDoc).toHaveBeenCalledWith({ agentId: team.id });
  expect(get('[data-testid="brain-doc-preview"]').textContent).toBe('Regenerated summary');
  expect(get('.sand-brain-memory-actions').textContent).toContain('v3');
});

it('uses the shared search for co-managers without filtering the approvers', async () => {
  await render(<AccessTab agent={team} />);
  const search = get<HTMLInputElement>('input[type="search"]');
  expect(search.closest('.sand-field-control')).not.toBeNull();
  await type(search, 'research');
  const managerCard = search.closest('.sand-card-items')!;
  expect(managerCard.textContent).toContain(bob.display_name);
  expect(managerCard.textContent).not.toContain(alice.display_name);
  expect(container.textContent).toContain(alice.display_name);
  await type(search, 'no matching employee');
  expect(managerCard.querySelector('input[type="checkbox"]')).toBeNull();
});

it('keeps card row links and trailing actions independently operable', async () => {
  const open = vi.fn();
  const remove = vi.fn();
  await render(
    <CardItem title="Member" onClick={open} trailing={<button onClick={remove}>Remove</button>} />,
  );
  const buttons = container.querySelectorAll('button');
  expect(buttons).toHaveLength(2);
  expect(container.querySelector('button button')).toBeNull();
  await act(async () => buttons[1].click());
  expect(remove).toHaveBeenCalledTimes(1);
  expect(open).not.toHaveBeenCalled();
  await act(async () => buttons[0].click());
  expect(open).toHaveBeenCalledTimes(1);
});

it('localizes the refresh action and grant field labels', () => {
  const locales = ['zh-CN', 'en-US', 'ja-JP'] as const;
  for (const key of ['adminConsole.adminRefresh', 'tabs.access.grantSubjectKind'] as const) {
    const labels = locales.map((locale) => translate(locale, key));
    expect(new Set(labels).size).toBe(3);
    expect(labels).not.toContain(key);
  }
});

it('keeps the notification bell in the footer of both sidebar layouts', async () => {
  await render(<SidebarPane />);
  for (const isCollapsed of [false, true]) {
    await act(async () => runtime.sidebarStore.update((state) => ({ ...state, isCollapsed })));
    const bell = get<HTMLButtonElement>('.sand-sidebar-footer .sand-notification-bell');
    expect(bell.closest('aside')?.dataset.collapsed).toBe(String(isCollapsed));
    await act(async () => bell.click());
    expect(runtime.appStore.get().notificationCenterOpen).toBe(true);
    await act(async () => bell.click());
    expect(runtime.appStore.get().notificationCenterOpen).toBe(false);
  }
});

it.each([
  { role: 'member', scopedManager: false, canConfigure: false },
  { role: 'member', scopedManager: true, canConfigure: true },
  { role: 'team_bot_admin', scopedManager: false, canConfigure: true },
  { role: 'system_admin', scopedManager: false, canConfigure: true },
] as const)('keeps Team Bot chat and configuration independent for $role ($scopedManager)', async ({
  role,
  scopedManager,
  canConfigure,
}) => {
  runtime.appStore.update((state) => ({
    ...state,
    authSession: { ...state.authSession!, principal: { ...bob, system_role: role } },
    activePrincipalId: bob.id,
    agents: [{ ...team, managers: scopedManager ? [bob.id] : [] }],
  }));
  const selectAgent = vi.spyOn(runtime, 'selectAgent').mockResolvedValue();
  await render(<SidebarPane />);

  const row = get('.sand-team-bot-row');
  const chat = get<HTMLButtonElement>(':scope > .sand-agent-item', row);
  const configure = row.querySelector<HTMLButtonElement>(':scope > .sand-team-bot-row__configure');
  expect(Boolean(configure)).toBe(canConfigure);
  expect(chat.textContent).toContain(team.name);
  await act(async () => chat.click());
  expect(selectAgent).toHaveBeenCalledExactlyOnceWith(team.id);
  expect(runtime.appStore.get().modal).toBeNull();

  if (configure) {
    expect(configure.getAttribute('aria-label')).toBe(
      translate('zh-CN', 'sidebar.configureBot', { name: team.name }),
    );
    await act(async () => configure.click());
    expect(runtime.appStore.get().modal).toEqual({
      kind: 'bot-config',
      agentId: team.id,
      initialTab: 'overview',
    });
    expect(selectAgent).toHaveBeenCalledOnce();
  }
});

it('uses the dialog surface for file previews and keeps the backdrop dismissible', async () => {
  const close = vi.fn();
  const attachment = {
    attachment_id: 'a1',
    session_id: 's1',
    filename: 'notes.md',
    mime_type: 'text/markdown',
    byte_size: 12,
    storage_path: 'notes.md',
    kind: 'text',
    created_at_ms: 1,
  };
  await render(
    <FileStageModal
      attachment={attachment}
      sessionId="s1"
      loadPreview={async () => ({
        attachment,
        kind: 'text',
        text_preview: 'Release notes',
        truncated: false,
      })}
      onDownload={() => {}}
      onClose={close}
    />,
  );
  const scrim = get<HTMLDivElement>('.sand-dialog-scrim');
  const dialog = get<HTMLDivElement>('.sand-file-stage', scrim);
  expect(dialog.textContent).toContain('Release notes');
  await act(async () => dialog.click());
  expect(close).not.toHaveBeenCalled();
  await act(async () => scrim.click());
  expect(close).toHaveBeenCalledTimes(1);
});

it('opens and saves the inline administrator profile editor for Alice', async () => {
  await render(<SettingsModal initialSection="principals" />);
  await act(async () => get<HTMLButtonElement>('[data-testid="admin-assign-usr_alice"]').click());
  await act(async () => get<HTMLButtonElement>('[data-testid="admin-profile-usr_alice"]').click());
  expect(container.querySelector('[data-testid="admin-assignment-panel"]')).toBeNull();
  expect(patchProfile).not.toHaveBeenCalled();
  const form = get<HTMLFormElement>('[data-testid="admin-profile-form"]');
  const field = get<HTMLInputElement>('input[type="email"]', form);
  expect(field.value).toBe(alice.email);
  await type(field, 'alice.real@company.com');
  await act(async () => get<HTMLButtonElement>('[data-testid="admin-profile-save"]').click());
  expect(patchProfile).toHaveBeenCalledWith({
    userId: 'usr_alice',
    display_name: alice.display_name,
    email: 'alice.real@company.com',
    department: alice.department,
    role_title: alice.role_title,
    location: alice.location,
  });
  expect(runtime.refreshAuthAndCatalog).toHaveBeenCalledOnce();
  expect(container.querySelector('[data-testid="admin-profile-form"]')).toBeNull();
  expect(container.textContent).toContain(translate('zh-CN', 'adminConsole.adminProfileSaved'));
});

it.each([
  ['zh-CN', '取消'],
  ['en-US', 'Cancel'],
  ['ja-JP', 'キャンセル'],
] as const)('uses the localized assignment cancel label in %s', async (locale, label) => {
  setActiveLocale(locale);
  await render(<SettingsModal initialSection="principals" />);
  await act(async () => get<HTMLButtonElement>('[data-testid="admin-assign-usr_alice"]').click());
  const cancel = get<HTMLButtonElement>(
    '[data-testid="admin-assignment-panel"] .sand-admin-assignment-footer button',
  );
  expect(cancel.textContent).toBe(label);
  await act(async () => cancel.click());
  expect(container.querySelector('[data-testid="admin-assignment-panel"]')).toBeNull();
});

it('lets a member replace a demo email and explains a conflicting address', async () => {
  const principal = { ...bob, email: 'bob@enterprise.local' };
  runtime.appStore.update((state) => ({
    ...state,
    authSession: { ...state.authSession!, principal },
  }));
  vi.mocked(runtime.refreshAuthAndCatalog).mockImplementation(async () => {
    runtime.appStore.update((state) => ({
      ...state,
      authSession: {
        ...state.authSession!,
        principal: { ...principal, email: 'bob.wu@company.com' },
      },
    }));
  });
  updateMyProfile.mockRejectedValueOnce(
    new Error('HTTP 409: Email is already bound to another employee'),
  );
  await render(<SettingsModal initialSection="account" />);
  expect(container.textContent).toContain(translate('zh-CN', 'settings.account.outlookEmailHint'));
  const email = get<HTMLInputElement>('[data-testid="account-email-input"]');
  const save = get<HTMLButtonElement>('[data-testid="account-email-save"]');
  await type(email, 'alice@example.test');
  await act(async () => save.click());
  expect(get('[role="alert"]').textContent).toBe(translate('zh-CN', 'profileEdit.emailConflict'));
  expect(runtime.refreshAuthAndCatalog).not.toHaveBeenCalled();

  await type(email, 'bob.wu@company.com');
  await act(async () => save.click());
  expect(updateMyProfile).toHaveBeenLastCalledWith({ email: 'bob.wu@company.com' });
  expect(runtime.refreshAuthAndCatalog).toHaveBeenCalledOnce();
  expect(email.value).toBe('bob.wu@company.com');
  expect(container.querySelector('.sand-profile-hint')).toBeNull();
});

it('requires a server preset, uses its model limits and clears keys across endpoints', async () => {
  await render(<SettingsModal />);
  const button = () => Array.from(container.querySelectorAll('button')).find(
    (b) => b.textContent === 'Mac Studio',
  )!;
  expect(button().disabled).toBe(true);
  const preset = {
    kind: 'open_ai_compat' as const, base_url: 'http://studio.test/v1',
    model: 'approved-model', context_window: 49152, max_output_tokens: 3072,
  };
  await act(async () => runtime.appStore.update((state) => ({
    ...state,
    daemonConfig: {
      provider: preset, security: 'auto_safe', allowed_egress_hosts: [],
      allow_private_egress_ips: false,
      inference: {
        mac_studio_preset: preset, max_in_flight: 1, max_heavy_tasks_per_user: 1,
        max_subagents_per_task: 1, interactive_context_tokens: 8192, task_context_tokens: 16384,
        interactive_output_tokens: 512, task_output_tokens: 1024, max_pending: 64,
        background_idle_only: true,
      },
    },
  })));
  expect(get<HTMLInputElement>('[data-testid="task-output"]').value).toBe('1024');
  expect(get<HTMLInputElement>('[data-testid="task-window"]').value).toBe('16384');
  const key = get<HTMLInputElement>('input[type="password"]');
  await type(key, 'test-key');
  await act(async () => button().click());
  expect(key.value).toBe('');
  expect(Array.from(container.querySelectorAll('input'), (el) => el.value)).toEqual(
    expect.arrayContaining(['approved-model', '49152', '3072', preset.base_url]),
  );
});

it('renders missing usage separately from known tokens in each locale', async () => {
  const { SettledMessageCard } = await import('../components/settled-message-card.js');
  for (const locale of SUPPORTED_LOCALES) {
    setActiveLocale(locale);
    await render(<SettledMessageCard status="completed" toolCount={1} diffCount={0}
      usage={{ prompt_tokens: 340, cached_tokens: 110, completion_tokens: 60,
        estimated_context_pct: 2, missing_usage_calls: 3 }} />);
    const text = translate(locale, 'usage.incomplete', { input: '340', output: '60', count: 3 });
    expect(text).toContain('340');
    expect(text).toContain('60');
    expect(text).toContain('3');
    expect(container.textContent).toContain(text);
    for (const key of ['settings.models.studioUnavailable', 'settings.models.apiKeyHint', 'dialogs.upgradeClient'] as const) {
      expect(translate(locale, key)).not.toBe(key);
    }
  }
});

it('previews scoped candidates and sends only the selected revision for isolation and restore', async () => {
  const call = vi.mocked(runtime.mainRpc.manageMemoryIsolation);
  const entry = { id:'mem_example', isolated:false, reason:'legacy_flush' as const, updated_at_ms:1, revision:'v1' };
  call.mockResolvedValueOnce([entry]).mockResolvedValueOnce([{...entry,isolated:true}]).mockResolvedValueOnce([entry]);
  await render(<SoulMemoryDocModal agent={team} kind="memory" initialDoc={memory} onClose={()=>{}} />);
  expect(call).not.toHaveBeenCalled();
  await act(async()=>get<HTMLButtonElement>('[data-testid="memory-review"] button').click());
  expect(call).toHaveBeenCalledWith({agentId:team.id,action:'preview'});
  for (const action of ['isolate','restore']) {
    await act(async()=>get<HTMLButtonElement>('.sand-review-row button').click());
    expect(call).toHaveBeenLastCalledWith({agentId:team.id,action,id:entry.id,revision:entry.revision});
  }
  expect(container.textContent).not.toContain(entry.id);
  await render(<SoulMemoryDocModal key="readonly" agent={team} kind="memory" initialDoc={{...memory,can_edit:false}} onClose={()=>{}} />);
  expect(container.querySelector('[data-testid="memory-review"]')).toBeNull();
});

it('localizes budget, review, and operations details without leaving placeholder variables', () => {
  for (const locale of SUPPORTED_LOCALES) {
    for (const [key,args] of [
      ['settings.models.taskBudget',{input:'24576',output:'8192'}],
      ['chat.usageWindow',{window:'32768',input:'1023',output:'4096'}],
      ['chat.usageTitle',{pct:'43'}],
      ['chat.continuing',{n:'3'}],
      ['chat.usageTask',{n:'2',cap:'4',calls:'71',generated:'80001',summary:'351',unknown:'123'}],
      ['settings.security.segmentLimit',{n:'2',calls:'128',tokens:'131072'}],
      ['adminConsole.reliability',{continued:'14',paused:'23',pending:'39'}],
    ] as const) {
      const line=translate(locale,key,args);
      expect(line).not.toMatch(/[{}]/);
      for (const value of Object.values(args)) expect(line).toContain(value);
    }
    for(const key of ['chat.organizing','chat.checkResult','chat.limitReached','chat.interruptedWork',
      'chat.outputTruncated','chat.toolTruncated','chat.streamLost','chat.noProgress','chat.emptyResponse',
      'chat.windowLimit','chat.stepLimit','chat.stillRunning','chat.nearLimit','chat.callLimit','chat.timeLimit','chat.generationLimit','settings.models.invalidBudget',
      'settings.models.taskContext','settings.models.taskOutput',
      'chat.memoryNotSaved','chat.storageFailed','brainDocs.review','brainDocs.reviewHint','brainDocs.restore',
      'brainDocs.isolate','brainDocs.scan','brainDocs.reviewError','brainDocs.noCandidates','brainDocs.legacy',
      'brainDocs.summaryCandidate','adminConsole.segmentCount','settings.security.segments',
      'settings.security.automaticCompaction','settings.security.conversationWrites','settings.security.automaticPersonalMemory'] as const) {
      expect(translate(locale,key)).not.toBe(key);
    }
  }
});

it('previews both scheduler and model caps, rejects an empty input window, and saves the task limits', async () => {
  const save = vi.fn();
  Object.assign(runtime.mainRpc, { updateDaemonConfig: save });
  vi.spyOn(runtime, 'saveDaemonEndpoint').mockResolvedValue({daemonUrl:'local',authToken:'',serverChanged:false});
  vi.spyOn(runtime, 'refreshGlobalIntegrations').mockResolvedValue(undefined);
  await render(<SettingsModal />);
  const hint = get('[data-testid="task-budget"]');
  const apply = Array.from(container.querySelectorAll('button')).find(
    b => b.textContent === translate('zh-CN', 'settings.models.apply'),
  )!;
  expect(hint.textContent).toContain('28,672');
  const output = get<HTMLInputElement>('[data-testid="task-output"]');
  await type(output, '32768');
  expect(apply.disabled).toBe(true);
  expect(hint.textContent).toBe(translate('zh-CN','settings.models.invalidBudget'));
  await type(output, '16384');
  expect(hint.textContent).toContain('8,192');
  expect(hint.textContent).toContain('24,576');
  await type(output, '8192');
  await type(get<HTMLInputElement>('[data-testid="task-window"]'), '65536');
  expect(hint.textContent).toContain('57,344');
  await act(async () => apply.click());
  expect(save.mock.calls[0][0].inference).toMatchObject({task_output_tokens:8192, task_context_tokens:65536,automatic_personal_memory:true});
});
