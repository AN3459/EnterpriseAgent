// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { AdminSystemOverview, AgentProfile, PrincipalRecord } from '../../shared/ea-types.js';
import { translate } from '../../shared/i18n/index.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { CardItem, FileStageModal } from '../components/index.js';
import { setActiveLocale } from '../i18n/index.js';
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

it('renders one set of notification preferences and one memory import form', async () => {
  await render(<SettingsModal initialSection="notifications" />);
  expect(container.querySelectorAll('input[type="checkbox"]')).toHaveLength(4);
  await act(async () => get<HTMLInputElement>('input[type="checkbox"]').click());
  expect(updateNotificationPreferences).toHaveBeenCalledTimes(1);

  await render(<SettingsModal key="memory" initialSection="memory" />);
  expect(container.querySelectorAll('textarea:not([readonly])')).toHaveLength(1);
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
  const dialog = get<HTMLDivElement>('[role="dialog"]', scrim);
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
