// @vitest-environment happy-dom
import React, { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { GatewayHttpClient } from '../../coordinator/transport/gateway-http.js';
import { createBotHandlers } from '../../main/ipc-handlers/bots.js';
import type { MainHandlerHost } from '../../main/ipc-handlers/types.js';
import type {
  AgentConnectorsResult,
  McpPresetTemplate,
  McpServerStatus,
} from '../../shared/ea-types.js';
import { SUPPORTED_LOCALES, createTranslator } from '../../shared/i18n/index.js';
import { parseAppRoute } from '../../shared/link-registry/index.js';
import { setActiveLocale } from '../i18n/index.js';
import {
  createEmptyTranscriptState,
  localizeApproval,
  reduceSessionEvent,
} from '../transcript-store/index.js';
import { ConnectorsPanel } from '../views/tabs/connectors-tab.js';

const filesystem: McpPresetTemplate = {
  id: 'filesystem',
  icon: 'folder',
  audience: 'both',
  transport: 'stdio',
  title_key: 'connectors.filesystem',
  description_key: 'connectors.filesystemDescription',
  command: 'npx',
  args: ['-y', '@modelcontextprotocol/server-filesystem', '{directory}'],
  fields: [{ name: 'directory', label_key: 'connectors.directory', secret: false, required: true }],
};

const slack: McpPresetTemplate = {
  id: 'slack',
  icon: 'message-square',
  audience: 'both',
  transport: 'stdio',
  title_key: 'connectors.slack',
  description_key: 'connectors.slackDescription',
  command: 'npx',
  args: ['-y', '@modelcontextprotocol/server-slack'],
  fields: [
    { name: 'SLACK_BOT_TOKEN', label_key: 'connectors.token', secret: true, required: true },
    { name: 'SLACK_TEAM_ID', label_key: 'connectors.workspaceId', secret: false, required: true },
  ],
};

const outlook: McpServerStatus = {
  connected: true,
  tools: [],
  server: {
    id: 'mail',
    name: 'outlook',
    enabled: true,
    created_at_ms: 0,
    account_identity: 'bob@enterprise.local',
    spec: {
      transport: 'builtin_outlook',
      pub_auth: {
        mode: 'delegated_oauth',
        tenant_id: 'common',
        client_id: 'app-123',
        access_token: '••••••••A123',
      },
      require_write_approval: true,
    },
  },
};
const gitea: McpServerStatus = {
  connected: true,
  tools: [],
  server: {
    id: 'code',
    name: 'gitea',
    enabled: true,
    created_at_ms: 0,
    account_identity: '@sec-fixer-bot',
    spec: {
      transport: 'builtin_gitea',
      base_url: 'https://forge.example.test',
      access_token: '••••••••1234',
      default_owner: 'secops',
      require_write_approval: true,
    },
  },
};

function mocks() {
  return {
    listAgentConnectors: vi.fn(async () => ({ can_configure: true, connectors: [] })),
    listMcpPresets: vi.fn(async () => [filesystem, slack]),
    checkMcpRuntimes: vi.fn(async () => [{ name: 'npx', available: true, version: '11.0.0' }]),
    parseMcpSnippet: vi.fn(async () => ({
      servers: [
        {
          name: 'docs',
          spec: {
            transport: 'stdio' as const,
            command: 'npx',
            args: ['-y', 'demo'],
            env: { API_TOKEN: '••••••••0123' },
          },
          draft_id: 'draft-1',
          sensitive_fields: ['env.API_TOKEN'],
        },
      ],
    })),
    upsertAgentConnector: vi.fn(
      async (
        _args: Parameters<
          React.ComponentProps<typeof ConnectorsPanel>['api']['upsertAgentConnector']
        >[0],
      ) => gitea,
    ),
    deleteAgentConnector: vi.fn(async () => ({ deleted: true })),
    testAgentConnector: vi.fn(async () => ({ status: gitea, latency_ms: 12 })),
    startOutlookDeviceCode: vi.fn(
      async (
        _args: Parameters<
          React.ComponentProps<typeof ConnectorsPanel>['api']['startOutlookDeviceCode']
        >[0],
      ) => ({
        challenge_id: 'auth-1',
        interval: 1,
        expires_in: 60,
        user_code: 'ABCD-EFGH',
        verification_uri: 'https://microsoft.com/devicelogin',
      }),
    ),
    pollOutlookDeviceCode: vi.fn(async () => ({ state: 'authorized' as const, status: outlook })),
    openExternal: vi.fn(async () => true),
  };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  setActiveLocale('en-US');
  container = document.createElement('div');
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
});

async function mount(team: boolean, result: AgentConnectorsResult, api = mocks()) {
  const refresh = vi.fn();
  await act(async () =>
    root.render(
      <ConnectorsPanel
        agentId={team ? 'team-test' : 'bob-boro'}
        result={result}
        api={api}
        refresh={refresh}
        team={team}
      />,
    ),
  );
  return { api, refresh };
}

async function click(label: string) {
  const button = [...container.querySelectorAll('button')].find(
    (node) => node.textContent?.trim() === label,
  );
  expect(button, `button ${label}`).toBeDefined();
  await act(async () => button?.click());
}

function field(label: string): HTMLInputElement | HTMLTextAreaElement {
  const element = [...container.querySelectorAll('label')].find(
    (node) => node.textContent?.trim() === label,
  );
  const input = element?.querySelector('input, textarea') as
    HTMLInputElement | HTMLTextAreaElement | undefined;
  expect(input, `field ${label}`).toBeDefined();
  return input!;
}

async function type(label: string, value: string) {
  const input = field(label);
  const setter = Object.getOwnPropertyDescriptor(
    input instanceof HTMLInputElement ? HTMLInputElement.prototype : HTMLTextAreaElement.prototype,
    'value',
  )?.set;
  await act(async () => {
    setter?.call(input, value);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

it('explains a missing daemon endpoint and lets the user retry without reopening the tab', async () => {
  const http = new GatewayHttpClient({
    getBaseUrl: () => 'http://127.0.0.1:9800',
    getAuthToken: () => '',
    getPrincipalId: () => 'usr_bob',
  });
  const handlers = createBotHandlers({ coordinator: { http } } as MainHandlerHost);
  const fetch = vi
    .spyOn(globalThis, 'fetch')
    .mockResolvedValueOnce(new Response(null, { status: 404 }));
  let result;
  try {
    result = await handlers.listAgentConnectors({ agentId: 'bob-boro' });
    expect(fetch).toHaveBeenCalledWith(
      'http://127.0.0.1:9800/api/agents/bob-boro/connectors',
      expect.anything(),
    );
  } finally {
    fetch.mockRestore();
  }
  const { api, refresh } = await mount(false, result);
  expect(container.querySelector('[role="alert"]')?.textContent).toContain(
    'Check that the daemon is up to date',
  );
  expect(api.listMcpPresets).not.toHaveBeenCalled();
  await click('Retry');
  expect(refresh).toHaveBeenCalledOnce();
  for (const locale of SUPPORTED_LOCALES) {
    const t = createTranslator(locale);
    expect(t('connectors.endpointMissing')).not.toBe('connectors.endpointMissing');
    expect(t('connectors.retry')).not.toBe('connectors.retry');
  }
});

describe('Agent connector panel', () => {
  it('lets a personal Boro owner authorize Outlook using the Microsoft device flow', async () => {
    vi.useFakeTimers();
    const { api, refresh } = await mount(false, { can_configure: true, connectors: [] });
    expect(container.textContent).toContain('Only your personal Boro');
    await click('Configure');
    await type('Client ID', 'app-123');
    await click('Get sign-in code');
    expect(api.startOutlookDeviceCode).toHaveBeenCalledWith(
      expect.objectContaining({
        agentId: 'bob-boro',
        client_id: 'app-123',
        tenant_id: 'common',
      }),
    );
    expect(container.textContent).toContain('ABCD-EFGH');
    await click('Open Microsoft sign-in');
    expect(api.openExternal).toHaveBeenCalledWith({ url: 'https://microsoft.com/devicelogin' });
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    expect(api.pollOutlookDeviceCode).toHaveBeenCalledWith({
      agentId: 'bob-boro',
      challenge_id: 'auth-1',
    });
    expect(refresh).toHaveBeenCalledOnce();
    expect(container.textContent).toContain('Connected');
  });

  it('generates the preset command and imports redacted JSON into editable fields', async () => {
    const { api } = await mount(false, { can_configure: true, connectors: [] });
    expect(container.textContent).not.toContain('Filesystem');
    const preset = container.querySelector<HTMLButtonElement>('button:has(img[data-brand="slack"])');
    expect(preset).not.toBeNull();
    await act(async () => preset?.click());
    await type('Access token', 'fake-test-token');
    await type('Workspace ID', 'test-workspace');
    await click('Add connection');
    expect(api.upsertAgentConnector).toHaveBeenCalledWith(
      expect.objectContaining({
        name: 'slack',
        spec: {
          transport: 'stdio',
          command: 'npx',
          args: ['-y', '@modelcontextprotocol/server-slack'],
          env: { SLACK_BOT_TOKEN: 'fake-test-token', SLACK_TEAM_ID: 'test-workspace' },
        },
      }),
    );

    await click('Paste config');
    const snippet = '{"mcpServers":{"docs":{"command":"npx","env":{"API_TOKEN":"paste-only"}}}}';
    await type('JSON, command, or MCP URL', snippet);
    await click('Parse configuration');
    expect(api.parseMcpSnippet).toHaveBeenCalledWith({ snippet });
    expect(field('Command').value).toBe('npx');
    expect(field('Key').value).toBe('API_TOKEN');
    expect((field('Value') as HTMLInputElement).type).toBe('password');
    expect(field('Value').value).toBe('');
    expect(field('Value').placeholder).toBe('••••••••0123');
    expect(container.innerHTML).not.toContain('paste-only');
  });

  it('uses a local service logo for a custom Slack endpoint and hides only retired configurations', async () => {
    const { api } = await mount(true, {
      can_configure: true,
      connectors: [
        {
          kind: 'http', connected: true, tool_count: 1,
          server: {
            id: 'chat', name: 'Company chat', enabled: true,
            spec: { transport: 'http', url: 'https://mcp.slack.com/mcp', headers: {} },
          },
        },
        {
          kind: 'stdio', connected: false, tool_count: 0,
          server: { id: 'old', name: 'Old Fetch', enabled: true, preset_id: 'fetch' },
        },
        {
          kind: 'http', connected: true, tool_count: 1,
          server: {
            id: 'custom', name: 'Custom Fetch', enabled: true,
            spec: { transport: 'http', url: 'https://custom.invalid/fetch', headers: {} },
          },
        },
      ],
    });
    expect(api.listMcpPresets).toHaveBeenCalled();
    const cards = [...container.querySelectorAll('article')];
    const logo = cards.find((card) => card.textContent?.includes('Company chat'))
      ?.querySelector('img[data-brand="slack"]');
    expect(logo?.getAttribute('src')).toBeTruthy();
    expect(logo?.getAttribute('alt')).toBe('');
    expect(container.textContent).not.toContain('Old Fetch');
    expect(cards.find((card) => card.textContent?.includes('Custom Fetch'))?.querySelector('svg'))
      .toBeTruthy();
  });

  it('uses server RBAC to make collaborators read-only and enables managers to verify Outlook and Gitea', async () => {
    const { api } = await mount(true, {
      can_configure: false,
      connectors: [
        {
          server: {
            id: 'mail',
            name: 'outlook',
            enabled: true,
            account_identity: 'sec-bot@enterprise.local',
          },
          kind: 'builtin_outlook',
          connected: true,
          tool_count: 7,
        },
        {
          server: { id: 'git', name: 'gitea', enabled: true, account_identity: '@sec-fixer-bot' },
          kind: 'builtin_gitea',
          connected: true,
          tool_count: 13,
        },
      ],
    });
    expect(container.textContent).toContain('sec-bot@enterprise.local');
    expect(container.textContent).toContain('@sec-fixer-bot');
    expect(container.querySelectorAll('button')).toHaveLength(0);
    expect(api.listMcpPresets).not.toHaveBeenCalled();

    await mount(true, { can_configure: true, connectors: [] }, api);
    await click('Configure');
    await click('Enterprise app credentials');
    await type('Tenant ID', 'tenant');
    await type('Client ID', 'app');
    await type('Client secret', 'fake-app-secret');
    await type('Dedicated employee mailbox', 'sec-bot@enterprise.local');
    await click('Verify and connect');
    expect(api.upsertAgentConnector).toHaveBeenCalledWith(
      expect.objectContaining({
        name: 'outlook',
        spec: expect.objectContaining({
          pub_auth: expect.objectContaining({ mode: 'client_credentials' }),
        }),
      }),
    );
    await act(async () => {
      const buttons = [...container.querySelectorAll('button')].filter(
        (button) => button.textContent?.trim() === 'Configure',
      );
      buttons[1]?.click();
    });
    await type('Gitea server URL', 'https://forge.example.test');
    await type('Employee account access token', 'fake-gitea-token');
    await click('Verify and connect');
    expect(api.upsertAgentConnector).toHaveBeenCalledWith(
      expect.objectContaining({
        name: 'gitea',
        agentId: 'team-test',
        spec: expect.objectContaining({ transport: 'builtin_gitea' }),
      }),
    );
    expect(api.testAgentConnector).toHaveBeenCalledTimes(2);
    expect(container.textContent).toContain('12 ms');
  });

  it('keeps Gitea open on a scope failure and retries with the same connector ID and masked token', async () => {
    setActiveLocale('zh-CN');
    const fakeToken = 'test-credential-never-rendered';
    const api = mocks();
    api.upsertAgentConnector.mockResolvedValueOnce({
      ...gitea,
      connected: false,
      error: 'gitea_account_http_403',
    });
    await mount(true, { can_configure: true, connectors: [] }, api);
    const t = createTranslator('zh-CN');
    const configure = [...container.querySelectorAll('button')]
      .find((button) => button.closest('article')?.textContent?.includes(t('connectors.gitea')));
    await act(async () => configure?.click());
    await type(t('connectors.giteaUrl'), 'https://forge.example.test');
    await type(t('connectors.employeeToken'), fakeToken);
    await click(t('connectors.verifyAndSave'));
    const editor = container.querySelector('.sand-connector-editor');
    expect(editor?.querySelector('[role="alert"]')?.textContent).toBe(t('connectors.giteaAccountForbidden'));
    const tokenInput = field(t('connectors.employeeToken')) as HTMLInputElement;
    expect(tokenInput.value).toBe('');
    expect(tokenInput.placeholder).toBe('••••••••1234');
    expect(container.innerHTML).not.toContain(fakeToken);
    expect(api.testAgentConnector).not.toHaveBeenCalled();

    await type(t('connectors.employeeToken'), 'replacement-token');
    await click(t('connectors.verifyAndSave'));
    expect(api.upsertAgentConnector).toHaveBeenLastCalledWith(expect.objectContaining({
      id: gitea.server.id,
      spec: expect.objectContaining({ access_token: 'replacement-token' }),
    }));
    expect(container.querySelector('.sand-connector-editor')).toBeNull();
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it.each([
    ['gitea_account_http_401', 'connectors.giteaAccountUnauthorized', undefined],
    ['gitea_account_http_404', 'connectors.giteaAccountNotFound', undefined],
    ['gitea_account_http_302', 'connectors.giteaAccountRedirected', '302'],
    ['gitea_account_http_502', 'connectors.giteaAccountHttp', '502'],
    ['gitea_account_timeout', 'connectors.giteaAccountTimeout', undefined],
    ['gitea_account_unreachable', 'connectors.giteaAccountUnreachable', undefined],
    ['gitea_account_invalid_profile', 'connectors.giteaAccountInvalidProfile', undefined],
    ['unrecognized upstream text', 'connectors.connectionFailed', undefined],
  ] as const)('shows approved Gitea details for test response %s', async (error, key, status) => {
    const api = mocks();
    api.testAgentConnector.mockResolvedValueOnce({
      status: { ...gitea, connected: false, error },
      latency_ms: 12,
    });
    await mount(true, {
      can_configure: true,
      connectors: [{ server: gitea.server, connected: false, tool_count: 0, kind: 'builtin_gitea' }],
    }, api);
    const t = createTranslator('en-US');
    await click(t('connectors.test'));
    expect(container.querySelector('[role="alert"]')?.textContent)
      .toBe(t(key, status ? { status } : undefined));
    for (const locale of SUPPORTED_LOCALES) {
      const translated = createTranslator(locale)(key, status ? { status } : undefined);
      expect(translated).not.toBe(key);
      if (status) expect(translated).toContain(status);
    }
  });
});

it('resolves the connectors link and localizes account-specific transcript approvals in all locales', () => {
  expect(parseAppRoute('enterprise-agent://v1/agent/bob-boro?tab=connectors')).toEqual({
    kind: 'agent',
    agentId: 'bob-boro',
    tab: 'connectors',
  });
  const state = reduceSessionEvent(createEmptyTranscriptState('s1'), {
    seq: 1,
    timestamp_ms: 1,
    session_id: 's1',
    msg: {
      type: 'approval_required',
      category: 'connector_write',
      approval_id: 'apr1',
      title: 'Approval title',
      command_or_origin: 'outlook__send_email',
      detail: JSON.stringify({
        tool: 'outlook__send_email',
        account: 'bot@example.test',
        target: 'Status update',
      }),
    },
  });
  const row = state.items[0];
  expect(row?.kind).toBe('approval');
  if (row?.kind !== 'approval') throw new Error('Expected an approval row');
  for (const locale of SUPPORTED_LOCALES) {
    const t = createTranslator(locale);
    expect(t('botConfig.tabs.connectors')).not.toBe('botConfig.tabs.connectors');
    expect(t('connectors.connected', { count: '13' })).toContain('13');
    expect(localizeApproval(row.approval, t)).toEqual({
      title: t('connectors.mcpApprovalTitle'),
      detail: expect.stringContaining('bot@example.test'),
    });
    expect(localizeApproval(row.approval, t).detail).toContain(t('connectors.sendEmail'));
    expect(localizeApproval(row.approval, t).detail).toContain('Status update');
  }
});
