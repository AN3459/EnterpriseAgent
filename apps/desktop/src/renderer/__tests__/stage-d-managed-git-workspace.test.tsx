// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  DepartmentProjectView,
  DepartmentView,
  LegacyWorkspaceMigrationPreview,
  LegacyWorkspaceMigrationResult,
  PrincipalRecord,
  ProjectChangeSetPreview,
  SessionMeta,
  WorkspaceDiagnosticReport,
} from '../../shared/ea-types.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { setActiveLocale } from '../i18n/index.js';
import { enUS } from '../../shared/i18n/locales/en-US.js';
import { zhCN } from '../../shared/i18n/locales/zh-CN.js';
import { jaJP } from '../../shared/i18n/locales/ja-JP.js';
import { BotDetailsPane } from '../views/bot-details-pane.js';
import { AdminConsolePanel } from '../views/modals/admin-console-panel.js';
import { CreateTeamBotModal, defaultWorkspaceKindForJob } from '../views/modals/create-team-bot-modal.js';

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
  system_role: 'member',
};

const DEV_BOT: AgentProfile = {
  id: 'agt_dev_1',
  kind: 'team_bot',
  name: 'Dev Bot',
  handle: 'dev_bot',
  title: 'Engineer',
  role: 'Developer',
  description: 'Builds & tests code in sandboxed Git',
  instructions: 'Write clean Rust and TypeScript.',
  avatar_shape: 'circle',
  avatar_color: '#2563a6',
  owner_id: 'usr_alice',
  owner_display_name: 'Alice Admin',
  managers: ['usr_alice'],
  published: true,
  visibility: 'organization',
  access_grants: [],
  allow_member_add_bot: true,
  member_agent_ids: [],
  primary_agent_id: null,
  human_member_ids: [],
  default_mode: 'execute',
  default_security: 'full_auto',
  isolate_worktree: true,
  default_workspace_cwd: null,
  skill_names: [],
  mcp_server_ids: [],
  mcp_inheritance: { mode: 'none' },
  allow_bot_collaboration: true,
  allow_collaborator_routines: true,
  approver_ids: [],
  suggested_prompts: [],
  created_at_ms: 1000,
  updated_at_ms: 1000,
};

const DEPT_ENG: DepartmentView = {
  id: 'eng',
  name: 'Engineering',
  owner_principal_id: 'usr_alice',
  leader_agent_id: 'agt_dev_1',
  status: 'active',
  revision: 4,
  can_manage: true,
  members: [
    { principal_id: 'usr_alice', role: 'admin', status: 'active', is_primary: true },
    { principal_id: 'usr_bob', role: 'member', status: 'active', is_primary: true },
  ],
  bots: [{ agent_id: 'agt_dev_1', job_code: 'dev', status: 'active', is_leader: true }],
};

const SAMPLE_PROJECT: DepartmentProjectView = {
  id: 'proj_core',
  department_id: 'eng',
  name: 'Core Platform',
  root_path: '/repos/core-platform',
  write_policy: 'publish_via_copy',
  allowed_bots: ['agt_dev_1'],
  members: [{ principal_id: 'usr_alice', role: 'owner' }],
  created_at_ms: 1000,
};

const SAMPLE_DIAG: WorkspaceDiagnosticReport = {
  checked_at_ms: 2000,
  workspace_kind: 'managed_git_repo',
  mode: 'execute',
  sandbox_enforced: true,
  git_initialized: true,
  branch: 'main',
  baseline_sha: 'abcdef1234567890',
  author_name: 'Dev Bot',
  author_email: 'dev@eng.local',
  overall_status: 'pass',
  checks: [
    { id: 'sandbox', label: 'Sandbox Runtime', status: 'pass', detail: 'macos-seatbelt' },
    { id: 'git_binary', label: 'Git CLI', status: 'pass', detail: 'git version 2.45.0' },
  ],
  copyable_report: 'EnterpriseAgent Workspace Diagnostics\noverall=pass kind=managed_git_repo',
};

const SAMPLE_CHANGES: ProjectChangeSetPreview = {
  session_id: 'sess_proj_1',
  project_id: 'proj_core',
  project_name: 'Core Platform',
  write_policy: 'publish_via_copy',
  can_publish: true,
  has_conflicts: false,
  changes: [
    {
      relative_path: 'src/new.ts',
      kind: 'added',
      baseline_digest: null,
      copy_digest: 'sha_new',
      root_digest: null,
      conflict: false,
      conflict_reason: null,
    },
    {
      relative_path: 'README.md',
      kind: 'modified',
      baseline_digest: 'sha_0',
      copy_digest: 'sha_1',
      root_digest: 'sha_0',
      conflict: false,
      conflict_reason: null,
    },
  ],
};

async function flushUi() {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 80));
  });
}

function stubDesktopGlobals() {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('grokDesktop', {
    isSmokeTest: false,
    mainRpc: {
      getHostDaemonLogs: async () => [],
      listBotTemplates: async () => [],
      listAgentTasks: async () => [],
      listAgentReviews: async () => [],
      listSessionArtifacts: async () => [],
      listSessionRuns: async () => [],
      getBotSoulDoc: async () => ({ agent_id: 'agt_dev_1', kind: 'soul', markdown: '', revision: 1, editable: true }),
      getBotMemoryDoc: async () => ({ agent_id: 'agt_dev_1', kind: 'memory', markdown: '', revision: 1, editable: true }),
      listAgentConnectors: async () => ({ connectors: [] }),
      listAgentWork: async () => ({ queue: null, routines: [] }),
      listDepartments: async () => [DEPT_ENG],
      getAdminSystemOverview: async () => ({
        stats: { total_users: 2, team_bots: 1, groups: 0, configured_mcp: 0 },
        users: [],
        virtual_employees: [DEV_BOT],
        groups: [],
        personal_bots: [],
        generated_at_ms: 1000,
      }),
      getAdminOpsOverview: async () => null,
      getDepartmentMigrationPreview: async () => null,
      listDepartmentIdentities: async () => [],
      listDepartmentConnectors: async () => [],
      listDepartmentDelegations: async () => [],
    },
    openCoordinatorChannel: () => ({ port1: null }),
  });
}

it('stage D i18n keys match across en-US, zh-CN, and ja-JP with zero emoji', () => {
  const enWg = enUS.workspaceGovernance;
  const zhWg = zhCN.workspaceGovernance;
  const jaWg = jaJP.workspaceGovernance;
  expect(Object.keys(zhWg).sort()).toEqual(Object.keys(enWg).sort());
  expect(Object.keys(jaWg).sort()).toEqual(Object.keys(enWg).sort());
  const emojiRegex = /\p{Extended_Pictographic}/u;
  for (const [k, enVal] of Object.entries(enWg)) {
    const placeholders = (s: string) => [...s.matchAll(/\{[a-zA-Z0-9_]+\}/g)].map((m) => m[0]).sort();
    expect(placeholders((zhWg as Record<string, string>)[k])).toEqual(placeholders(enVal));
    expect(placeholders((jaWg as Record<string, string>)[k])).toEqual(placeholders(enVal));
    expect(emojiRegex.test(enVal)).toBe(false);
    expect(emojiRegex.test((zhWg as Record<string, string>)[k])).toBe(false);
    expect(emojiRegex.test((jaWg as Record<string, string>)[k])).toBe(false);
  }
});

it('CreateTeamBotModal exposes 4 workspace kinds, job defaults, project picker, and diagnostics', async () => {
  setActiveLocale('en-US');
  stubDesktopGlobals();
  expect(defaultWorkspaceKindForJob('dev')).toBe('managed_git_repo');
  expect(defaultWorkspaceKindForJob('qa')).toBe('managed_git_repo');
  expect(defaultWorkspaceKindForJob('finance')).toBe('document_dir');

  const runtime = new AppRuntime();
  const createSpy = vi.fn(async () => DEV_BOT);
  const diagSpy = vi.fn(async () => SAMPLE_DIAG);
  (runtime as unknown as { createTeamBot: typeof createSpy }).createTeamBot = createSpy;
  (runtime as unknown as { listServerWorkspaces: () => Promise<never[]> }).listServerWorkspaces =
    async () => [];
  (runtime as unknown as { listDepartmentProjects: (d: string) => Promise<DepartmentProjectView[]> }).listDepartmentProjects =
    async () => [SAMPLE_PROJECT];
  (runtime as unknown as { diagnoseWorkspace: typeof diagSpy }).diagnoseWorkspace = diagSpy;

  runtime.appStore.update((prev) => ({
    ...prev,
    authSession: {
      session_token: 'tok',
      principal: ALICE,
      capabilities: {
        can_configure_system: true,
        can_manage_team_bots: true,
        can_manage_skills: true,
        managed_team_bot_ids: ['agt_dev_1'],
      },
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 2,
      source: 'test',
    },
    departments: [DEPT_ENG],
    principals: [ALICE, BOB],
    agents: [DEV_BOT],
    modal: { kind: 'create-team-bot' },
  }));

  const host = document.createElement('div');
  document.body.appendChild(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <CreateTeamBotModal />
      </AppRuntimeProvider>,
    );
  });
  await flushUi();

  const deptSel = host.querySelector<HTMLSelectElement>('[data-testid="create-bot-department-select"]')!;
  await act(async () => {
    deptSel.value = 'eng';
    deptSel.dispatchEvent(new Event('change', { bubbles: true }));
  });
  await flushUi();

  const jobInput = host.querySelector<HTMLInputElement>('[data-testid="create-bot-job-code"]')!;
  const wsSelect = host.querySelector<HTMLSelectElement>('[data-testid="create-bot-workspace-kind"]')!;
  expect(wsSelect.value).toBe('document_dir');

  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
    setter.call(jobInput, 'dev');
    jobInput.dispatchEvent(new Event('input', { bubbles: true }));
    jobInput.dispatchEvent(new Event('change', { bubbles: true }));
  });
  await flushUi();
  expect(wsSelect.value).toBe('managed_git_repo');
  expect(wsSelect.options.length).toBe(4);

  // Switch to authorized_project_copy -> shows project picker
  await act(async () => {
    wsSelect.value = 'authorized_project_copy';
    wsSelect.dispatchEvent(new Event('change', { bubbles: true }));
  });
  await flushUi();
  const projSel = host.querySelector<HTMLSelectElement>('[data-testid="create-bot-project-select"]');
  expect(projSel).not.toBeNull();
  expect(projSel?.value).toBe('proj_core');

  // Run inline diagnostics
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="create-bot-diagnose-btn"]')!.click();
  });
  await flushUi();
  expect(diagSpy).toHaveBeenCalled();
  expect(host.querySelector('[data-testid="create-bot-diag-status"]')?.textContent).toContain('pass');

  root.unmount();
});

it('AdminConsolePanel manages department projects and legacy shared workspace migration', async () => {
  setActiveLocale('en-US');
  stubDesktopGlobals();
  const runtime = new AppRuntime();
  const createProjSpy = vi.fn(async () => ({
    project_id: 'proj_new',
    name: 'Payments',
    write_policy: 'publish_via_copy',
  }));
  const upsertMemberSpy = vi.fn(async () => ({ principal_id: 'usr_bob', role: 'editor' }));
  const previewMigSpy = vi.fn(
    async (): Promise<LegacyWorkspaceMigrationPreview> => ({
      agent_id: 'agt_dev_1',
      legacy_path_label: 'legacy_team_bot',
      file_count: 14,
      total_bytes: 2048,
      sample_files: ['notes.md'],
      has_git_dir: false,
      active_session_count: 0,
      can_migrate: true,
      blocked_reason: null,
    }),
  );
  const migrateSpy = vi.fn(
    async (): Promise<LegacyWorkspaceMigrationResult> => ({
      agent_id: 'agt_dev_1',
      target_workspace_kind: 'managed_git_repo',
      copied_files: 14,
      backup_id: 'mig_123',
      switched: true,
      legacy_preserved: true,
    }),
  );

  (runtime as unknown as { listProjectRoots: () => Promise<{ resource_id: string; name: string }[]> }).listProjectRoots =
    async () => [{ resource_id: 'res_core', name: 'core-platform' }];
  (runtime as unknown as { listDepartmentProjects: () => Promise<DepartmentProjectView[]> }).listDepartmentProjects =
    async () => [SAMPLE_PROJECT];
  (runtime as unknown as { createDepartmentProject: typeof createProjSpy }).createDepartmentProject =
    createProjSpy;
  (runtime as unknown as { upsertProjectMember: typeof upsertMemberSpy }).upsertProjectMember =
    upsertMemberSpy;
  (runtime as unknown as { getLegacyWorkspaceMigrationPreview: typeof previewMigSpy }).getLegacyWorkspaceMigrationPreview =
    previewMigSpy;
  (runtime as unknown as { migrateLegacyWorkspace: typeof migrateSpy }).migrateLegacyWorkspace =
    migrateSpy;

  runtime.appStore.update((prev) => ({
    ...prev,
    authSession: {
      session_token: 'tok',
      principal: ALICE,
      capabilities: {
        can_configure_system: true,
        can_manage_team_bots: true,
        can_manage_skills: true,
        managed_team_bot_ids: ['agt_dev_1'],
      },
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 2,
      source: 'test',
    },
    departments: [DEPT_ENG],
    principals: [ALICE, BOB],
    agents: [DEV_BOT],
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
  await flushUi();

  // Switch to Departments tab and expand Engineering governance
  const deptTab = Array.from(host.querySelectorAll('button')).find((b) =>
    b.textContent?.includes('Departments'),
  );
  await act(async () => {
    deptTab?.click();
  });
  await flushUi();

  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="dept-gov-toggle-eng"]')!.click();
  });
  await flushUi();

  expect(host.querySelector('[data-testid="dept-projects-section-eng"]')).not.toBeNull();
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="dept-project-create-btn-eng"]')!.click();
  });
  await flushUi();
  expect(createProjSpy).toHaveBeenCalled();

  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="project-add-member-btn-proj_core"]')!.click();
  });
  await flushUi();
  expect(upsertMemberSpy).toHaveBeenCalled();

  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="legacy-preview-btn-agt_dev_1"]')!.click();
  });
  await flushUi();
  expect(previewMigSpy).toHaveBeenCalledWith('agt_dev_1');
  expect(host.querySelector('[data-testid="legacy-preview-summary-agt_dev_1"]')?.textContent).toContain('14');

  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="legacy-migrate-btn-agt_dev_1"]')!.click();
  });
  await flushUi();
  expect(migrateSpy).toHaveBeenCalledWith(
    'agt_dev_1',
    expect.objectContaining({ target_kind: 'managed_git_repo', confirm_switch: true }),
  );
  expect(host.querySelector('[data-testid="legacy-migrate-result-agt_dev_1"]')?.textContent).toContain('mig_123');

  root.unmount();
});

it('BotDetailsPane renders workspace diagnostics, sanitized copy, and multi-file project publish', async () => {
  setActiveLocale('en-US');
  stubDesktopGlobals();
  const writeTextSpy = vi.fn(async () => {});
  vi.stubGlobal('navigator', { clipboard: { writeText: writeTextSpy } });

  const session: SessionMeta = {
    session_id: 'sess_proj_1',
    title: 'Core Work',
    cwd: '/data/workspaces/dept_private/x',
    mode: 'execute',
    security: 'full_auto',
    provider: {
      kind: 'mock',
      base_url: 'http://localhost:11434/v1',
      model: 'mock',
      context_window: 8192,
      max_output_tokens: 2048,
    },
    created_at_ms: 1000,
    updated_at_ms: 1000,
    last_seq: 1,
    agent_id: 'agt_dev_1',
    agent_kind: 'team_bot',
    caller_id: 'usr_bob',
    department_id: 'eng',
    project_id: 'proj_core',
    workspace_kind: 'authorized_project_copy',
    task_branch: 'ea/task-proj1',
    baseline_sha: 'abcdef123456',
    git_initialized: true,
  };

  const runtime = new AppRuntime();
  const diagSpy = vi.fn(async () => SAMPLE_DIAG);
  const publishSpy = vi.fn(async () => ({
    published_count: 2,
    published_paths: ['src/new.ts', 'README.md'],
    skipped_paths: [],
    baseline_updated: true,
  }));
  (runtime as unknown as { diagnoseWorkspace: typeof diagSpy }).diagnoseWorkspace = diagSpy;
  (runtime as unknown as { getSessionProjectChanges: () => Promise<ProjectChangeSetPreview> }).getSessionProjectChanges =
    async () => SAMPLE_CHANGES;
  (runtime as unknown as { publishSessionProjectChanges: typeof publishSpy }).publishSessionProjectChanges =
    publishSpy;
  (runtime as unknown as { listDepartmentProjects: () => Promise<DepartmentProjectView[]> }).listDepartmentProjects =
    async () => [SAMPLE_PROJECT];

  const requests = ['a','b'].map(id=>({
    id,session_id:'sess_proj_1',agent_id:'agt_dev_1',department_id:'dept_eng',
    requester_id:'usr_bob',job_code:'dev',repo:'team/demo',target_ref:'refs/heads/feature',
    baseline_sha:'a'.repeat(40),commit_sha:'b'.repeat(40),diff_summary:'README.md',
    status:'pending',expires_at_ms:Date.now()+60000,created_at_ms:1,
  }));
  runtime.listGitRemoteApprovals = async () => requests;
  const decisions = vi.spyOn(runtime,'decideGitRemoteApproval').mockImplementation(async (_,id,action)=>{
    const row=requests.find(r=>r.id===id)!;
    row.status=action==='approve'?'approved':action==='revoke'?'revoked':'rejected';
    return row;
  });
  runtime.appStore.update((prev) => ({
    ...prev,
    authSession: {
      session_token: 'tok',
      principal: ALICE,
      capabilities: {
        can_configure_system: true,
        can_manage_team_bots: true,
        can_manage_skills: true,
        managed_team_bot_ids: ['agt_dev_1'],
      },
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 2,
      source: 'test',
    },
    departments: [DEPT_ENG],
    principals: [ALICE, BOB],
    agents: [DEV_BOT],
    sessions: [session],
    selectedAgentId: 'agt_dev_1',
    selectedSessionId: 'sess_proj_1',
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
  await flushUi();

  for(const [action,id] of [['approve','a'],['reject','b']]){
    await act(async()=>host.querySelector<HTMLButtonElement>(`[data-testid="${action}-${id}"]`)!.click());
    expect(decisions).toHaveBeenCalledWith('sess_proj_1',id,action,{});
  }
  await act(async()=>host.querySelector<HTMLButtonElement>('[data-testid="revoke-a"]')!.click());
  expect(decisions).toHaveBeenCalledWith('sess_proj_1','a','revoke',{});
  const create = vi.spyOn(runtime,'createGitRemoteApproval').mockResolvedValue(requests[0]);
  const form = host.querySelector<HTMLFormElement>('[data-testid="git-request-form"] form')!;
  for(const [key,value] of Object.entries({repo:'team/demo',branch:'feature',commit:'a'.repeat(40),summary:'README.md'})){
    form.querySelector<HTMLInputElement>(`[name="${key}"]`)!.value=value;
  }
  await act(async()=>form.requestSubmit());
  expect(create).toHaveBeenCalledWith({sessionId:'sess_proj_1',repo:'team/demo',target_ref:'feature',commit_sha:'a'.repeat(40),diff_summary:'README.md'});
  expect(host.querySelector('[data-testid="bot-workspace-card"]')).not.toBeNull();
  expect(host.querySelector('[data-testid="bot-workspace-sha"]')?.textContent).toContain('abcdef1');

  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="bot-check-env-btn"]')!.click();
  });
  await flushUi();
  expect(diagSpy).toHaveBeenCalled();

  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="bot-copy-diag-btn"]')!.click();
  });
  expect(writeTextSpy).toHaveBeenCalledWith(SAMPLE_DIAG.copyable_report);

  expect(host.querySelector('[data-testid="project-change-src/new.ts"]')).not.toBeNull();
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="bot-publish-changes-btn"]')!.click();
  });
  await flushUi();
  expect(publishSpy).toHaveBeenCalled();
  expect(host.querySelector('[data-testid="bot-publish-success"]')?.textContent).toContain('2');

  root.unmount();
});
