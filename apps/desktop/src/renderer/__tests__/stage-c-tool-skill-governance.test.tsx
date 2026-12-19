// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  AgentToolBindingView,
  DepartmentToolProfilesView,
  DepartmentView,
  EffectiveTools,
  PrincipalRecord,
  SkillRecord,
  ToolCatalogEntry,
  ToolEnvMigrationPreview,
  ToolProfilePreviewResponse,
} from '../../shared/ea-types.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { ToolPolicyEditor } from '../components/index.js';
import { setActiveLocale } from '../i18n/index.js';
import { BotDetailsPane } from '../views/bot-details-pane.js';
import { AdminConsolePanel } from '../views/modals/admin-console-panel.js';
import { BotConfigureDialog } from '../views/modals/bot-configure-dialog.js';
import { CreateTeamBotModal } from '../views/modals/create-team-bot-modal.js';
import { SkillsTab } from '../views/tabs/skills-tab.js';

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.innerHTML = '';
});

const SAMPLE_CATALOG: ToolCatalogEntry[] = [
  {
    id: 'read_file',
    group_id: 'workspace_read',
    label_key: 'toolsCatalog.tools.read_file.label',
    description_key: 'toolsCatalog.tools.read_file.desc',
    risk: 'read_only',
    requires_approval_hint: 'none',
    schema_bytes: 280,
    estimated_tokens: 72,
  },
  {
    id: 'list_dir',
    group_id: 'workspace_read',
    label_key: 'toolsCatalog.tools.list_dir.label',
    description_key: 'toolsCatalog.tools.list_dir.desc',
    risk: 'read_only',
    requires_approval_hint: 'none',
    schema_bytes: 210,
    estimated_tokens: 55,
  },
  {
    id: 'run_shell',
    group_id: 'execution',
    label_key: 'toolsCatalog.tools.run_shell.label',
    description_key: 'toolsCatalog.tools.run_shell.desc',
    risk: 'shell_exec',
    requires_approval_hint: 'sentinel_shell',
    schema_bytes: 490,
    estimated_tokens: 130,
  },
];

function makePrincipal(id: string, system_role: PrincipalRecord['system_role']): PrincipalRecord {
  return {
    id,
    employee_id: id === 'usr_alice' ? 'E1001' : 'E1003',
    display_name: id === 'usr_alice' ? 'Alice Admin' : 'Bob Member',
    email: `${id}@example.com`,
    department: 'Engineering',
    role_title: system_role === 'system_admin' ? 'Admin' : 'Engineer',
    system_role,
  };
}

function makeTeamBot(id: string, overrides: Partial<AgentProfile> = {}): AgentProfile {
  return {
    id,
    kind: 'team_bot',
    name: 'Release Reviewer',
    handle: 'release_reviewer',
    title: 'Reviewer',
    role: 'Reviewer',
    description: 'Reviews diffs safely',
    instructions: 'Read files only.',
    avatar_shape: 'circle',
    avatar_color: '#6366f1',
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
    default_security: 'auto_safe',
    isolate_worktree: false,
    default_workspace_cwd: null,
    skill_names: ['qa-shell-audit'],
    mcp_server_ids: [],
    mcp_inheritance: { mode: 'none' },
    allow_bot_collaboration: true,
    allow_collaborator_routines: true,
    approver_ids: [],
    suggested_prompts: [],
    created_at_ms: 1000,
    updated_at_ms: 1000,
    ...overrides,
  };
}

function makePreview(allowed: string[]): ToolProfilePreviewResponse {
  return {
    model: 'mock-qwen',
    provider_kind: 'open_ai_compat',
    template_version: 'scoped_v1',
    schema_hash: 'hash_abc123',
    current_tool_count: 3,
    proposed_tool_count: allowed.length,
    current_schema_bytes: 980,
    proposed_schema_bytes: allowed.length * 250,
    delta_schema_bytes: allowed.length * 250 - 980,
    current_estimated_tokens: 600,
    proposed_estimated_tokens: 340 + allowed.length * 70,
    delta_estimated_tokens: 340 + allowed.length * 70 - 600,
    breakdown: {
      tool_definitions_tokens: allowed.length * 70,
      static_prompt_tokens: 300,
      skills_prompt_tokens: 40,
      history_tokens: 0,
      token_estimator: 'cl100k_estimate',
    },
    resolved_allowed_tools: allowed,
    items: SAMPLE_CATALOG.map((c) => ({
      tool_id: c.id,
      exposed_to_model: allowed.includes(c.id),
      callable_now: allowed.includes(c.id),
      source: 'explicit',
      blocked_reason: allowed.includes(c.id) ? null : 'disabled_by_policy',
    })),
    warnings: allowed.includes('run_shell')
      ? []
      : [
          {
            code: 'missing_skill_tool',
            message_key: 'toolsPolicy.warnMissingSkillTool',
            missing_tools: ['run_shell'],
            affected_skills: ['qa-shell-audit'],
            suggested_add_tool: 'run_shell',
          },
        ],
    affected_session_count: 1,
    effective_timing_note_key: 'toolsPolicy.effectiveNextSessionAndTightenImmediate',
  };
}

async function flushUi() {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 90));
  });
}

function stubMinimalDesktop() {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('grokDesktop', {
    isSmokeTest: false,
    mainRpc: {
      getHostDaemonLogs: async () => [],
      listAgentTasks: async () => [],
      listAgentReviews: async () => [],
      listSessionArtifacts: async () => [],
      listSessionRuns: async () => [],
      listBotTemplates: async () => [],
      getBotSoulDoc: async () => ({ agent_id: 'agt_team_dev', kind: 'soul', markdown: '', revision: 1, editable: true }),
      getBotMemoryDoc: async () => ({ agent_id: 'agt_team_dev', kind: 'memory', markdown: '', revision: 1, editable: true }),
      listAgentConnectors: async () => ({ connectors: [] }),
      listAgentWork: async () => ({ queue: null, routines: [] }),
    },
  });
}

it('ToolPolicyEditor supports search/filter, explicit 0-tool save, quick-add warning button, and read-only view', async () => {
  setActiveLocale('en-US');
  stubMinimalDesktop();
  const runtime = new AppRuntime();
  vi.spyOn(runtime, 'getToolCatalog').mockResolvedValue(SAMPLE_CATALOG);
  vi.spyOn(runtime, 'previewToolProfile').mockImplementation(async (req) =>
    makePreview(req.selection_mode === 'inherit' ? ['read_file', 'list_dir'] : req.allowed_tools),
  );

  const onSave = vi.fn(async () => {});
  const host = document.createElement('div');
  document.body.appendChild(host);
  const root = createRoot(host);

  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <ToolPolicyEditor
          agentId="agt_rev"
          initialSelectionMode="explicit"
          initialAllowedTools={['read_file', 'list_dir']}
          skillNames={['qa-shell-audit']}
          testIdPrefix="unit-tp"
          onSave={onSave}
        />
      </AppRuntimeProvider>,
    );
  });
  await flushUi();

  expect(host.querySelector('[data-testid="provider-estimate"]')?.textContent).toContain('open_ai_compat · mock-qwen');
  // Dependency warning rendered with Quick-add button (not auto-checked!)
  const shellCheckbox = host.querySelector<HTMLInputElement>('[data-testid="unit-tp-check-run_shell"]')!;
  expect(shellCheckbox.checked).toBe(false);
  expect(host.querySelector('[data-testid="unit-tp-warnings"]')).not.toBeNull();

  // Clicking quick-add explicitly adds `run_shell`
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="unit-tp-quick-add-0"]')!.click();
  });
  await flushUi();
  expect(shellCheckbox.checked).toBe(true);

  // Filter to shell_exec narrows visible rows
  const riskSelect = host.querySelector<HTMLSelectElement>('[data-testid="unit-tp-filter-risk"]')!;
  await act(async () => {
    riskSelect.value = 'shell_exec';
    riskSelect.dispatchEvent(new Event('change', { bubbles: true }));
  });
  expect(host.querySelector('[data-testid="unit-tp-tool-read_file"]')).toBeNull();
  expect(host.querySelector('[data-testid="unit-tp-tool-run_shell"]')).not.toBeNull();

  // Clear Optional -> explicit 0 tools, NOT inherit!
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="unit-tp-clear-optional"]')!.click();
  });
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="unit-tp-save"]')!.click();
  });
  expect(onSave).toHaveBeenCalledWith(
    expect.objectContaining({
      selection_mode: 'explicit',
      allowed_tools: [],
    }),
  );

  // Read-only mode disables checkboxes and hides action footer
  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <ToolPolicyEditor
          agentId="agt_rev"
          readOnly
          initialSelectionMode="explicit"
          initialAllowedTools={['read_file']}
          testIdPrefix="unit-tp"
          onSave={onSave}
        />
      </AppRuntimeProvider>,
    );
  });
  await flushUi();
  expect(host.querySelector('[data-testid="unit-tp-readonly-badge"]')).not.toBeNull();
  expect(host.querySelector('[data-testid="unit-tp-save"]')).toBeNull();
  root.unmount();
});

it('BotConfigureDialog exposes Tools & Permissions tab in read-only mode for regular member and editable for admin', async () => {
  setActiveLocale('zh-CN');
  stubMinimalDesktop();
  const runtime = new AppRuntime();
  const bot = makeTeamBot('agt_team_rev');
  const bob = makePrincipal('usr_bob', 'member');

  runtime.appStore.update((s) => ({
    ...s,
    agents: [bot],
    authSession: {
      principal: bob,
      session_token: 'tok',
      capabilities: {
        can_configure_system: false,
        can_manage_team_bots: false,
        can_manage_skills: false,
        managed_team_bot_ids: [],
      },
      expires_at_ms: 9999999999,
      remember_me: false,
      issued_at_ms: 1000,
      source: 'session_token',
    },
  }));

  const bindingView: AgentToolBindingView = {
    agent_id: bot.id,
    department_id: 'dept_eng',
    job_code: 'review',
    binding: null,
    policy_revision: 1,
    source: 'department_profile:dept_eng:review:v1',
    ceiling_tools: ['read_file', 'list_dir'],
    resolved_allowed_tools: ['read_file', 'list_dir'],
    items: [],
  };
  vi.spyOn(runtime, 'getToolCatalog').mockResolvedValue(SAMPLE_CATALOG);
  vi.spyOn(runtime, 'getAgentToolBinding').mockResolvedValue(bindingView);
  vi.spyOn(runtime, 'previewToolProfile').mockResolvedValue(makePreview(['read_file', 'list_dir']));

  const host = document.createElement('div');
  document.body.appendChild(host);
  const root = createRoot(host);

  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <BotConfigureDialog agentId={bot.id} initialTab="tools" />
      </AppRuntimeProvider>,
    );
  });
  await flushUi();

  expect(host.querySelector('[data-testid="bot-tools-tab"]')).not.toBeNull();
  expect(host.querySelector('[data-testid="bot-tool-policy-readonly-badge"]')).not.toBeNull();
  root.unmount();
});

it('CreateTeamBotModal sends custom tool_binding atomically and AdminConsolePanel manages dept profiles & env migration', async () => {
  setActiveLocale('en-US');
  const alice = makePrincipal('usr_alice', 'system_admin');
  const dept: DepartmentView = {
    id: 'dept_eng',
    name: 'Engineering',
    owner_principal_id: alice.id,
    leader_agent_id: 'agt_dev',
    status: 'active',
    revision: 3,
    can_manage: true,
    members: [{ principal_id: alice.id, role: 'admin', status: 'active', is_primary: true }],
    bots: [{ agent_id: 'agt_dev', job_code: 'dev', status: 'active', is_leader: true }],
  };
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true);
  vi.stubGlobal('grokDesktop', {
    isSmokeTest: false,
    mainRpc: {
      listBotTemplates: vi.fn(async () => []),
      getAdminSystemOverview: vi.fn(async () => ({
        stats: { total_users: 1, system_admin_count: 1, team_bot_admin_count: 0, member_count: 0, team_bots: 1, groups: 0 },
        users: [{ principal: alice, managed_bot_ids: [], joined_group_ids: [], managed_group_ids: [], approver_agent_ids: [] }],
        personal_bots: [],
        team_bots: [],
        groups: [],
      })),
      listDepartments: vi.fn(async () => [dept]),
      getDepartmentMigrationPreview: vi.fn(async () => null),
      listDepartmentIdentities: vi.fn(async () => []),
      listDepartmentConnectors: vi.fn(async () => []),
      listDepartmentDelegations: vi.fn(async () => []),
      getAdminOpsOverview: vi.fn(async () => null),
    },
  });
  const runtime = new AppRuntime();
  runtime.appStore.update((s) => ({
    ...s,
    principals: [alice],
    departments: [dept],
    authSession: {
      principal: alice,
      session_token: 'tok',
      capabilities: {
        can_configure_system: true,
        can_manage_team_bots: true,
        can_manage_skills: true,
        managed_team_bot_ids: [],
      },
      remember_me: false,
      issued_at_ms: 1000,
      source: 'session_token',
      expires_at_ms: 9999999999,
    },
  }));

  vi.spyOn(runtime, 'listServerWorkspaces').mockResolvedValue([]);
  vi.spyOn(runtime, 'getToolCatalog').mockResolvedValue(SAMPLE_CATALOG);
  vi.spyOn(runtime, 'previewToolProfile').mockResolvedValue(makePreview(['read_file']));
  const createSpy = vi.spyOn(runtime, 'createTeamBot').mockResolvedValue(makeTeamBot('agt_new'));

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

  // Uncheck "Use job default tools" and select `read_file`
  const defaultToolsCheckbox = host.querySelector<HTMLInputElement>('[data-testid="create-bot-use-default-tools"]')!;
  expect(defaultToolsCheckbox.checked).toBe(true);
  await act(async () => {
    defaultToolsCheckbox.click();
  });
  await flushUi();
  await act(async () => {
    host.querySelector<HTMLInputElement>('[data-testid="create-bot-tool-policy-check-read_file"]')!.click();
  });
  await flushUi();

  // Fill required name + SOUL.md and submit
  const nameInput = host.querySelector<HTMLInputElement>('form input')!;
  const soulTextarea = host.querySelector<HTMLTextAreaElement>('form textarea')!;
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
    setter.call(nameInput, 'QA Probe');
    nameInput.dispatchEvent(new Event('input', { bubbles: true }));
    const tSetter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!;
    tSetter.call(soulTextarea, 'Read code only.');
    soulTextarea.dispatchEvent(new Event('input', { bubbles: true }));
  });
  await act(async () => {
    host.querySelector<HTMLFormElement>('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
  });
  expect(createSpy).toHaveBeenCalledWith(
    expect.objectContaining({
      tool_binding: expect.objectContaining({
        selection_mode: 'explicit',
        allowed_tools: ['read_file'],
      }),
    }),
  );

  // Now render AdminConsolePanel -> Env Migration card + Department Job Tool Profiles
  const envMigPreview: ToolEnvMigrationPreview = {
    env_var_set: true,
    raw_value: 'agt_legacy',
    entries: [{ agent_id: 'agt_legacy', status: 'ready' }],
    applied_at_ms: null,
  };
  const deptProfView: DepartmentToolProfilesView = {
    department_id: 'dept_eng',
    profiles: [
      {
        profile_id: 'prof_1',
        department_id: 'dept_eng',
        job_code: 'dev',
        name: 'Eng Dev',
        version: 2,
        selection_mode: 'explicit',
        allowed_tools: ['read_file', 'run_shell'],
        denied_tools: [],
        updated_by: alice.id,
        created_at_ms: 1000,
        change_reason: 'v2',
        parent_revision: 1,
      },
      {
        profile_id: 'prof_1',
        department_id: 'dept_eng',
        job_code: 'dev',
        name: 'Eng Dev',
        version: 1,
        selection_mode: 'explicit',
        allowed_tools: ['read_file'],
        denied_tools: [],
        updated_by: alice.id,
        created_at_ms: 900,
        change_reason: 'v1',
        parent_revision: null,
      },
    ],
    builtin_templates: [],
  };
  vi.spyOn(runtime, 'getToolEnvMigrationPreview').mockResolvedValue(envMigPreview);
  const applyMigSpy = vi.spyOn(runtime, 'applyToolEnvMigration').mockResolvedValue({
    ...envMigPreview,
    entries: [{ agent_id: 'agt_legacy', status: 'migrated' }],
    applied_at_ms: 2000,
  });
  vi.spyOn(runtime, 'listDepartmentToolProfiles').mockResolvedValue(deptProfView);
  const saveDeptProfSpy = vi.spyOn(runtime, 'saveDepartmentToolProfile').mockResolvedValue({
    profile: { ...deptProfView.profiles[0], version: 3, parent_revision: 1 },
    previous_revision: 2,
    affected_session_count: 0,
  });

  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <AdminConsolePanel />
      </AppRuntimeProvider>,
    );
  });
  await flushUi();

  // Switch to Departments tab
  const tabs = Array.from(host.querySelectorAll<HTMLButtonElement>('[role="tab"], .sand-segmented button'));
  const deptTabBtn = tabs.find((b) => b.textContent?.includes('Departments'));
  expect(deptTabBtn).toBeDefined();
  await act(async () => {
    deptTabBtn!.click();
  });
  await flushUi();

  // Env migration card + Apply
  expect(host.querySelector('[data-testid="admin-env-tool-migration-card"]')).not.toBeNull();
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="admin-env-tool-migrate-btn"]')!.click();
  });
  expect(applyMigSpy).toHaveBeenCalled();

  // Expand dept governance -> verify tool profile editor & rollback v1 button
  const govBtn = Array.from(host.querySelectorAll<HTMLButtonElement>('button')).find((b) =>
    b.textContent?.includes('Identities & Connectors'),
  );
  expect(govBtn).toBeDefined();
  await act(async () => {
    govBtn!.click();
  });
  await flushUi();
  expect(host.querySelector('[data-testid="dept-tool-profiles-dept_eng"]')).not.toBeNull();
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="dept-tool-rollback-dept_eng-1"]')!.click();
  });
  expect(saveDeptProfSpy).toHaveBeenCalledWith(
    'dept_eng',
    expect.objectContaining({
      job_code: 'dev',
      expected_revision: 2,
      rollback_to_version: 1,
    }),
  );
  root.unmount();
});

it('SkillsTab saves version/allowed_job_codes/required_tools & revokes/restores, and BotDetailsPane renders stale-policy banner', async () => {
  setActiveLocale('ja-JP');
  stubMinimalDesktop();
  const runtime = new AppRuntime();
  const alice = makePrincipal('usr_alice', 'system_admin');
  const bot = makeTeamBot('agt_team_dev');
  const existingSkill: SkillRecord = {
    name: 'qa-shell-audit',
    title: 'QA Shell Audit',
    description: 'Audit build',
    scope: 'global',
    path: '/skills/qa-shell-audit/SKILL.md',
    instructions: 'Run tests.',
    version: '1.2.0',
    allowed_job_codes: ['qa'],
    required_tools: ['run_shell'],
    revoked: false,
  };

  runtime.appStore.update((s) => ({
    ...s,
    agents: [bot],
    skills: [existingSkill],
    selectedAgentId: bot.id,
    selectedSessionId: 'sess_stale_1',
    sessions: [
      {
        session_id: 'sess_stale_1',
        title: 'Dev Session',
        cwd: '/tmp/ws',
        agent_id: bot.id,
        mode: 'execute',
        security: 'auto_safe',
        provider: {
          kind: 'open_ai_compat',
          base_url: 'http://127.0.0.1:11434/v1',
          model: 'mock-qwen',
          context_window: 32768,
          max_output_tokens: 1024,
        },
        last_seq: 0,
        created_at_ms: 1000,
        updated_at_ms: 1000,
      },
    ],
    authSession: {
      principal: alice,
      session_token: 'tok',
      capabilities: {
        can_configure_system: true,
        can_manage_team_bots: true,
        can_manage_skills: true,
        managed_team_bot_ids: [],
      },
      remember_me: false,
      issued_at_ms: 1000,
      source: 'session_token',
      expires_at_ms: 9999999999,
    },
  }));

  const revokeSpy = vi.spyOn(runtime, 'revokeSkill').mockResolvedValue();
  const saveSkillSpy = vi.spyOn(runtime, 'saveSkill').mockResolvedValue('saved');
  const effTools: EffectiveTools = {
    session_id: 'sess_stale_1',
    agent_id: bot.id,
    template_version: 'binding-v1',
    schema_hash: 'h1',
    policy_revision: 1,
    live_policy_revision: 2,
    pinned_tools: ['read_file', 'run_shell'],
    live_allowed_tools: ['read_file'],
    revoked_since_session_start: ['run_shell'],
    items: [],
  };
  vi.spyOn(runtime, 'getSessionEffectiveTools').mockResolvedValue(effTools);
  const createSessSpy = vi.spyOn(runtime, 'createSession').mockResolvedValue({
    session_id: 'sess_fresh_2',
    title: 'Fresh',
    cwd: '/tmp/ws',
    agent_id: bot.id,
    mode: 'execute',
    security: 'auto_safe',
    provider: {
      kind: 'open_ai_compat',
      base_url: 'http://127.0.0.1:11434/v1',
      model: 'mock-qwen',
      context_window: 32768,
      max_output_tokens: 1024,
    },
    last_seq: 0,
    created_at_ms: 2000,
    updated_at_ms: 2000,
  });

  const host = document.createElement('div');
  document.body.appendChild(host);
  const root = createRoot(host);

  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <SkillsTab agent={bot} />
      </AppRuntimeProvider>,
    );
  });
  await flushUi();

  expect(host.querySelector('[data-testid="skill-version-qa-shell-audit"]')?.textContent).toContain('v1.2.0');
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="skill-revoke-qa-shell-audit"]')!.click();
  });
  expect(revokeSpy).toHaveBeenCalledWith('qa-shell-audit');

  // Create new skill with metadata
  const idInput = host.querySelector<HTMLInputElement>('form input[required]')!;
  const verInput = host.querySelector<HTMLInputElement>('[data-testid="skill-version-input"]')!;
  const jobsInput = host.querySelector<HTMLInputElement>('[data-testid="skill-job-codes-input"]')!;
  const toolsInput = host.querySelector<HTMLInputElement>('[data-testid="skill-required-tools-input"]')!;
  const instrArea = host.querySelector<HTMLTextAreaElement>('form textarea')!;
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
    setter.call(idInput, 'release-check');
    idInput.dispatchEvent(new Event('input', { bubbles: true }));
    setter.call(verInput, '2.0.0');
    verInput.dispatchEvent(new Event('input', { bubbles: true }));
    setter.call(jobsInput, 'dev, release');
    jobsInput.dispatchEvent(new Event('input', { bubbles: true }));
    setter.call(toolsInput, 'read_file, run_shell');
    toolsInput.dispatchEvent(new Event('input', { bubbles: true }));
    const tSetter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!;
    tSetter.call(instrArea, 'Check build status.');
    instrArea.dispatchEvent(new Event('input', { bubbles: true }));
  });
  await act(async () => {
    host.querySelector<HTMLFormElement>('form')!.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
  });
  expect(saveSkillSpy).toHaveBeenCalledWith(
    expect.objectContaining({
      name: 'release-check',
      version: '2.0.0',
      allowed_job_codes: ['dev', 'release'],
      required_tools: ['read_file', 'run_shell'],
    }),
  );

  // BotDetailsPane stale-policy banner
  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={runtime}>
        <BotDetailsPane />
      </AppRuntimeProvider>,
    );
  });
  await flushUi();

  const banner = host.querySelector('[data-testid="stale-tool-policy-banner"]');
  expect(banner).not.toBeNull();
  expect(banner?.textContent).toContain('run_shell');
  await act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="open-new-session-for-tools-btn"]')!.click();
  });
  expect(createSessSpy).toHaveBeenCalledWith({ agentId: bot.id });
  root.unmount();
});

it.each([
  ['zh-CN', '管理任务状态', '验收标准'],
  ['en-US', 'Manage task state', 'acceptance criteria'],
  ['ja-JP', 'タスク状態の管理', '受け入れ条件'],
] as const)('task state permission is localized and selectable in %s', async (locale, label, detail) => {
  stubMinimalDesktop();
  const runtime = new AppRuntime();
  setActiveLocale(locale);
  vi.spyOn(runtime, 'getToolCatalog').mockResolvedValue([{
    ...SAMPLE_CATALOG[0],
    id: 'task_state',
    risk: 'governance',
    group_id: 'orchestration',
    label_key: 'toolsCatalog.tools.task_state.label',
    description_key: 'toolsCatalog.tools.task_state.desc',
  }]);
  vi.spyOn(runtime, 'previewToolProfile').mockImplementation(async req => makePreview(req.allowed_tools));
  const host = document.createElement('div');
  document.body.appendChild(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(
      <AppRuntimeProvider runtime={runtime}>
        <ToolPolicyEditor agentId="agt_rev" initialSelectionMode="explicit" initialAllowedTools={[]}
          testIdPrefix="task" onSave={async () => {}} />
      </AppRuntimeProvider>,
    ));
    await flushUi();
    expect(host.textContent).toContain(label);
    expect(host.textContent).toContain(detail);
    const checkbox = host.querySelector<HTMLInputElement>('[data-testid="task-check-task_state"]')!;
    expect(checkbox.checked).toBe(false);
    await act(async () => checkbox.click());
    expect(checkbox.checked).toBe(true);
  } finally {
    await act(async () => root.unmount());
    setActiveLocale('en-US');
  }
});
