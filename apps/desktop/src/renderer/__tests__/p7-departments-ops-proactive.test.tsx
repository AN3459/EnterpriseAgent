// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';
import type {
  AdminOpsOverview,
  AgentProfile,
  DepartmentView,
  Event,
  PrincipalRecord,
  SessionMeta,
  SkillRecord,
} from '../../shared/ea-types.js';
import { AppRuntime, AppRuntimeProvider, resolveTeamEntry } from '../app-runtime/index.js';
import { setActiveLocale } from '../i18n/index.js';
import { AdminConsolePanel } from '../views/modals/admin-console-panel.js';
import { SidebarPane } from '../views/sidebar-pane.js';
import { SkillsTab } from '../views/tabs/skills-tab.js';
import { TranscriptStage } from '../views/transcript-stage.js';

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

const adminCaps = {
  can_configure_system: true,
  can_manage_team_bots: true,
  can_manage_skills: true,
  managed_team_bot_ids: [],
};

function sampleTeamBot(id: string, name: string, handle: string): AgentProfile {
  return {
    id,
    kind: 'team_bot',
    name,
    handle,
    description: `${name} bot`,
    instructions: 'Follow SOP.',
    avatar_shape: 'circle',
    avatar_color: '#2563a6',
    owner_id: 'usr_alice',
    owner_display_name: 'Alice Admin',
    managers: ['usr_alice'],
    published: true,
    visibility: 'organization',
    default_mode: 'execute',
    default_security: 'auto_safe',
    isolate_worktree: false,
    skill_names: ['governed-deploy'],
    mcp_server_ids: [],
    allow_collaborator_routines: true,
    approver_ids: [],
    suggested_prompts: [],
    created_at_ms: 1,
    updated_at_ms: 1,
  };
}

it('renders Admin Console Departments and Operations tabs and submits department actions', async () => {
  setActiveLocale('en-US');
  const dept: DepartmentView = {
    id: 'dept_eng',
    name: 'Engineering',
    owner_principal_id: 'usr_bob',
    leader_agent_id: 'agt_leader',
    status: 'draft',
    revision: 1,
    can_manage: true,
    members: [{ principal_id: 'usr_bob', role: 'admin', status: 'active', is_primary: true }],
    bots: [{ agent_id: 'agt_leader', job_code: 'lead', status: 'active', is_leader: true }],
  };
  const ops: AdminOpsOverview = {
    generated_at_ms: 1000,
    inference_pool: { running: 2, pending: 1, max_in_flight: 8, max_pending: 32, background_wait_ms: 0 },
    queue_summary: {
      queued_runs: 1,
      running_runs: 2,
      waiting_approval_runs: 1,
      waiting_child_runs: 0,
      max_queue_age_ms: 500,
      pending_approvals: 1,
      recent_failures_24h: 0,
    },
    departments: [
      {
        department_id: 'dept_eng',
        department_name: 'Engineering',
        status: 'active',
        total_runs: 10,
        completed_runs: 9,
        failed_runs: 1,
        active_runs: 2,
        success_rate_pct: 90,
      },
    ],
    storage: { db_bytes: 4096, latest_backup_at_ms: 999, backup_status: 'healthy' },
  };
  const patchDepartment = vi.fn(async () => ({ ...dept, status: 'active' as const, revision: 2 }));
  const bindDepartmentBot = vi.fn(async () => ({ ...dept, revision: 2 }));
  const alice = samplePrincipal('usr_alice', 'system_admin');
  const bob = samplePrincipal('usr_bob', 'member');
  const leaderBot = sampleTeamBot('agt_leader', 'Eng Leader', 'eng-leader');
  const workerBot = sampleTeamBot('agt_dev', 'Dev Bot', 'dev-bot');

  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('grokDesktop', {
    isSmokeTest: false,
    mainRpc: {
      getAdminSystemOverview: async () => ({
        users: [],
        virtual_employees: [leaderBot, workerBot],
        groups: [],
        personal_bots: [],
        stats: {
          total_users: 2,
          system_admin_count: 1,
          team_bot_admin_count: 0,
          bot_scoped_manager_count: 0,
          total_team_bots: 2,
          published_team_bots: 2,
          total_groups: 0,
          total_personal_bots: 0,
        },
        generated_at_ms: 1000,
      }),
      listDepartments: async () => [dept],
      getAdminOpsOverview: async () => ops,
      patchDepartment,
      bindDepartmentBot,
    },
  });

  const runtime = new AppRuntime();
  runtime.boot = async () => {};
  runtime.appStore.update((s) => ({
    ...s,
    authSession: {
      session_token: 'tok',
      principal: alice,
      capabilities: adminCaps,
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 9999,
      source: 'test',
    },
    principals: [alice, bob],
    agents: [leaderBot, workerBot],
    departments: [dept],
    adminOpsOverview: ops,
  }));

  const container = document.createElement('div');
  const view = createRoot(container);
  try {
    await act(async () => {
      view.render(
        <AppRuntimeProvider runtime={runtime}>
          <AdminConsolePanel />
        </AppRuntimeProvider>,
      );
    });

    const tabButtons = Array.from(container.querySelectorAll('.sand-segmented button'));
    const deptsBtn = tabButtons.find((b) => b.textContent === 'Departments') as HTMLButtonElement;
    expect(deptsBtn).toBeTruthy();

    await act(async () => {
      deptsBtn.click();
    });

    expect(container.querySelector('[data-testid="dept-card-dept_eng"]')).toBeTruthy();
    const activateBtn = container.querySelector('[data-testid="dept-activate-dept_eng"]') as HTMLButtonElement;
    expect(activateBtn.disabled).toBe(false);
    await act(async () => {
      activateBtn.click();
    });
    expect(patchDepartment).toHaveBeenCalledWith({
      departmentId: 'dept_eng',
      status: 'active',
      expected_revision: 1,
    });

    const opsBtn = tabButtons.find((b) => b.textContent === 'Operations') as HTMLButtonElement;
    await act(async () => {
      opsBtn.click();
    });
    expect(container.querySelector('[data-testid="admin-ops-panel"]')).toBeTruthy();
    expect(container.querySelector('[data-testid="ops-pool-card"]')?.textContent).toContain('2');
    expect(container.querySelector('[data-testid="ops-dept-dept_eng"]')?.textContent).toContain('Engineering');
  } finally {
    await act(async () => {
      view.unmount();
    });
  }
});

it('displays proactiveMeta action button, reply-to-resume banner, and passes inReplyToMessageId', async () => {
  setActiveLocale('en-US');
  const leaderBot = sampleTeamBot('agt_leader', 'Eng Leader', 'eng-leader');
  const alice = samplePrincipal('usr_alice', 'system_admin');
  const session: SessionMeta = {
    session_id: 'sess_dm_leader',
    title: 'Eng Leader',
    cwd: '/tmp/work',
    mode: 'execute',
    security: 'auto_safe',
    provider: { kind: 'mock', base_url: 'http://127.0.0.1:9800', model: 'mock-model', context_window: 32000, max_output_tokens: 4096 },
    created_at_ms: 1,
    updated_at_ms: 1,
    last_seq: 1,
    agent_id: 'agt_leader',
    agent_kind: 'team_bot',
    caller_id: 'usr_alice',
  };

  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('grokDesktop', { isSmokeTest: false, mainRpc: {} });

  const runtime = new AppRuntime();
  runtime.boot = async () => {};
  const sendSpy = vi.spyOn(runtime, 'sendOrCreateAndSend').mockResolvedValue(undefined);
  runtime.appStore.update((s) => ({
    ...s,
    authSession: {
      session_token: 'tok',
      principal: alice,
      capabilities: adminCaps,
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 9999,
      source: 'test',
    },
    agents: [leaderBot],
    sessions: [session],
    selectedAgentId: 'agt_leader',
    selectedSessionId: 'sess_dm_leader',
  }));

  const ev: Event = {
    session_id: 'sess_dm_leader',
    seq: 1,
    turn_id: 'turn_p1',
    timestamp_ms: 100,
    msg: {
      type: 'turn_started',
      turn_id: 'turn_p1',
      user_prompt: 'Please clarify release owner',
      mode: 'execute',
      initiator: 'proactive_routine',
      display_text: 'Release Clarification',
      proactive_meta: {
        message_id: 'pmsg_77',
        run_id: 'run_88',
        step_key: 'clarify_owner',
        reply_required: true,
        action_kind: 'clarify',
      },
    },
  };
  runtime.transcripts.applyEvent('sess_dm_leader', ev);

  const container = document.createElement('div');
  const view = createRoot(container);
  try {
    await act(async () => {
      view.render(
        <AppRuntimeProvider runtime={runtime}>
          <TranscriptStage />
        </AppRuntimeProvider>,
      );
    });

    const replyBtn = container.querySelector('[data-testid="proactive-reply-btn"]') as HTMLButtonElement;
    expect(replyBtn).toBeTruthy();
    expect(container.textContent).toContain('run_88');

    await act(async () => {
      replyBtn.click();
    });

    const banner = container.querySelector('[data-testid="proactive-reply-banner"]');
    expect(banner?.textContent).toContain('run_88');

    const ta = container.querySelector('textarea') as HTMLTextAreaElement;
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')?.set;
    await act(async () => {
      setter?.call(ta, 'Bob owns release');
      ta.dispatchEvent(new Event('input', { bubbles: true }));
    });
    const sendBtn = container.querySelector(
      'button[aria-label="Send message"], button[aria-label="Send additional content"]',
    ) as HTMLButtonElement;
    expect(sendBtn).toBeTruthy();
    await act(async () => {
      sendBtn.click();
    });

    expect(sendSpy).toHaveBeenCalledWith(
      'Bob owns release',
      expect.objectContaining({ inReplyToMessageId: 'pmsg_77' }),
    );
  } finally {
    await act(async () => {
      view.unmount();
    });
  }
});

it('renders Skill governance badges and Sidebar Leader badge + personal-off team fallback', async () => {
  setActiveLocale('en-US');
  const leaderBot = sampleTeamBot('agt_leader', 'Eng Leader', 'eng-leader');
  const alice = samplePrincipal('usr_alice', 'system_admin');
  const skills: SkillRecord[] = [
    {
      name: 'governed-deploy',
      title: 'Governed Deploy',
      description: 'Safe release checklist',
      scope: 'global',
      path: '/skills/governed-deploy/SKILL.md',
      instructions: 'Step 1',
      version: '2.1.0',
      allowed_job_codes: ['release', 'ops'],
      revoked: false,
    },
    {
      name: 'legacy-script',
      title: 'Legacy Script',
      description: 'Deprecated workflow',
      scope: 'global',
      path: '/skills/legacy-script/SKILL.md',
      instructions: 'Do not run',
      version: '1.0.0',
      revoked: true,
    },
  ];

  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('grokDesktop', { isSmokeTest: false, mainRpc: {} });

  const runtime = new AppRuntime();
  runtime.boot = async () => {};
  runtime.appStore.update((s) => ({
    ...s,
    authSession: {
      session_token: 'tok',
      principal: alice,
      capabilities: adminCaps,
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 9999,
      source: 'test',
      server: {
        protocol_version: 2,
        minimum_client_version: 1,
        negotiated_version: 2,
        capabilities: adminCaps,
        visible_departments: ['dept_eng'],
        default_entry: 'team',
        features: {
          mode: 'enterprise',
          personal_agent_enabled: false,
          personal_routines_enabled: false,
          personal_connectors_enabled: false,
          team_bot_enabled: true,
          group_chat_enabled: true,
          group_boro_enabled: true,
          cloud_fallback_enabled: false,
        },
        primary_leader_agent_id: 'agt_leader',
      },
    },
    agents: [leaderBot],
    skills,
    selectedAgentId: 'agt_leader',
  }));

  expect(resolveTeamEntry([leaderBot], [], 'usr_alice', 'agt_leader')).toBe('agt_leader');

  const container = document.createElement('div');
  const view = createRoot(container);
  try {
    await act(async () => {
      view.render(
        <AppRuntimeProvider runtime={runtime}>
          <div>
            <SidebarPane />
            <SkillsTab agent={leaderBot} />
          </div>
        </AppRuntimeProvider>,
      );
    });

    expect(container.querySelector('[data-testid="leader-badge-agt_leader"]')?.textContent).toBe('Leader');
    expect(container.querySelector('[data-testid="skill-version-governed-deploy"]')?.textContent).toBe('v2.1.0');
    expect(container.querySelector('[data-testid="skill-revoked-legacy-script"]')?.textContent).toBe('Revoked');
    expect(container.textContent).toContain('Jobs: release, ops');
    const revokedToggle = container.querySelector('input[aria-label="Enable Legacy Script for this Bot"]') as HTMLInputElement;
    expect(revokedToggle.disabled).toBe(true);
  } finally {
    await act(async () => {
      view.unmount();
    });
  }
});
