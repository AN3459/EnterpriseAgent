// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  BotCollabPolicyView,
  BotConversationDetailView,
  BotConversationView,
  DepartmentView,
  PrincipalRecord,
  SessionMeta,
  SharedEntryView,
  SharedReadResponse,
} from '../../shared/ea-types.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { setActiveLocale } from '../i18n/index.js';
import { enUS } from '../../shared/i18n/locales/en-US.js';
import { zhCN } from '../../shared/i18n/locales/zh-CN.js';
import { jaJP } from '../../shared/i18n/locales/ja-JP.js';
import { BotDeliveryReceipt, receiptLabel } from '../components/bot-delivery-receipt.js';
import { t } from '../i18n/index.js';
import { BotDetailsPane } from '../views/bot-details-pane.js';
import { AdminConsolePanel } from '../views/modals/admin-console-panel.js';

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

const DEV_BOT: AgentProfile = {
  id: 'agt_dev_e',
  kind: 'team_bot',
  name: 'Dev Bot',
  handle: 'dev_bot_e',
  title: 'Engineer',
  role: 'Software Engineer',
  description: 'Builds cleanly.',
  instructions: 'Build cleanly.',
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
  updated_at_ms: 1,
};

const DEPT_ENG: DepartmentView = {
  id: 'dept_eng',
  name: 'Engineering',
  owner_principal_id: 'usr_alice',
  leader_agent_id: 'agt_dev_e',
  status: 'active',
  revision: 3,
  can_manage: true,
  members: [{ principal_id: 'usr_alice', role: 'admin', status: 'active', is_primary: true }],
  bots: [
    { agent_id: 'agt_dev_e', job_code: 'dev', status: 'active', is_leader: true },
    { agent_id: 'agt_qa_e', job_code: 'qa', status: 'active', is_leader: false },
  ],
};

const SAMPLE_SESSION: SessionMeta = {
  session_id: 'sess_stage_e_1',
  title: 'Dev EA-142',
  cwd: '/var/ea/dept_eng/dev',
  mode: 'execute',
  security: 'full_auto',
  provider: {
    kind: 'open_ai_compat',
    base_url: 'http://localhost:8000',
    model: 'qwen',
    api_key: '',
    context_window: 32768,
    max_output_tokens: 4096,
  },
  created_at_ms: 1,
  updated_at_ms: 2,
  last_seq: 1,
  agent_id: 'agt_dev_e',
  agent_kind: 'team_bot',
  caller_id: 'usr_alice',
  department_id: 'dept_eng',
  workspace_kind: 'managed_git_repo',
  git_initialized: true,
};

const SAMPLE_CONV: BotConversationView = {
  conversation_id: 'bconv_ea142',
  department_id: 'dept_eng',
  title: 'EA-142 Dev <-> QA',
  status: 'open',
  next_seq: 5,
  members: [
    { agent_id: 'agt_dev_e', job_code: 'dev', role: 'initiator', joined_at_ms: 10, visible_from_seq: 1 },
    { agent_id: 'agt_qa_e', job_code: 'qa', role: 'participant', joined_at_ms: 11, visible_from_seq: 1 },
  ],
  message_count: 4,
  budget_used: 4,
  budget_limit: 16,
  created_at_ms: 10,
  updated_at_ms: 40,
};

const SAMPLE_DETAIL: BotConversationDetailView = {
  conversation: SAMPLE_CONV,
  messages: [
    {
      message_id: 'bmsg_1',
      conversation_id: 'bconv_ea142',
      seq: 1,
      sender_type: 'bot',
      sender_id: 'agt_dev_e',
      sender_job_code: 'dev',
      kind: 'notice',
      body: 'Shared acceptance v3 ready for review.',
      artifacts: [
        {
          entry_id: 'shr_spec_1',
          path: 'shared/EA-142/spec/acceptance.md',
          version: 3,
          digest: 'abcdef1234567890abcdef1234567890',
          byte_size: 42,
        },
      ],
      status: 'persisted',
      created_at_ms: 10,
    },
  ],
  deliveries: [
    {
      delivery_id: 'bdel_failed_1',
      message_id: 'bmsg_1',
      conversation_id: 'bconv_ea142',
      target_agent_id: 'agt_qa_e',
      target_job_code: 'qa',
      status: 'needs_human_review',
      attempts: 1,
      max_attempts: 3,
      lease_epoch: 1,
      can_retry: true,
      last_error: 'target_bot_archived',
      created_at_ms: 10,
      updated_at_ms: 20,
    },
  ],
};

const SAMPLE_SHARED: SharedEntryView = {
  entry_id: 'shr_spec_1',
  department_id: 'dept_eng',
  logical_path: 'shared/EA-142/spec/acceptance.md',
  latest_version: 4,
  latest_digest: 'feedface1234567890abcdef12345678',
  byte_size: 64,
  publisher_id: 'agt_dev_e',
  revoked: false,
  created_at_ms: 10,
  updated_at_ms: 30,
};

const SAMPLE_SHARED_READ: SharedReadResponse = {
  entry_id: 'shr_spec_1',
  logical_path: 'shared/EA-142/spec/acceptance.md',
  version: 4,
  digest: 'feedface1234567890abcdef12345678',
  byte_size: 64,
  content: 'v4: EMP-XXXX strict case enforcement',
  truncated: false,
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
      getBotSoulDoc: async () => ({ agent_id: 'agt_dev_e', kind: 'soul', markdown: '', revision: 1, editable: true }),
      getBotMemoryDoc: async () => ({ agent_id: 'agt_dev_e', kind: 'memory', markdown: '', revision: 1, editable: true }),
      listAgentConnectors: async () => ({ connectors: [] }),
      listAgentWork: async () => ({ queue: null, routines: [] }),
    },
    openCoordinatorChannel: () => ({ port1: null }),
  });
}

it('stage E i18n keys match across en-US, zh-CN, and ja-JP with zero emoji', () => {
  const emojiRegex = /\p{Extended_Pictographic}/u;
  const placeholders = (s: string) => [...s.matchAll(/\{[a-zA-Z0-9_]+\}/g)].map((m) => m[0]).sort();

  const enCollab = enUS.botCollab;
  const zhCollab = zhCN.botCollab;
  const jaCollab = jaJP.botCollab;
  expect(Object.keys(zhCollab).sort()).toEqual(Object.keys(enCollab).sort());
  expect(Object.keys(jaCollab).sort()).toEqual(Object.keys(enCollab).sort());
  for (const [k, enVal] of Object.entries(enCollab)) {
    const zVal = (zhCollab as Record<string, string>)[k];
    const jVal = (jaCollab as Record<string, string>)[k];
    expect(placeholders(zVal)).toEqual(placeholders(enVal));
    expect(placeholders(jVal)).toEqual(placeholders(enVal));
    expect(emojiRegex.test(enVal)).toBe(false);
    expect(emojiRegex.test(zVal)).toBe(false);
    expect(emojiRegex.test(jVal)).toBe(false);
  }

  for (const toolId of [
    'bot_message_send',
    'bot_message_reply',
    'bot_thread_read',
    'shared_publish',
    'shared_list',
    'shared_read',
  ] as const) {
    for (const loc of [enUS, zhCN, jaJP]) {
      const item = loc.toolsCatalog.tools[toolId];
      expect(item.label.length).toBeGreaterThan(2);
      expect(item.desc.length).toBeGreaterThan(4);
      expect(emojiRegex.test(item.label)).toBe(false);
      expect(emojiRegex.test(item.desc)).toBe(false);
    }
  }
});

it('AdminConsolePanel loads and saves Cross-Bot Collaboration Matrix policies', async () => {
  setActiveLocale('en-US');
  stubDesktopGlobals();
  const runtime = new AppRuntime();
  const policies: BotCollabPolicyView[] = [
    {
      department_id: 'dept_eng',
      source_job_code: 'dev',
      target_job_code: 'qa',
      allowed: true,
      allow_service_trigger: true,
      max_turns_per_task: 16,
      max_depth: 6,
      max_fanout: 1,
      max_tokens_per_task: 5000,
      updated_at_ms: 100,
      updated_by: 'usr_alice',
    },
  ];
  const updateSpy = vi.fn(async (_deptId, next, _etag) => ({ etag: '"2"', mode: 'observe', policies: [
    {
      department_id: 'dept_eng',
      ...next[0],
      updated_at_ms: 200,
      updated_by: 'usr_alice',
    },
  ] }));
  runtime.listCollabPolicies = async () => ({ policies, etag: '"1"', mode: 'observe' });
  (runtime as unknown as { updateCollabPolicies: typeof updateSpy }).updateCollabPolicies = updateSpy;
  (runtime as unknown as { listProjectRoots: () => Promise<never[]> }).listProjectRoots = async () => [];
  (runtime as unknown as { listDepartmentProjects: () => Promise<never[]> }).listDepartmentProjects =
    async () => [];

  runtime.appStore.update((prev) => ({
    ...prev,
    authSession: {
      session_token: 'tok',
      principal: ALICE,
      capabilities: {
        can_configure_system: true,
        can_manage_team_bots: true,
        can_manage_skills: true,
        managed_team_bot_ids: ['agt_dev_e'],
      },
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 2,
      source: 'test',
    },
    departments: [DEPT_ENG],
    principals: [ALICE],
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

  const deptTab = Array.from(host.querySelectorAll('button')).find((b) =>
    b.textContent?.includes('Departments'),
  );
  await act(async () => {
    deptTab?.click();
  });

  const govBtn = host.querySelector('[data-testid="dept-gov-toggle-dept_eng"]') as HTMLButtonElement;
  expect(govBtn).not.toBeNull();
  await act(async () => {
    govBtn.click();
  });

  expect(host.querySelector('[data-testid="dept-collab-matrix-dept_eng"]')).not.toBeNull();
  expect(host.querySelector('[data-testid="collab-policy-row-dev-qa"]')).not.toBeNull();

  const turnsInput = host.querySelector(
    '[data-testid="collab-turns-input-dept_eng"]',
  ) as HTMLInputElement;
  await act(async () => {
    const desc = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value');
    desc?.set?.call(turnsInput, '24');
    turnsInput.dispatchEvent(new Event('input', { bubbles: true }));
    turnsInput.dispatchEvent(new Event('change', { bubbles: true }));
  });

  const saveBtn = host.querySelector(
    '[data-testid="collab-policy-save-btn-dept_eng"]',
  ) as HTMLButtonElement;
  await act(async () => {
    saveBtn.click();
  });

  expect(updateSpy).toHaveBeenCalledTimes(1);
  expect(updateSpy.mock.calls[0]?.[0]).toBe('dept_eng');
  expect(updateSpy.mock.calls[0]?.[2]).toBe('"1"');
  expect(updateSpy.mock.calls[0]?.[1]?.[0]).toMatchObject({ max_fanout: 1, max_tokens_per_task: 5000 });
  expect(updateSpy.mock.calls[0]?.[1]?.[0]?.max_turns_per_task).toBe(24);
  expect(host.querySelector('[data-testid="collab-policy-saved-dept_eng"]')).not.toBeNull();
  updateSpy.mockRejectedValueOnce(new Error('HTTP 412'));
  runtime.listCollabPolicies = async () => ({
    policies: [{ ...policies[0]!, max_turns_per_task: 7 }], etag: '"3"', mode: 'enforce',
  });
  await act(async () => saveBtn.click());
  expect(host.querySelector('[data-testid="dept-collab-matrix-dept_eng"] [role="alert"]')?.textContent).toContain('policy changed');
  expect((host.querySelector('[data-testid="collab-turns-input-dept_eng"]') as HTMLInputElement).value).toBe('24');
  await act(async () => saveBtn.click());
  expect(updateSpy.mock.calls[2]?.[2]).toBe('"3"');
  runtime.listCollabPolicies = async () => ({ policies, etag: null, mode: null });
  await act(async () => { window.dispatchEvent(new Event('online')); });
  expect(host.querySelector('[data-testid="collab-policy-save-btn-dept_eng"]')).toBeNull();
  expect(host.querySelector('[data-testid="collab-policy-row-dev-qa"]')).not.toBeNull();

  await act(async () => root.unmount());
});

it('BotDetailsPane renders collab threads, delivery retry, shared preview, and revoke', async () => {
  setActiveLocale('en-US');
  stubDesktopGlobals();
  const runtime = new AppRuntime();
  const retrySpy = vi.fn(async () => ({ delivery_id: 'bdel_failed_1', status: 'queued' }));
  const escalateSpy = vi.fn(async () => ({ conversation_id: 'bconv_ea142', status: 'escalated' }));
  const revokeSpy = vi.fn(async () => ({ entry_id: 'shr_spec_1', revoked: true }));
  (runtime as unknown as { listBotConversations: () => Promise<BotConversationView[]> }).listBotConversations =
    async () => [SAMPLE_CONV];
  (runtime as unknown as { getBotConversation: () => Promise<BotConversationDetailView> }).getBotConversation =
    async () => SAMPLE_DETAIL;
  (runtime as unknown as { retryBotDelivery: typeof retrySpy }).retryBotDelivery = retrySpy;
  (runtime as unknown as { escalateBotConversation: typeof escalateSpy }).escalateBotConversation = escalateSpy;
  (runtime as unknown as { listSharedArtifacts: () => Promise<SharedEntryView[]> }).listSharedArtifacts =
    async () => [SAMPLE_SHARED];
  (runtime as unknown as { readSharedArtifactVersion: () => Promise<SharedReadResponse> }).readSharedArtifactVersion =
    async (_id?:string,version?:number) => version===3 ? {...SAMPLE_SHARED_READ,content:'old version'} : SAMPLE_SHARED_READ;
  const publish = vi.spyOn(runtime,'publishSharedArtifact').mockResolvedValue({
    entry_id:'other',version:1,path:'shared/note.md',digest:'000',byte_size:4,
  });
  (runtime as unknown as { revokeSharedArtifact: typeof revokeSpy }).revokeSharedArtifact = revokeSpy;
  (runtime as unknown as { listDepartmentProjects: () => Promise<never[]> }).listDepartmentProjects =
    async () => [];

  runtime.appStore.update((prev) => ({
    ...prev,
    authSession: {
      session_token: 'tok',
      principal: ALICE,
      capabilities: {
        can_configure_system: true,
        can_manage_team_bots: true,
        can_manage_skills: true,
        managed_team_bot_ids: ['agt_dev_e'],
      },
      remember_me: false,
      issued_at_ms: 1,
      expires_at_ms: 2,
      source: 'test',
    },
    departments: [DEPT_ENG],
    principals: [ALICE],
    agents: [DEV_BOT],
    sessions: [SAMPLE_SESSION],
    selectedAgentId: 'agt_dev_e',
    selectedSessionId: 'sess_stage_e_1',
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

  const threadRow = host.querySelector('[data-testid="bot-collab-thread-bconv_ea142"]') as HTMLElement;
  expect(threadRow).not.toBeNull();
  await act(async () => {
    threadRow.click();
  });

  expect(host.querySelector('[data-testid="bot-collab-detail-bconv_ea142"]')).not.toBeNull();
  const retryBtn = host.querySelector('[data-testid="bot-collab-retry-bdel_failed_1"]') as HTMLButtonElement;
  expect(retryBtn).not.toBeNull();
  await act(async () => {
    retryBtn.click();
  });
  expect(retrySpy).toHaveBeenCalledWith('bdel_failed_1', 'sess_stage_e_1');

  await act(async () => host.querySelector<HTMLButtonElement>('[data-testid="diff-shr_spec_1"]')!.click());
  expect(host.querySelector('.sand-diff')?.textContent).toContain('- old version');
  expect(host.querySelector('.sand-diff')?.textContent).toContain('+ v4: EMP-XXXX');
  for(const [tag,value] of [['input','shared/note.md'],['textarea','note']]) {
    const el=host.querySelector('[data-testid="bot-shared-deliverables-card"] '+tag)!;
    await act(async()=>{
      Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el),'value')!.set!.call(el,value);
      el.dispatchEvent(new Event('input',{bubbles:true}));
    });
  }
  await act(async()=>host.querySelector<HTMLButtonElement>('[data-testid="publish-shared"]')!.click());
  expect(publish).toHaveBeenCalledWith({session_id:'sess_stage_e_1',logical_path:'shared/note.md',content:'note',expected_version:0});

  const previewBtn = host.querySelector('[data-testid="shared-preview-btn-shr_spec_1"]') as HTMLButtonElement;
  await act(async () => {
    previewBtn.click();
  });
  const previewPanel = host.querySelector('[data-testid="shared-preview-panel-shr_spec_1"]');
  expect(previewPanel?.textContent).toContain('v4: EMP-XXXX strict case enforcement');

  const revokeBtn = host.querySelector('[data-testid="shared-revoke-btn-shr_spec_1"]') as HTMLButtonElement;
  await act(async () => {
    revokeBtn.click();
  });
  expect(revokeSpy).toHaveBeenCalledWith('shr_spec_1', { reason: 'revoked in UI', session_id: 'sess_stage_e_1' });

  // A late refresh cannot resurrect a receipt after a newer denial.
  let finish!: (v: BotConversationDetailView) => void;
  const delayed = new Promise<BotConversationDetailView>((resolve) => { finish = resolve; });
  vi.spyOn(runtime, 'getBotConversation')
    .mockImplementationOnce(() => delayed)
    .mockRejectedValueOnce(new Error('403'));
  const refresh = host.querySelector<HTMLButtonElement>('[data-testid="bot-collab-refresh-btn"]')!;
  await act(async () => refresh.click());
  await act(async () => refresh.click());
  await act(async () => finish(SAMPLE_DETAIL));
  expect(host.querySelector('[data-testid="bot-collab-detail-bconv_ea142"]')).toBeNull();

  await act(async () => root.unmount());
});

it('preserves session scope and version through the shared artifact IPC edge', async () => {
  const { createBotHandlers } = await import('../../main/ipc-handlers/bots.js');
  const http = { get: vi.fn(), post: vi.fn() };
  const handlers = createBotHandlers({ coordinator: { http } } as never);
  const body = { session_id: 'sess-a', logical_path: 'shared/report.md', expected_version: 2, content: 'new' };
  await handlers.publishSharedArtifact(body);
  expect(http.post).toHaveBeenCalledWith('/api/shared-artifacts/publish', body);
  await handlers.readSharedArtifactVersion({ entryId: 'file', version: 2, session_id: 'sess-a' });
  expect(http.get).toHaveBeenCalledWith('/api/shared-artifacts/file/versions/2?session_id=sess-a');
  await handlers.listSharedArtifacts({ session_id: 'sess-b' });
  expect(http.get).toHaveBeenCalledWith('/api/shared-artifacts?session_id=sess-b');
});

it('compares versions without dropping blank lines or duplicating common context', async () => {
  const { lineChanges } = await import('../components/delivery-controls.js');
  expect(lineChanges('a\n\nb','a\nx\nb')).toEqual(['- ', '+ x']);
  expect(lineChanges('a','a\n')).toEqual(['+ ']);
  expect(lineChanges('a','a')).toEqual([]);
});

it('keeps delivery, execution and verification distinct and requires affirmative retry authority', async () => {
  stubDesktopGlobals();
  const host = document.createElement('div');
  const root = createRoot(host);
  for (const [locale, bundle] of [['en-US', enUS], ['ja-JP', jaJP], ['zh-CN', zhCN]] as const) {
    for (const can_retry of [undefined, false]) {
      await act(async () => {
        setActiveLocale(locale);
        root.render(<BotDeliveryReceipt busy={false} onRetry={vi.fn()} receipt={{
          ...SAMPLE_DETAIL.deliveries[0], status: 'completed', run_state: 'needs_review',
          verification_status: 'needs_review', reason_code: 'missing_verification', can_retry,
        }} />);
      });
      expect(host.querySelector('button')).toBeNull();
      expect(host.textContent).toContain(bundle.botCollab.receipt_completed);
      expect(host.textContent).toContain(bundle.botCollab.receipt_missing_verification);
      expect(receiptLabel(t, 'internal_only')).toBe(bundle.botCollab.receipt_unknown);
    }
  }
  await act(async () => root.unmount());
  setActiveLocale('en-US');
});
