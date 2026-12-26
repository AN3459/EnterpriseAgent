// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  PinnedSharedSpecView,
  RdDepartmentStatusView,
  RdPipelineRunView,
  SessionMeta,
} from '../../shared/ea-types.js';
import { createBotMethods } from '../../shared/desktop-contracts/bots.js';
import { GatewayHttpError } from '../../coordinator/transport/gateway-http.js';
import { createBotHandlers } from '../../main/ipc-handlers/bots.js';
import { enUS } from '../../shared/i18n/locales/en-US.js';
import { jaJP } from '../../shared/i18n/locales/ja-JP.js';
import { zhCN } from '../../shared/i18n/locales/zh-CN.js';
import { AppRuntime, AppRuntimeProvider } from '../app-runtime/index.js';
import { RdPipelineBoard } from '../components/rd-pipeline-board.js';
import { setActiveLocale } from '../i18n/index.js';

const REQ_ANALYST: AgentProfile = {
  id: 'agt_team_req_analyst',
  kind: 'team_bot',
  name: 'Requirements & Impact Analyst',
  handle: 'req-analyst',
  title: 'Principal BA',
  role: 'ba',
  description: 'Codebase-aware requirements analyst.',
  instructions: 'Inspect code first and ask structured clarification questions.',
  avatar_shape: 'circle',
  avatar_color: '#2563a6',
  owner_id: 'usr_alice',
  owner_display_name: 'Alice Chen',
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
  skill_names: ['req-impact-discovery'],
  mcp_server_ids: [],
  allow_bot_collaboration: true,
  allow_collaborator_routines: false,
  approver_ids: ['usr_alice'],
  suggested_prompts: [],
  is_group: false,
  created_at_ms: 1000,
  updated_at_ms: 1000,
};

const ACTIVE_SESSION: SessionMeta = {
  session_id: 'sess_req_01',
  title: 'Bulk Employee Transfer Spec',
  cwd: '/tmp/workspace',
  mode: 'execute',
  security: 'auto_safe',
  provider: {
    kind: 'open_ai_compat',
    base_url: 'http://127.0.0.1:11434/v1',
    model: 'mock-rd',
    context_window: 32768,
    max_output_tokens: 2048,
  },
  agent_id: 'agt_team_req_analyst',
  caller_id: 'usr_alice',
  task_branch: 'bot/dev-engineer/bulk-transfer',
  baseline_sha: '1111222233334444555566667777888899990000',
  last_seq: 12,
  created_at_ms: 1000,
  updated_at_ms: 2000,
};

const PINNED_V1: PinnedSharedSpecView = {
  entry_id: 'shr_spec_bulk_01',
  path: 'shared/specs/bulk-employee-transfer.md',
  version: 1,
  digest: 'abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789',
  byte_size: 640,
  task_id: 'tsk_bulk_transfer_01',
  session_id: 'sess_req_01',
  sections: ['impact_map', 'exception_matrix', 'acceptance_criteria'],
  acceptance_criteria: [
    'Given batch contains disabled department When submitted Then roll back entire batch',
    'Given valid employee list When admin submits Then update memberships atomically',
  ],
  pinned_by: 'usr_alice',
  pinned_at_ms: 5000,
};

const READY_RUN: RdPipelineRunView = {
  pipeline_id: 'rdp_run_01',
  workflow_run_id: 'wfr_rd_01',
  department_id: 'dept_rd_engineering',
  trigger_source: 'gitea_pull_request',
  repo: 'enterprise/core',
  branch: 'bot/dev-engineer/bulk-transfer',
  target_commit_sha: 'fedcba9876543210fedcba9876543210fedcba98',
  pr_number: 42,
  pr_url: 'https://gitea.enterprise.local/enterprise/core/pulls/42',
  pinned_spec: PINNED_V1,
  verdict: 'ready_for_merge',
  workflow_state: 'completed',
  gitea_sync_status: 'synced',
  gitea_review_event: 'APPROVED',
  requester_id: 'usr_alice',
  created_at_ms: 6000,
  updated_at_ms: 7500,
  stages: [
    {
      stage_id: 'spec_pinned',
      job_code: 'ba',
      status: 'passed',
      agent_id: 'agt_team_req_analyst',
      verified_evidence: true,
      summary: 'shared/specs/bulk-employee-transfer.md@v1',
      findings: ['impact_map', 'exception_matrix', 'acceptance_criteria'],
      tokens_used: 0,
      duration_ms: 0,
    },
    {
      stage_id: 'dev_branch',
      job_code: 'dev',
      status: 'passed',
      agent_id: 'agt_team_dev_engineer',
      verified_evidence: true,
      summary: 'bot/dev-engineer/bulk-transfer @ fedcba98',
      findings: [],
      tokens_used: 0,
      duration_ms: 0,
    },
    {
      stage_id: 'qa_gate',
      job_code: 'qa',
      status: 'passed',
      agent_id: 'agt_team_qa_verifier',
      verified_evidence: true,
      summary: 'Independent QA verified all Given/When/Then criteria.',
      findings: ['Pinned v1 spec verified', 'Negative rollback test passed'],
      tokens_used: 420,
      duration_ms: 1200,
    },
    {
      stage_id: 'secops_gate',
      job_code: 'secops',
      status: 'passed',
      agent_id: 'agt_team_secops',
      verified_evidence: true,
      summary: 'Zero reachable critical advisories; RBAC & secret diff clean.',
      findings: [],
      tokens_used: 380,
      duration_ms: 950,
    },
    {
      stage_id: 'merge_verdict',
      job_code: 'gate',
      status: 'passed',
      verified_evidence: true,
      summary: 'ready_for_merge',
      findings: [],
      tokens_used: 800,
      duration_ms: 2150,
    },
  ],
};

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  (globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  setActiveLocale('en-US');
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => {
    root.unmount();
  });
  container.remove();
  vi.restoreAllMocks();
});

it('maintains 100% zh-CN / en-US / ja-JP key and placeholder parity with zero emojis for rdPipeline', () => {
  const enKeys = Object.keys(enUS.rdPipeline).sort();
  const zhKeys = Object.keys(zhCN.rdPipeline).sort();
  const jaKeys = Object.keys(jaJP.rdPipeline).sort();
  expect(zhKeys).toEqual(enKeys);
  expect(jaKeys).toEqual(enKeys);

  const placeholderRe = /\{[a-zA-Z0-9_]+\}/g;
  const emojiRe = /\p{Extended_Pictographic}/u;

  for (const key of enKeys as Array<keyof typeof enUS.rdPipeline>) {
    const enVal = enUS.rdPipeline[key];
    const zhVal = zhCN.rdPipeline[key];
    const jaVal = jaJP.rdPipeline[key];

    expect(enVal.trim().length).toBeGreaterThan(0);
    expect(zhVal.trim().length).toBeGreaterThan(0);
    expect(jaVal.trim().length).toBeGreaterThan(0);

    expect(emojiRe.test(enVal)).toBe(false);
    expect(emojiRe.test(zhVal)).toBe(false);
    expect(emojiRe.test(jaVal)).toBe(false);

    const enVars = (enVal.match(placeholderRe) ?? []).sort();
    const zhVars = (zhVal.match(placeholderRe) ?? []).sort();
    const jaVars = (jaVal.match(placeholderRe) ?? []).sort();
    expect(zhVars).toEqual(enVars);
    expect(jaVars).toEqual(enVars);
  }
});

it('wires main IPC contracts and HTTP handlers for R&D spec pinning, webhook config, and gate runs', async () => {
  const methods = createBotMethods();
  expect(methods.getRdPipelineStatus).toBeDefined();
  expect(methods.bootstrapRdPipeline).toBeDefined();
  expect(methods.publishSessionRdSpec).toBeDefined();
  expect(methods.configureRdWebhook).toBeDefined();
  expect(methods.startRdPipelineRun).toBeDefined();

  const calls: Array<{ method: string; path: string; body?: unknown }> = [];
  const handlers = createBotHandlers({
    coordinator: {
      http: {
        get: async (path: string) => {
          calls.push({ method: 'GET', path });
          return { ready: true };
        },
        post: async (path: string, body: unknown) => {
          calls.push({ method: 'POST', path, body });
          return { ok: true };
        },
        put: async (path: string, body: unknown) => {
          calls.push({ method: 'PUT', path, body });
          return { configured: true };
        },
      },
    },
  } as never);

  await handlers.getRdPipelineStatus({
    departmentId: 'dept_rd_engineering',
    sessionId: 'sess_req_01',
  });
  await handlers.publishSessionRdSpec({
    sessionId: 'sess_req_01',
    slug: 'bulk-employee-transfer',
    content: '# Spec v1',
  });
  await handlers.configureRdWebhook({
    departmentId: 'dept_rd_engineering',
    hmac_secret: 'super_secret_hmac',
    auto_post_pr_review: true,
  });
  await handlers.startRdPipelineRun({
    departmentId: 'dept_rd_engineering',
    repo: 'enterprise/core',
    branch: 'bot/dev-engineer/bulk-transfer',
    spec_path: 'shared/specs/bulk-employee-transfer.md',
    spec_version: 1,
  });

  expect(calls[0]).toEqual({
    method: 'GET',
    path: '/api/rd-pipeline/status?department_id=dept_rd_engineering&session_id=sess_req_01',
  });
  expect(calls[1]?.path).toBe('/api/sessions/sess_req_01/rd-specs/publish');
  expect(calls[2]?.path).toBe('/api/departments/dept_rd_engineering/rd-pipeline/webhook-config');
  expect(calls[3]?.path).toBe('/api/departments/dept_rd_engineering/rd-pipeline/runs');
});

const inactive: RdDepartmentStatusView = {
  ready: false,
  department_id: null,
  workflow_definition_id: '',
  workflow_registered: false,
  webhook_configured: false,
  active_jobs: [],
  pinned_specs: [],
  recent_runs: [],
};

async function showPipeline(
  runtime: Partial<AppRuntime>,
  revisionTrigger = '1',
  departmentId: string | null = null,
  isSystemAdmin = true,
) {
  await act(async () => {
    root.render(
      <AppRuntimeProvider runtime={{ boot: vi.fn(), dispose: vi.fn(), ...runtime } as AppRuntime}>
        <RdPipelineBoard
          activeAgent={REQ_ANALYST}
          activeSession={ACTIVE_SESSION}
          departmentId={departmentId}
          isSystemAdmin={isSystemAdmin}
          canManageDepartment={false}
          revisionTrigger={revisionTrigger}
        />
      </AppRuntimeProvider>,
    );
  });
}

it.each([
  [404, 'unsupported'],
  [405, 'unsupported'],
  [401, 'sign_in'],
  [403, 'forbidden'],
  [503, 'unavailable'],
] as const)('does not offer setup after HTTP %i and only retries the status read', async (code, error) => {
  const get = vi.fn().mockRejectedValueOnce(new GatewayHttpError(code, 'internal detail'))
    .mockResolvedValueOnce(inactive);
  const post = vi.fn();
  const handlers = createBotHandlers({ coordinator: { http: { get, post } } } as never);
  await showPipeline({ getRdPipelineStatus: () => handlers.getRdPipelineStatus({}) });
  expect(container.textContent).toContain(enUS.rdPipeline[error]);
  expect(container.textContent).not.toContain('internal detail');
  expect(container.textContent).not.toContain(enUS.rdPipeline.pipelineUnconfiguredBadge);
  expect(container.querySelector('[data-testid="rd-bootstrap-btn"]')).toBeNull();
  expect(container.querySelector('[data-testid="rd-specs-section"]')).toBeNull();
  await act(async () => {
    container.querySelector<HTMLButtonElement>('[data-testid="rd-status-retry"]')!.click();
  });
  expect(get).toHaveBeenCalledTimes(2);
  expect(post).not.toHaveBeenCalled();
  expect(container.querySelector('[data-testid="rd-bootstrap-btn"]')).not.toBeNull();
});

it('never grants initialization from a malformed status or an old reply', async () => {
  let complete!: (result: RdDepartmentStatusView) => void;
  const slow = new Promise<RdDepartmentStatusView>((resolve) => { complete = resolve; });
  const get = vi.fn().mockReturnValueOnce(slow).mockResolvedValueOnce({ ready: false });
  const handlers = createBotHandlers({ coordinator: { http: { get } } } as never);
  const runtime = { getRdPipelineStatus: () => handlers.getRdPipelineStatus({}) };
  await showPipeline(runtime);
  expect(container.textContent).toContain(enUS.rdPipeline.checking);
  expect(container.querySelector('[data-testid="rd-bootstrap-btn"]')).toBeNull();
  await showPipeline(runtime, '2');
  await act(async () => { complete(inactive); });
  expect(container.textContent).toContain(enUS.rdPipeline.unavailable);
  expect(container.querySelector('[data-testid="rd-bootstrap-btn"]')).toBeNull();
});

it('surfaces a missing bootstrap route and avoids a second mutation when checking again', async () => {
  const get = vi.fn().mockResolvedValue(inactive);
  const post = vi.fn().mockRejectedValue(new GatewayHttpError(404, ''));
  const handlers = createBotHandlers({ coordinator: { http: { get, post } } } as never);
  await showPipeline({
    getRdPipelineStatus: () => handlers.getRdPipelineStatus({}),
    bootstrapRdPipeline: () => handlers.bootstrapRdPipeline({}),
  });
  await act(async () => {
    container.querySelector<HTMLButtonElement>('[data-testid="rd-bootstrap-btn"]')!.click();
  });
  expect(container.textContent).toContain(enUS.rdPipeline.unsupported);
  await act(async () => {
    container.querySelector<HTMLButtonElement>('[data-testid="rd-status-retry"]')!.click();
  });
  expect(post).toHaveBeenCalledTimes(1);
  expect(get).toHaveBeenCalledTimes(2);
});

it('distinguishes missing role bindings from missing workflow registration', async () => {
  const scope = { ...inactive, department_id: 'existing' };
  const getRdPipelineStatus = vi.fn().mockResolvedValue(scope);
  await showPipeline({ getRdPipelineStatus }, '1', 'existing', false);
  expect(container.querySelector('[data-testid="rd-bootstrap-btn"]')).toBeNull();
  await showPipeline({ getRdPipelineStatus }, '2', 'existing');
  expect(container.textContent).toContain(enUS.rdPipeline.registerHint);
  getRdPipelineStatus.mockResolvedValue({ ...scope, workflow_registered: true, active_jobs: ['dev'] });
  await showPipeline({ getRdPipelineStatus }, '3', 'existing');
  expect(container.textContent).toContain(enUS.rdPipeline.jobsMissingHint);
  expect(container.querySelector('[data-testid="rd-bootstrap-btn"]')).toBeNull();
});

it('renders uninitialized bootstrap state, pins shared/specs/* version, triggers gate run, and switches 3 locales cleanly', async () => {
  let currentStatus: RdDepartmentStatusView = {
    ready: false,
    department_id: null,
    department_name: null,
    workflow_definition_id: '',
    workflow_registered: false,
    webhook_configured: false,
    active_jobs: [],
    pinned_specs: [],
    recent_runs: [],
  };

  const bootstrapSpy = vi.fn(async () => {
    currentStatus = {
      ready: true,
      department_id: 'dept_rd_engineering',
      department_name: 'R&D Engineering',
      workflow_definition_id: 'rd_branch_delivery_gate__dept_rd_engineering',
      workflow_registered: true,
      webhook_configured: true,
      active_jobs: ['ba', 'dev', 'qa', 'secops', 'sre'],
      pinned_specs: [],
      recent_runs: [],
    };
    return currentStatus;
  });

  const pinSpecSpy = vi.fn(async () => {
    currentStatus = {
      ...currentStatus,
      pinned_specs: [PINNED_V1],
    };
    return PINNED_V1;
  });

  const startGateSpy = vi.fn(async () => {
    currentStatus = {
      ...currentStatus,
      recent_runs: [READY_RUN],
    };
    return READY_RUN;
  });

  const fakeRuntime = {
    boot: vi.fn(async () => {}),
    dispose: vi.fn(),
    getRdPipelineStatus: vi.fn(async () => currentStatus),
    bootstrapRdPipeline: bootstrapSpy,
    publishSessionRdSpec: pinSpecSpy,
    startRdPipelineRun: startGateSpy,
    configureRdWebhook: vi.fn(),
    readSharedArtifactVersion: vi.fn(),
    setError: vi.fn(),
  } as unknown as AppRuntime;

  const renderBoard = async () => {
    await act(async () => {
      root.render(
        <AppRuntimeProvider runtime={fakeRuntime}>
          <RdPipelineBoard
            activeAgent={REQ_ANALYST}
            activeSession={ACTIVE_SESSION}
            latestAssistantText="# Spec\n## Impact Map\n- admin_routes.rs\n## Exception Matrix\n- 409 rollback\n## Acceptance Criteria\n- Given conflict When imported Then rollback"
            departmentId={currentStatus.department_id}
            isSystemAdmin={true}
            canManageDepartment={true}
            revisionTrigger="1:1:1"
          />
        </AppRuntimeProvider>,
      );
    });
  };

  await renderBoard();
  expect(container.querySelector('[data-testid="rd-bootstrap-btn"]')).not.toBeNull();

  // 1. Click Bootstrap Standard R&D Pipeline
  await act(async () => {
    (container.querySelector('[data-testid="rd-bootstrap-btn"]') as HTMLButtonElement).click();
  });
  expect(bootstrapSpy).toHaveBeenCalledTimes(1);
  expect(
    container.querySelector('[data-testid="rd-pipeline-ready-pill"]')?.getAttribute('data-ready'),
  ).toBe('true');

  // 2. Pin finalized spec to shared/specs/*
  await act(async () => {
    (container.querySelector('[data-testid="rd-pin-spec-btn"]') as HTMLButtonElement).click();
  });
  expect(pinSpecSpy).toHaveBeenCalledTimes(1);
  expect(
    container.querySelector('[data-testid="rd-spec-item-shr_spec_bulk_01-v1"]')?.textContent,
  ).toContain('shared/specs/bulk-employee-transfer.md');
  expect(
    container.querySelector('[data-testid="rd-spec-task-shr_spec_bulk_01"]')?.textContent,
  ).toContain('tsk_bulk_t');

  // 3. Trigger Isolated Branch -> Independent QA -> SecOps Gate
  await act(async () => {
    (container.querySelector('[data-testid="rd-run-gate-btn"]') as HTMLButtonElement).click();
  });
  expect(startGateSpy).toHaveBeenCalledWith(
    expect.objectContaining({
      departmentId: 'dept_rd_engineering',
      branch: 'bot/dev-engineer/bulk-transfer',
      spec_entry_id: 'shr_spec_bulk_01',
      spec_path: 'shared/specs/bulk-employee-transfer.md',
      spec_version: 1,
    }),
  );

  expect(container.querySelector('[data-testid="rd-verdict-rdp_run_01"]')?.textContent).toBe(
    enUS.rdPipeline.verdictReadyForMerge,
  );
  expect(container.querySelector('[data-testid="rd-gitea-review-rdp_run_01"]')?.textContent).toContain(
    'APPROVED',
  );
  expect(
    container
      .querySelector('[data-testid="rd-stage-rdp_run_01-qa_gate"]')
      ?.getAttribute('data-stage-status'),
  ).toBe('passed');
  expect(
    container
      .querySelector('[data-testid="rd-stage-rdp_run_01-secops_gate"]')
      ?.getAttribute('data-stage-status'),
  ).toBe('passed');

  // 4. Live locale switch to zh-CN and ja-JP updates every visible label cleanly
  await act(async () => {
    setActiveLocale('zh-CN');
  });
  expect(container.querySelector('[data-testid="rd-verdict-rdp_run_01"]')?.textContent).toBe(
    zhCN.rdPipeline.verdictReadyForMerge,
  );
  expect(container.textContent).toContain(zhCN.rdPipeline.boardTitle);

  await act(async () => {
    setActiveLocale('ja-JP');
  });
  expect(container.querySelector('[data-testid="rd-verdict-rdp_run_01"]')?.textContent).toBe(
    jaJP.rdPipeline.verdictReadyForMerge,
  );
  expect(container.textContent).toContain(jaJP.rdPipeline.boardTitle);
});
