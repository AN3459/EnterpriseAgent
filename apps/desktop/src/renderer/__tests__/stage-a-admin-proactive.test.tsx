// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';
import type {
  AdminOpsOverview,
  DepartmentView,
  PrincipalRecord,
  ProactiveMessageRecord,
} from '../../shared/ea-types.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { NotificationCenter } from '../components/notification-center.js';
import { setActiveLocale } from '../i18n/index.js';
import { AdminConsolePanel } from '../views/modals/admin-console-panel.js';
import { CreateTeamBotModal } from '../views/modals/create-team-bot-modal.js';
import { SettingsModal } from '../views/modals/settings-modal.js';

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function samplePrincipal(id: string, role: PrincipalRecord['system_role'] = 'member'): PrincipalRecord {
  return {
    id,
    employee_id: id === 'usr_alice' ? 'E1001' : 'E1002',
    display_name: id === 'usr_alice' ? 'Alice Admin' : 'Bob Lead',
    email: `${id}@example.com`,
    department: 'Engineering',
    role_title: 'Engineer',
    system_role: role,
  };
}

const deptAdminCaps = {
  can_configure_system: false,
  can_manage_team_bots: false,
  can_manage_skills: false,
  managed_team_bot_ids: [],
};

const botCreatorCaps = {
  can_configure_system: true,
  can_manage_team_bots: true,
  can_manage_skills: true,
  managed_team_bot_ids: [],
};

it('lets a department admin open AdminConsolePanel from Settings and shows exact per-dept Ops metrics', async () => {
  setActiveLocale('en-US');
  const bob = samplePrincipal('usr_bob', 'member');
  const dept: DepartmentView = {
    id: 'dept_eng',
    name: 'Engineering',
    owner_principal_id: 'usr_bob',
    leader_agent_id: 'agt_leader',
    status: 'active',
    revision: 2,
    can_manage: true,
    members: [{ principal_id: 'usr_bob', role: 'admin', status: 'active', is_primary: true }],
    bots: [{ agent_id: 'agt_leader', job_code: 'dev', status: 'active', is_leader: true }],
  };
  const ops: AdminOpsOverview = {
    generated_at_ms: 1000,
    draining: false,
    inference_pool: { running: 1, pending: 0, max_in_flight: 4, max_pending: 16, background_wait_ms: 0 },
    queue_summary: {
      queued_runs: 9,
      running_runs: 8,
      waiting_approval_runs: 7,
      waiting_child_runs: 6,
      max_queue_age_ms: 100,
      pending_approvals: 7,
      recent_failures_24h: 2,
    },
    departments: [
      {
        department_id: 'dept_eng',
        department_name: 'Engineering',
        status: 'active',
        total_runs: 10,
        completed_runs: 9,
        failed_runs: 1,
        active_runs: 3,
        queued_runs: 2,
        running_runs: 1,
        waiting_approval_runs: 4,
        waiting_child_runs: 1,
        pending_approvals: 4,
        failed_runs_24h: 1,
        success_rate_pct: 90,
      },
    ],
    storage: { db_bytes: 0, latest_backup_at_ms: null, backup_status: 'restricted' },
  };
  const testConnector = vi.fn(async () => ({
    connector_id: 'conn_1',
    department_id: 'dept_eng',
    identity_id: 'id_1',
    mcp_server_id: 'dept_srv_gh',
    status: 'active',
    runtime_connected: true,
    active_revision: 1,
    ceiling_count: 1,
    ok: true,
  }));

  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('grokDesktop', {
    isSmokeTest: false,
    mainRpc: {
      getHostDaemonLogs: async () => [],
      listDepartments: async () => [dept],
      getAdminOpsOverview: async () => ops,
      listDepartmentIdentities: async () => [
        {
          identity_id: 'id_1',
          provider: 'github',
          external_ref: 'eng-bot',
          display_label: 'Eng GitHub',
          default_mailbox: true,
          status: 'active',
          revision: 1,
        },
      ],
      listDepartmentConnectors: async () => [
        {
          connector_id: 'conn_1',
          identity_id: 'id_1',
          mcp_server_id: 'dept_srv_gh',
          status: 'active',
          revision: 1,
          runtime_connected: true,
          ceilings: [{ action: 'issues_list', resource_scope: 'repo1', may_write: false }],
        },
      ],
      listConnectorGrants: async () => [],
      listDepartmentDelegations: async () => [],
      testDepartmentConnector: testConnector,
    },
  });

  const runtime = new AppRuntime();
  runtime.boot = async () => {};
  runtime.appStore.update((s) => ({
    ...s,
    authSession: {
      session_token: 'tok',
      principal: bob,
      capabilities: deptAdminCaps,
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 9999,
      source: 'test',
    },
    principals: [bob],
    departments: [dept],
    adminOpsOverview: ops,
  }));

  const container = document.createElement('div');
  const root = createRoot(container);
  try {
    await act(async () => {
      root.render(
        <AppRuntimeProvider runtime={runtime}>
          <SettingsModal initialSection="principals" />
        </AppRuntimeProvider>,
      );
    });
    expect(container.querySelector('[data-testid="admin-console-panel"]')).toBeTruthy();

    // Open governance drawer and test connector
    const govBtn = container.querySelector('[data-testid="dept-gov-toggle-dept_eng"]') as HTMLButtonElement;
    await act(async () => {
      govBtn.click();
    });
    const testBtn = container.querySelector('[data-testid="dept-test-conn-conn_1"]') as HTMLButtonElement;
    await act(async () => {
      testBtn.click();
    });
    expect(testConnector).toHaveBeenCalledWith({
      departmentId: 'dept_eng',
      connectorId: 'conn_1',
    });

    // Switch to Ops tab and assert per-dept counts (2 queued / 4 approval / 1 waiting child), NOT global counts (9/7/6)
    const opsTab = Array.from(container.querySelectorAll('.sand-segmented button')).find(
      (b) => b.textContent === 'Operations',
    ) as HTMLButtonElement;
    await act(async () => {
      opsTab.click();
    });
    const deptOpsText = container.querySelector('[data-testid="ops-dept-dept_eng"]')?.textContent ?? '';
    expect(deptOpsText).toContain('2 queued · 4 approval · 1 waiting child');
    expect(deptOpsText).toContain('4 pending approvals');
  } finally {
    act(() => root.unmount());
  }
});

it('submits department placement with null workspace in CreateTeamBotModal and triggers QA from NotificationCenter', async () => {
  setActiveLocale('en-US');
  const alice = samplePrincipal('usr_alice', 'system_admin');
  const dept: DepartmentView = {
    id: 'dept_eng',
    name: 'Engineering',
    owner_principal_id: 'usr_alice',
    leader_agent_id: 'agt_leader',
    status: 'active',
    revision: 3,
    can_manage: true,
    members: [{ principal_id: 'usr_alice', role: 'admin', status: 'active', is_primary: true }],
    bots: [],
  };
  const createGrokBotAgent = vi.fn(async (args) => ({
    id: 'agt_new',
    kind: 'team_bot',
    name: args.name,
    handle: args.handle,
    description: '',
    instructions: args.instructions,
    avatar_shape: 'circle',
    avatar_color: '#2563a6',
    owner_id: 'usr_alice',
    owner_display_name: 'Alice Admin',
    managers: ['usr_alice'],
    published: false,
    visibility: 'private',
    default_mode: 'execute',
    default_security: 'auto_safe',
    isolate_worktree: true,
    skill_names: [],
    mcp_server_ids: [],
    allow_collaborator_routines: true,
    approver_ids: [],
    suggested_prompts: [],
    created_at_ms: 1,
    updated_at_ms: 1,
  }));
  const respondProactiveMessage = vi.fn(async () => ({
    status: 'handled',
    message_id: 'pm_1',
    executed: true,
    item_results: [
      {
        item_key: 'item_a',
        project_id: 'proj_alpha',
        action: 'qa',
        qa_session_id: 'qa_sess_99',
        qa_run_id: 'run_99',
      },
    ],
  }));

  const pm: ProactiveMessageRecord = {
    message_id: 'pm_1',
    event_key: 'evt_1',
    department_id: 'dept_eng',
    speaker_agent_id: 'agt_leader',
    recipient_id: 'usr_alice',
    target_session_id: 'sess_1',
    expected_revision: 1,
    action_kind: 'proactive_action_required',
    reply_required: true,
    title: 'Dependency audit',
    body: 'Choose QA or defer.',
    delivery_state: 'delivered',
    reply_state: 'pending',
    created_at_ms: 1000,
    updated_at_ms: 1000,
    items: [
      {
        item_key: 'item_a',
        project_id: 'proj_alpha',
        expected_revision: 1,
        recipient_id: 'usr_alice',
        state: 'pending',
      },
    ],
  };

  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('grokDesktop', {
    isSmokeTest: false,
    mainRpc: {
      listBotTemplates: async () => [],
      listServerWorkspaces: async () => [{ path: '/tmp/repo', name: 'repo', kind: 'directory', is_git_repo: false }],
      listDepartments: async () => [dept],
      createGrokBotAgent,
      listProactiveMessages: async () => [pm],
      respondProactiveMessage,
    },
  });

  const runtime = new AppRuntime();
  runtime.boot = async () => {};
  runtime.selectAgent = async () => {};
  runtime.appStore.update((s) => ({
    ...s,
    authSession: {
      session_token: 'tok',
      principal: alice,
      capabilities: botCreatorCaps,
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 9999,
      source: 'test',
    },
    principals: [alice],
    departments: [dept],
    proactiveMessages: [pm],
    notificationCenterOpen: true,
  }));

  const container = document.createElement('div');
  const root = createRoot(container);
  try {
    await act(async () => {
      root.render(
        <AppRuntimeProvider runtime={runtime}>
          <CreateTeamBotModal />
          <NotificationCenter />
        </AppRuntimeProvider>,
      );
    });

    // Select department placement in CreateTeamBotModal
    const deptSelect = container.querySelector('[data-testid="create-bot-department-select"]') as HTMLSelectElement;
    await act(async () => {
      deptSelect.value = 'dept_eng';
      deptSelect.dispatchEvent(new Event('change', { bubbles: true }));
    });
    const nameInput = container.querySelector('input[required]') as HTMLInputElement;
    const soulTextarea = container.querySelector('textarea[required]') as HTMLTextAreaElement;
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
      setter.call(nameInput, 'QA Steward');
      nameInput.dispatchEvent(new Event('input', { bubbles: true }));
      nameInput.dispatchEvent(new Event('change', { bubbles: true }));
      const tSetter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!;
      tSetter.call(soulTextarea, 'Verify deliverables.');
      soulTextarea.dispatchEvent(new Event('input', { bubbles: true }));
      soulTextarea.dispatchEvent(new Event('change', { bubbles: true }));
    });
    const form = container.querySelector('#create-team-bot-form') ?? container.querySelector('form');
    await act(async () => {
      form?.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
    });
    expect(createGrokBotAgent).toHaveBeenCalledWith(
      expect.objectContaining({
        default_workspace_cwd: null,
        placement: {
          department_id: 'dept_eng',
          expected_revision: 3,
          job_code: 'general',
          workspace_policy: 'isolated',
        },
      }),
    );

    // Trigger multi-item QA action from NotificationCenter Follow-ups tab
    const proactiveTab = container.querySelector('[data-testid="notifications-proactive-tab"]') as HTMLButtonElement;
    await act(async () => {
      proactiveTab.click();
    });
    const qaBtn = container.querySelector('[data-testid="proactive-qa-pm_1-item_a"]') as HTMLButtonElement;
    await act(async () => {
      qaBtn.click();
    });
    expect(respondProactiveMessage).toHaveBeenCalledWith(
      expect.objectContaining({
        messageId: 'pm_1',
        item_actions: [{ item_key: 'item_a', action: 'qa', deferred_until_ms: null }],
      }),
    );
    expect(container.textContent).toContain('Started QA session qa_sess_99');
  } finally {
    act(() => root.unmount());
  }
});
