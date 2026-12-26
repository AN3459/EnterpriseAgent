// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';
import type {
  AdminOpsOverview,
  AgentProfile,
  DepartmentView,
  KnowledgeEntryView,
  MaintenanceItemRecord,
  PrincipalRecord,
  RoutineRecord,
  SessionMeta,
  WorkflowDefinitionRecord,
  WorkflowRunRecord,
} from '../../shared/ea-types.js';
import { createBotMethods } from '../../shared/desktop-contracts/bots.js';
import { createBotHandlers } from '../../main/ipc-handlers/bots.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { setActiveLocale } from '../i18n/index.js';
import { enUS } from '../../shared/i18n/locales/en-US.js';
import { zhCN } from '../../shared/i18n/locales/zh-CN.js';
import { jaJP } from '../../shared/i18n/locales/ja-JP.js';
import { BotDetailsPane } from '../views/bot-details-pane.js';
import { AdminConsolePanel } from '../views/modals/admin-console-panel.js';
import { AutomationsTab } from '../views/tabs/automations-tab.js';

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.innerHTML = '';
});

const ALICE: PrincipalRecord = {
  id: 'usr_alice',
  employee_id: 'E001',
  display_name: 'Alice Admin',
  email: 'alice@corp.local',
  department: 'Engineering',
  role_title: 'Director',
  location: 'HQ',
  system_role: 'system_admin',
};

const BOB: PrincipalRecord = {
  id: 'usr_bob',
  employee_id: 'E002',
  display_name: 'Bob Engineer',
  email: 'bob@corp.local',
  department: 'Engineering',
  role_title: 'Developer',
  location: 'HQ',
};

const LEADER_BOT: AgentProfile = {
  id: 'agt_leader_f',
  kind: 'team_bot',
  name: 'Eng Leader',
  handle: 'eng_leader_f',
  title: 'Lead',
  role: 'Engineering Lead',
  description: 'Triages engineering work.',
  instructions: 'Dispatch specialists cleanly.',
  avatar_shape: 'circle',
  avatar_color: '#2563a6',
  owner_id: 'usr_alice',
  owner_display_name: 'Alice Admin',
  managers: ['usr_alice'],
  published: true,
  visibility: 'department',
  access_grants: [],
  allow_member_add_bot: true,
  member_agent_ids: [],
  primary_agent_id: null,
  human_member_ids: [],
  default_mode: 'execute',
  default_security: 'full_auto',
  isolate_worktree: false,
  default_workspace_cwd: null,
  skill_names: [],
  mcp_server_ids: [],
  mcp_inheritance: { mode: 'none' },
  allow_bot_collaboration: true,
  allow_collaborator_routines: true,
  approver_ids: [],
  suggested_prompts: [],
  created_at_ms: 1,
  updated_at_ms: 2,
};

const DEPT_ENG: DepartmentView = {
  id: 'dept_eng',
  name: 'Engineering',
  owner_principal_id: 'usr_alice',
  leader_agent_id: 'agt_leader_f',
  status: 'active',
  revision: 3,
  can_manage: true,
  members: [{ principal_id: 'usr_alice', role: 'admin', status: 'active', is_primary: true }],
  bots: [{ agent_id: 'agt_leader_f', job_code: 'dev', status: 'active', is_leader: true }],
};

const SESSION_F: SessionMeta = {
  session_id: 'sess_stage_f_1',
  title: 'Stage F Verification',
  cwd: '/tmp/ea-stage-f',
  mode: 'execute',
  security: 'full_auto',
  provider: {
    kind: 'open_ai_compat',
    base_url: 'http://127.0.0.1:8000/v1',
    model: 'qwen',
    api_key: '',
    context_window: 32768,
    max_output_tokens: 1024,
  },
  created_at_ms: 1,
  updated_at_ms: 2,
  last_seq: 1,
  agent_id: 'agt_leader_f',
  agent_kind: 'team_bot',
  caller_id: 'usr_alice',
  department_id: 'dept_eng',
};

function stubDesktopGlobals() {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('grokDesktop', {
    isSmokeTest: false,
    mainRpc: {
      getHostDaemonLogs: async () => [],
      listBotTemplates: async () => [],
      listDepartments: async () => [DEPT_ENG],
      getAdminSystemOverview: async () => null,
      getAdminOpsOverview: async () => null,
      getDepartmentMigrationPreview: async () => null,
      listDepartmentIdentities: async () => [],
      listDepartmentConnectors: async () => [],
      listDepartmentDelegations: async () => [],
      listAgentTasks: async () => [],
      listAgentReviews: async () => [],
      listSessionArtifacts: async () => [],
      listSessionRuns: async () => [],
      getBotSoulDoc: async () => ({ agent_id: 'agt_leader_f', kind: 'soul', markdown: '', revision: 1, editable: true }),
      getBotMemoryDoc: async () => ({ agent_id: 'agt_leader_f', kind: 'memory', markdown: '', revision: 1, editable: true }),
      listAgentConnectors: async () => ({ connectors: [] }),
      listAgentWork: async () => ({ queue: null, routines: [] }),
    },
    openCoordinatorChannel: () => ({ port1: null }),
  });
  vi.stubGlobal('matchMedia', (query: string) => ({
    matches: query.includes('dark'),
    media: query,
    onchange: null,
    addListener: () => {},
    removeListener: () => {},
    addEventListener: () => {},
    removeEventListener: () => {},
    dispatchEvent: () => false,
  }));
}

function setFieldValue(el: HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement, val: string) {
  const proto = Object.getPrototypeOf(el);
  const desc = Object.getOwnPropertyDescriptor(proto, 'value');
  desc?.set?.call(el, val);
  el.dispatchEvent(new Event('input', { bubbles: true }));
  el.dispatchEvent(new Event('change', { bubbles: true }));
}

it('stageF i18n keys/placeholders match across en-US/zh-CN/ja-JP and contain zero emoji', () => {
  const emojiRegex = /\p{Extended_Pictographic}/u;
  const placeholders = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
  const baseKeys = Object.keys(enUS.stageF).sort();
  expect(baseKeys.length).toBeGreaterThanOrEqual(25);

  for (const loc of [zhCN, jaJP]) {
    expect(Object.keys(loc.stageF).sort()).toEqual(baseKeys);
  }
  for (const key of baseKeys) {
    const k = key as keyof typeof enUS.stageF;
    const expected = placeholders(enUS.stageF[k]);
    for (const loc of [enUS, zhCN, jaJP]) {
      const text = loc.stageF[k];
      expect(text.length).toBeGreaterThan(0);
      expect(emojiRegex.test(text)).toBe(false);
      expect(placeholders(text)).toEqual(expected);
    }
  }
});

it('every Stage F BotMethods contract has a matching IPC handler and AppRuntime method', () => {
  const stageFMethods = [
    'listDepartmentWorkflows',
    'registerDepartmentWorkflow',
    'listDepartmentWorkflowRuns',
    'startDepartmentWorkflowRun',
    'getWorkflowRun',
    'cancelWorkflowRun',
    'resumeWorkflowRun',
    'listDepartmentMaintenanceItems',
    'bindRoutineWorkflow',
    'dispatchDepartmentPreview',
    'searchSessionKnowledge',
    'proposeSessionKnowledge',
    'listSessionKnowledgeReviews',
    'decideSessionKnowledge',
  ] as const;

  const contract = createBotMethods();
  const handlers = createBotHandlers({ coordinator: { http: {} as never } } as never);
  const runtimeProto = AppRuntime.prototype as unknown as Record<string, unknown>;

  for (const name of stageFMethods) {
    expect(contract).toHaveProperty(name);
    expect(typeof (handlers as Record<string, unknown>)[name]).toBe('function');
    expect(typeof runtimeProto[name]).toBe('function');
  }
});

it('AdminConsolePanel manages department workflows/runs/maintenance and Ops failure/collab telemetry', async () => {
  setActiveLocale('en-US');
  stubDesktopGlobals();
  const runtime = new AppRuntime();

  const workflows: WorkflowDefinitionRecord[] = [
    {
      definition_id: 'dep_audit',
      version: 1,
      department_id: 'dept_eng',
      name: 'Dependency Audit',
      script_body: 'complete(#{ status: "ok" });',
      script_digest: 'digest_1',
      args_schema: {},
      phases: [],
      allowed_jobs: ['dev', 'qa'],
      allowed_tools: [],
      budget: {},
      approved_by: 'usr_alice',
      status: 'published',
    },
  ];
  const runs: WorkflowRunRecord[] = [
    {
      workflow_run_id: 'wfr_cancelled_1',
      parent_workflow_run_id: 'wfr_original',
      department_id: 'dept_eng',
      definition_id: 'dep_audit',
      definition_version: 1,
      requester_id: 'usr_alice',
      state: 'cancelled',
      phase: null,
      args: {},
      summary: null,
      tokens_used: 42,
      elapsed_ms: 150,
      started_at_ms: 100,
      ended_at_ms: 250,
    },
  ];
  const maint: MaintenanceItemRecord[] = [
    {
      item_id: 'maint_1',
      department_id: 'dept_eng',
      workflow_run_id: 'wfr_cancelled_1',
      kind: 'dependency_advisory',
      title: 'Upgrade reqwest patch release',
      severity: 'medium',
      state: 'open',
      evidence_artifact: 'shared/maintenance/advisory.md',
      created_at_ms: 200,
    },
  ];
  const ops: AdminOpsOverview = {
    generated_at_ms: 1000,
    draining: false,
    inference_pool: { running: 1, pending: 0, max_in_flight: 4, max_pending: 16, background_wait_ms: 5 },
    queue_summary: {
      queued_runs: 0,
      running_runs: 1,
      waiting_approval_runs: 0,
      waiting_child_runs: 0,
      max_queue_age_ms: 0,
      pending_approvals: 0,
      recent_failures_24h: 2,
    },
    failure_breakdown: { failed: 1, needs_review: 1, budget_exceeded: 0 },
    bot_collab_health: {
      open_conversations: 3,
      escalated_conversations: 1,
      queued_deliveries: 2,
      needs_review_deliveries: 1,
    },
    departments: [],
    storage: {
      db_bytes: 65536,
      shared_blobs_bytes: 4096,
      free_disk_bytes: 104857600,
      latest_backup_at_ms: 900,
      backup_status: 'healthy',
    },
  };

  const runSpy = vi.fn(async () => ({ ...runs[0], workflow_run_id: 'wfr_new_2', state: 'completed' }));
  const resumeSpy = vi.fn(async () => ({ ...runs[0], state: 'completed' }));

  runtime.listDepartmentWorkflows = async () => workflows;
  runtime.listDepartmentWorkflowRuns = async () => runs;
  runtime.startDepartmentWorkflowRun = runSpy;
  runtime.resumeWorkflowRun = resumeSpy;
  runtime.listDepartmentMaintenanceItems = async () => maint;
  runtime.listCollabPolicies = async () => ({ policies: [], etag: null, mode: null });
  runtime.listProjectRoots = async () => [];
  runtime.listDepartmentProjects = async () => [];
  runtime.mainRpc.getAdminOpsOverview = async () => ops;
  runtime.mainRpc.listDepartments = async () => [DEPT_ENG];

  runtime.appStore.update((prev) => ({
    ...prev,
    authSession: {
      session_token: 'tok',
      principal: ALICE,
      capabilities: {
        can_configure_system: true,
        can_manage_team_bots: true,
        can_manage_skills: true,
        managed_team_bot_ids: ['agt_leader_f'],
      },
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 2,
      source: 'test',
    },
    departments: [DEPT_ENG],
    principals: [ALICE],
  }));

  const host = document.createElement('div');
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <AdminConsolePanel />
      </AppRuntimeProvider>,
    );
  });

  const deptTab = Array.from(host.querySelectorAll('button')).find((b) =>
    b.textContent?.includes(enUS.adminConsole.adminDepartments),
  );
  expect(deptTab).toBeDefined();
  await act(async () => {
    deptTab?.click();
  });
  await act(async () => {
    (host.querySelector('[data-testid="dept-gov-toggle-dept_eng"]') as HTMLButtonElement).click();
  });

  expect(host.querySelector('[data-testid="dept-wf-item-dep_audit"]')?.textContent).toContain('Dependency Audit');
  expect(host.querySelector('[data-testid="dept-maint-item-maint_1"]')?.textContent).toContain(
    'Upgrade reqwest patch release',
  );

  await act(async () => {
    (host.querySelector('[data-testid="run-wf-btn-dep_audit"]') as HTMLButtonElement).click();
  });
  expect(runSpy).toHaveBeenCalledWith({
    departmentId: 'dept_eng',
    definitionId: 'dep_audit',
    version: 1,
  });

  await act(async () => {
    (host.querySelector('[data-testid="resume-wf-run-wfr_cancelled_1"]') as HTMLButtonElement).click();
  });
  expect(resumeSpy).toHaveBeenCalledWith('wfr_cancelled_1');
  expect(host.textContent).toContain('Resumed from wfr_original');
  const confirm = vi.spyOn(window,'confirm').mockReturnValue(true);
  await act(async () => host.querySelector<HTMLButtonElement>('[data-testid="rerun-wf-run-wfr_cancelled_1"]')!.click());
  expect(runSpy).toHaveBeenLastCalledWith({ departmentId:'dept_eng',definitionId:'dep_audit',version:1,args:{} });
  expect(resumeSpy).toHaveBeenCalledTimes(1);
  confirm.mockRestore();

  const opsTab = Array.from(host.querySelectorAll('button')).find((b) =>
    b.textContent?.includes(enUS.adminConsole.adminOps),
  );
  expect(opsTab).toBeDefined();
  await act(async () => {
    opsTab?.click();
  });
  expect(host.querySelector('[data-testid="ops-failure-breakdown-card"]')?.textContent).toContain('Needs review: 1');
  expect(host.querySelector('[data-testid="ops-collab-health-card"]')?.textContent).toContain('Open threads: 3');
  expect(host.textContent).toContain('Oldest in queue · 0 ms');
  expect(host.textContent).toContain('Last backup · '+new Date(900).toLocaleString('en-US'));
  expect(host.querySelector('[data-testid="ops-storage-card"]')?.textContent).toContain('Shared blobs 4096 B');

  await act(async () => {
    root.unmount();
  });
});

it('BotDetailsPane renders Department Knowledge (4-eyes safe) and Leader Dispatch Preview', async () => {
  setActiveLocale('en-US');
  stubDesktopGlobals();
  const runtime = new AppRuntime();

  const entries: KnowledgeEntryView[] = [
    {
      entry_id: 'know_pub_1',
      topic: 'Seatbelt Git Standard',
      content: 'Isolate GIT_CONFIG_GLOBAL cleanly.',
      source_ref: 'docs_stage_d',
      version: 2,
      digest: 'dig_pub_1',
      valid_until: 9999999999999,
      proposer_id: 'usr_bob',
      supersedes: null,
      state: 'published',
    },
  ];
  const reviews: KnowledgeEntryView[] = [
    {
      entry_id: 'know_pend_bob',
      topic: 'CI Matrix Rule',
      content: 'Always run 3 locales before release.',
      source_ref: 'docs_stage_f',
      version: 1,
      digest: 'dig_bob_1',
      valid_until: 9999999999999,
      proposer_id: 'usr_bob',
      supersedes: null,
      state: 'pending',
    },
  ];

  const proposeSpy = vi.fn(async () => ({ entry_id: 'know_new', version: 1, digest: 'dig_new' }));
  const decideSpy = vi.fn(async () => ({ ok: true }));
  const dispatchSpy = vi.fn(async () => ({
    route: 'leader_triage',
    leader_calls: 1,
    leader_agent_id: 'agt_leader_f',
  }));

  runtime.searchSessionKnowledge = async () => entries;
  runtime.listSessionKnowledgeReviews = async () => reviews;
  runtime.proposeSessionKnowledge = proposeSpy;
  runtime.decideSessionKnowledge = decideSpy;
  runtime.dispatchDepartmentPreview = dispatchSpy;
  runtime.listBotConversations = async () => [];
  runtime.listSharedArtifacts = async () => [];
  runtime.listDepartmentProjects = async () => [];
  delete (runtime as unknown as { getSessionEffectiveTools?: unknown }).getSessionEffectiveTools;

  runtime.appStore.update((prev) => ({
    ...prev,
    authSession: {
      session_token: 'tok',
      principal: ALICE,
      capabilities: {
        can_configure_system: true,
        can_manage_team_bots: true,
        can_manage_skills: true,
        managed_team_bot_ids: ['agt_leader_f'],
      },
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 2,
      source: 'test',
    },
    agents: [LEADER_BOT],
    departments: [DEPT_ENG],
    principals: [ALICE, BOB],
    sessions: [SESSION_F],
    selectedAgentId: 'agt_leader_f',
    selectedSessionId: 'sess_stage_f_1',
  }));
  runtime.sidebarStore.update((prev) => ({ ...prev, infoPaneOpen: true }));

  const host = document.createElement('div');
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <BotDetailsPane />
      </AppRuntimeProvider>,
    );
  });

  expect(host.querySelector('[data-testid="knowledge-entry-know_pub_1"]')?.textContent).toContain(
    'Seatbelt Git Standard',
  );
  const approveBtn = host.querySelector('[data-testid="knowledge-approve-btn-know_pend_bob"]') as HTMLButtonElement;
  expect(approveBtn.disabled).toBe(false);
  await act(async () => {
    approveBtn.click();
  });
  expect(decideSpy).toHaveBeenCalledWith({
    sessionId: 'sess_stage_f_1',
    entryId: 'know_pend_bob',
    action: 'publish',
    digest: 'dig_bob_1',
  });

  await act(async () => {
    setFieldValue(host.querySelector('[data-testid="knowledge-topic-input"]') as HTMLInputElement, 'Release SOP');
    setFieldValue(
      host.querySelector('[data-testid="knowledge-content-input"]') as HTMLTextAreaElement,
      'Require 12-combo visual check.',
    );
  });
  await act(async () => {
    (host.querySelector('[data-testid="knowledge-propose-btn"]') as HTMLButtonElement).click();
  });
  expect(proposeSpy).toHaveBeenCalledWith(
    expect.objectContaining({
      sessionId: 'sess_stage_f_1',
      topic: 'Release SOP',
      content: 'Require 12-combo visual check.',
      source_ref: 'desktop_ui_proposal',
    }),
  );

  await act(async () => {
    setFieldValue(
      host.querySelector('[data-testid="dispatch-preview-input"]') as HTMLInputElement,
      'Audit crate deps',
    );
  });
  await act(async () => {
    (host.querySelector('[data-testid="dispatch-preview-btn"]') as HTMLButtonElement).click();
  });
  expect(dispatchSpy).toHaveBeenCalledWith('dept_eng', 'Audit crate deps');
  expect(host.querySelector('[data-testid="dispatch-preview-result"]')?.textContent).toContain('leader_triage');

  await act(async () => {
    root.unmount();
  });
});

it('AutomationsTab binds an approved department workflow to a Team Bot routine', async () => {
  setActiveLocale('en-US');
  stubDesktopGlobals();
  const runtime = new AppRuntime();

  const routine: RoutineRecord = {
    id: 'rtn_eng_1',
    timezone: 'UTC+08:00',
    budget: {context_tokens:32768,output_tokens:2048},
    dry_run: {workflow:'dep_audit v1',draining:false,manual_allowed:true},
    name: 'Nightly Audit',
    cwd: '/tmp/ea-stage-f',
    prompt: 'Audit dependencies',
    mode: 'execute',
    trigger: { kind: 'interval', seconds: 3600 },
    enabled: true,
    agent_id: 'agt_leader_f',
    created_by: 'usr_alice',
    notify_on_complete: true,
    next_run_ms: 9999999,
    last_run_ms: null,
    last_status: null,
    created_at_ms: 1,
    webhook_secret: '',
    viewer_can_trigger: true,
    viewer_can_toggle: true,
    viewer_can_delete: true,
  };
  const workflows: WorkflowDefinitionRecord[] = [
    {
      definition_id: 'dep_audit',
      version: 2,
      department_id: 'dept_eng',
      name: 'Dependency Audit',
      script_body: 'complete(#{ status: "ok" });',
      script_digest: 'd2',
      args_schema: {},
      phases: [],
      allowed_jobs: ['dev'],
      allowed_tools: [],
      budget: {},
      approved_by: 'usr_alice',
      status: 'published',
    },
  ];
  const bindSpy = vi.fn(async () => ({
    routine_id: 'rtn_eng_1',
    definition_id: 'dep_audit',
    definition_version: 2,
    department_id: 'dept_eng',
    agent_id: 'agt_leader_f',
    authority_scope: 'department_routine',
  }));

  runtime.listDepartmentWorkflows = async () => workflows;
  runtime.bindRoutineWorkflow = bindSpy;
  runtime.refreshAgentRoutines = async () => [];

  runtime.appStore.update((prev) => ({
    ...prev,
    authSession: {
      session_token: 'tok',
      principal: ALICE,
      capabilities: {
        can_configure_system: true,
        can_manage_team_bots: true,
        can_manage_skills: true,
        managed_team_bot_ids: ['agt_leader_f'],
      },
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 2,
      source: 'test',
    },
    agents: [LEADER_BOT],
    departments: [DEPT_ENG],
    routines: [routine],
  }));

  const host = document.createElement('div');
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <AutomationsTab agent={LEADER_BOT} />
      </AppRuntimeProvider>,
    );
  });

  expect(host.textContent).toContain('UTC+08:00');
  expect(host.textContent).toContain('32,768');
  expect(host.querySelector('[data-testid="dry-run-rtn_eng_1"]')?.textContent).toContain('dep_audit v1');
  const select = host.querySelector('[data-testid="routine-wf-select-rtn_eng_1"]') as HTMLSelectElement;
  await act(async () => {
    setFieldValue(select, 'dep_audit@2');
  });
  await act(async () => {
    (host.querySelector('[data-testid="routine-wf-bind-btn-rtn_eng_1"]') as HTMLButtonElement).click();
  });

  expect(bindSpy).toHaveBeenCalledWith({
    routineId: 'rtn_eng_1',
    department_id: 'dept_eng',
    definition_id: 'dep_audit',
    definition_version: 2,
    agent_id: 'agt_leader_f',
  });
  expect(host.querySelector('[data-testid="routine-bind-workflow-rtn_eng_1"]')?.textContent).toContain(
    'dep_audit v2',
  );

  await act(async () => {
    root.unmount();
  });
});
