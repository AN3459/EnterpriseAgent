// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type {
  AdminSystemOverview,
  AgentProfile,
  BotTemplateRecipe,
  PrincipalRecord,
  SystemRole,
} from '../../shared/ea-types.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { AppShell } from '../app-shell.js';
import { setActiveLocale } from '../i18n/index.js';
import { AdminConsolePanel } from '../views/modals/admin-console-panel.js';
import { CommandPaletteModal } from '../views/modals/command-palette-modal.js';
import { SettingsModal } from '../views/modals/settings-modal.js';
import { SidebarPane } from '../views/sidebar-pane.js';

const bob: PrincipalRecord = {
  id: 'usr_bob',
  employee_id: 'E1003',
  display_name: 'Bob Wu',
  email: 'bob@example.test',
  role_title: 'Engineer',
  department: 'Platform',
  location: 'Shanghai',
  system_role: 'member',
};
const team: AgentProfile = {
  id: 'agt_team_queue',
  kind: 'team_bot',
  name: 'Existing Team Bot',
  handle: 'existing-team-bot',
  description: '',
  instructions: '',
  avatar_shape: 'circle',
  avatar_color: '#287b70',
  owner_id: 'usr_alice',
  owner_display_name: 'Alice Chen',
  managers: [],
  published: true,
  default_mode: 'execute',
  default_security: 'auto_safe',
  isolate_worktree: false,
  skill_names: [],
  mcp_server_ids: [],
  allow_collaborator_routines: false,
  approver_ids: [],
  suggested_prompts: [],
  created_at_ms: 1,
  updated_at_ms: 1,
};
const template: BotTemplateRecipe = {
  id: 'secops_guardian',
  name: 'SecOps Guardian',
  description: 'Checks dependencies',
  title: 'Security Engineering Lead',
  role: 'secops',
  instructions: 'Review the release before approval.',
  suggested_prompts: ['Review release readiness'],
  skill_names: [],
  mcp_server_ids: [],
  routines: [],
  memories: [{ key: 'policy', content: 'Verify the lockfile.', tier: 'journal' }],
  trusted: true,
  tags: [],
};
const overview: AdminSystemOverview = {
  users: [
    {
      principal: bob,
      has_personal_boro: true,
      managed_bot_ids: [],
      managed_group_ids: [],
      joined_group_ids: [],
      approver_agent_ids: [],
    },
  ],
  virtual_employees: [team],
  groups: [],
  personal_bots: [],
  generated_at_ms: 1,
  stats: {
    total_users: 1,
    system_admin_count: 1,
    team_bot_admin_count: 0,
    bot_scoped_manager_count: 0,
    total_team_bots: 1,
    published_team_bots: 1,
    total_groups: 0,
    total_personal_bots: 1,
  },
};

const createGrokBotAgent = vi.fn(async () => ({
  ...team,
  id: 'agt_team_new',
  name: template.name,
}));
const changeMyPassword = vi.fn(async () => ({ ok: true, revoked_other_sessions: 2 }));
const bulkImportEnterprisePrincipals = vi.fn(async () => ({
  created_count: 1,
  updated_count: 0,
  skipped_count: 0,
  failures: [],
}));
const listBotTemplates = vi.fn(async () => [template]);
const pickAndParseEmployeeSheet = vi.fn(async () => ({
  ok: true,
  sheet: {
    filename: 'directory.csv',
    rows: [
      { row_number: 2, employee_id: 'E2001', display_name: '李明', department: '工程部' },
      { row_number: 3, employee_id: 'E2002', display_name: '' },
    ],
    failures: [{ row_number: 3, employee_id: 'E2002', reason: 'missing_display_name' }],
  },
}));
const getAdminSystemOverview = vi.fn(async () => overview);

let container: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
let runtime: AppRuntime;

function signInAs(role: SystemRole, source = 'local_sqlite', id = 'usr_bob') {
  runtime.appStore.update((state) => ({
    ...state,
    activePrincipalId: id,
    authSession: {
      session_token: 'fixture',
      principal: { ...bob, id, system_role: role },
      capabilities: {
        can_configure_system: role === 'system_admin',
        can_manage_team_bots: role !== 'member',
        can_manage_skills: role !== 'member',
        managed_team_bot_ids: [],
      },
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 2,
      source,
    },
  }));
}

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  Object.assign(window, {
    grokDesktop: {
      isSmokeTest: false,
      mainRpc: {
        createGrokBotAgent,
        changeMyPassword,
        bulkImportEnterprisePrincipals,
        listBotTemplates,
        pickAndParseEmployeeSheet,
        getAdminSystemOverview,
        listAgentTasks: async () => [],
        listAgentReviews: async () => [],
        getAgentWork: async () => ({ subagents: [], async_tasks: [] }),
        listAgentConnectors: async () => ({ can_configure: false, connectors: [] }),
        getBotSoulDoc: async () => null,
        getBotMemoryDoc: async () => null,
        getHostDaemonLogs: async () => [],
        testDaemonEndpoint: async () => ({ reachable: true, latencyMs: 2 }),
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
  vi.spyOn(runtime, 'refreshAgentInspectorData').mockResolvedValue();
  vi.spyOn(runtime, 'listServerWorkspaces').mockResolvedValue([
    { path: '/srv/repos/engineering', name: 'engineering', kind: 'directory', is_git_repo: false },
  ]);
  runtime.appStore.update((state) => ({
    ...state,
    authChecked: true,
    booting: false,
    agents: [team],
    principals: [bob],
  }));
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
  vi.clearAllMocks();
});

async function render(element: React.ReactNode) {
  await act(async () =>
    root.render(<AppRuntimeProvider runtime={runtime}>{element}</AppRuntimeProvider>),
  );
}

async function click(element: Element | null | undefined) {
  if (!(element instanceof HTMLElement)) throw new Error('Missing button');
  await act(async () => element.click());
}

function labelledButton(label: string, parent: ParentNode = document) {
  return [...parent.querySelectorAll('button')].find(
    (button) => button.textContent?.trim() === label,
  );
}

async function setInput(selector: string, value: string) {
  const element = document.querySelector<HTMLInputElement>(selector);
  if (!element) throw new Error(`Missing input ${selector}`);
  await act(async () => {
    Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value')!.set!.call(
      element,
      value,
    );
    element.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

it.each(['system_admin', 'team_bot_admin', 'member'] as const)(
  'shows creation entry points according to the signed-in role %s',
  async (role) => {
    signInAs(role);
    if (role === 'system_admin') runtime.appStore.update((state) => ({ ...state, agents: [] }));
    await render(
      <>
        <SidebarPane />
        <AdminConsolePanel />
        <CommandPaletteModal />
      </>,
    );
    if (role === 'system_admin') {
      expect(container.textContent).toContain('创建第一位虚拟员工');
      await click(labelledButton('虚拟员工总览', container));
    } else {
      expect(getAdminSystemOverview).not.toHaveBeenCalled();
      expect(container.querySelector('[data-testid="admin-add-user"]')).toBeNull();
    }
    for (const id of ['sidebar-create-team-bot', 'admin-create-team-bot']) {
      expect(Boolean(container.querySelector(`[data-testid="${id}"]`))).toBe(role !== 'member');
    }
    expect(
      container.querySelector('.sand-palette-list')?.textContent?.includes('新建虚拟员工') ?? false,
    ).toBe(role !== 'member');
  },
);

it('opens the creation modal, fills an editable template, and selects the newly created Team Bot', async () => {
  signInAs('team_bot_admin', 'local_sqlite', 'usr_carol');
  await render(<AppShell />);
  await click(container.querySelector('[data-testid="sidebar-create-team-bot"]'));
  await click(container.querySelector('[data-testid="team-bot-template-secops_guardian"]'));
  const form = container.querySelector<HTMLFormElement>('[data-testid="create-team-bot-form"]')!;
  expect((form.querySelector('textarea') as HTMLTextAreaElement).value).toBe(template.instructions);
  await act(async () =>
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true })),
  );
  expect(createGrokBotAgent).toHaveBeenCalledWith(
    expect.objectContaining({
      kind: 'team_bot',
      name: template.name,
      handle: 'secops-guardian',
      managers: ['usr_carol'],
      initial_directives: ['Verify the lockfile.'],
      suggested_prompts: ['Review release readiness'],
    }),
  );
  expect(runtime.appStore.get().selectedAgentId).toBe('agt_team_new');
  expect(runtime.appStore.get().modal).toBeNull();
  expect(runtime.sidebarStore.get().infoPaneOpen).toBe(true);
});

it('transliterates Chinese names and preserves an explicitly edited handle', async () => {
  signInAs('team_bot_admin');
  await render(<AppShell />);
  await click(container.querySelector('[data-testid="sidebar-create-team-bot"]'));
  await setInput('[data-testid="team-bot-create-name"]', '安全巡检 Bot');
  const handle = container.querySelector<HTMLInputElement>(
    '[data-testid="team-bot-create-handle"]',
  )!;
  expect(handle.value).toBe('an-quan-xun-jian-bot');
  await setInput('[data-testid="team-bot-create-handle"]', 'secops');
  await setInput('[data-testid="team-bot-create-name"]', '发布检查');
  expect(handle.value).toBe('secops');
});

it('previews valid and rejected rows, requires a password for new employees, and reports results', async () => {
  signInAs('system_admin');
  await render(<AdminConsolePanel />);
  await click(document.querySelector('[data-testid="admin-bulk-import-btn"]'));
  await click(document.querySelector('[data-testid="employee-import-pick"]'));
  const dialog = document.querySelector('[data-testid="employee-import-dialog"]')!;
  expect(dialog.textContent).toContain('共解析 2 行 · 有效 1 行 · 格式错误 1 行');
  expect(dialog.textContent).toContain('第 3 行 · 请填写姓名。');
  const submit = document.querySelector<HTMLButtonElement>(
    '[data-testid="admin-bulk-import-submit"]',
  )!;
  expect(submit.disabled).toBe(true);
  await setInput('[data-testid="employee-import-default-password"]', 'batch-pass');
  await click(submit);
  expect(bulkImportEnterprisePrincipals).toHaveBeenCalledWith({
    rows: [{ row_number: 2, employee_id: 'E2001', display_name: '李明', department: '工程部' }],
    on_conflict: 'skip',
    default_password: 'batch-pass',
  });
  expect(document.querySelector('[data-testid="employee-import-receipt"]')?.textContent).toContain(
    '新增 1 人 · 更新 0 人 · 跳过 0 人 · 失败 1 行',
  );
  expect(document.querySelector('[data-testid="employee-import-default-password"]')).toBeNull();
  expect(runtime.refreshAuthAndCatalog).toHaveBeenCalledTimes(1);
});

it('lets members change their password after checking confirmation and clears all fields', async () => {
  signInAs('member');
  await render(<SettingsModal initialSection="account" />);
  const form = container.querySelector<HTMLFormElement>(
    '[data-testid="account-change-password-form"]',
  )!;
  expect(form).toBeTruthy();
  await setInput('[data-testid="account-current-password"]', 'current-pass');
  await setInput('[data-testid="account-new-password"]', 'new-pass');
  await setInput('[data-testid="account-confirm-password"]', 'different-pass');
  expect(form.textContent).toContain('两次输入的新密码不一致');
  const submit = form.querySelector<HTMLButtonElement>('[data-testid="account-password-submit"]')!;
  expect(submit.disabled).toBe(true);
  expect(changeMyPassword).not.toHaveBeenCalled();
  await setInput('[data-testid="account-confirm-password"]', 'new-pass');
  await act(async () =>
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true })),
  );
  expect(changeMyPassword).toHaveBeenCalledWith({
    current_password: 'current-pass',
    new_password: 'new-pass',
  });
  expect(form.textContent).toContain('已自动下线其他设备上的 2 个登录会话');
  expect([...form.querySelectorAll('input')].every((input) => input.value === '')).toBe(true);
});

it('displays the external directory policy without a local password form', async () => {
  signInAs('member', 'external_directory');
  await render(<SettingsModal initialSection="account" />);
  expect(container.textContent).toContain('当前账号密码由企业外部统一认证目录管理');
  expect(container.querySelector('[data-testid="account-change-password-form"]')).toBeNull();
});

it('keeps employee login available while hiding the example credentials button even on a demo endpoint', async () => {
  runtime.appStore.update((state) => ({
    ...state,
    authSession: null,
    endpointSettings: {
      daemonUrl: 'http://127.0.0.1:9800',
      authToken: '',
      allowDemoAccounts: true,
    },
  }));
  await render(<AppShell />);
  expect(container.querySelector('#login-account')).toBeTruthy();
  expect(container.querySelector('#login-password')).toBeTruthy();
  expect(container.textContent).not.toContain('示例工号与密码');
  expect(container.querySelector('.boro-demo-chips')).toBeNull();
});
