import React, { useEffect, useState } from 'react';
import type {
  AgentConnector,
  AgentConnectorsLoadError,
  AgentConnectorsResult,
  AgentProfile,
  DeviceCodeChallenge,
  McpInheritance,
  McpPresetTemplate,
  McpRuntimeCheck,
  McpServerStatus,
  McpSnippetServer,
  McpTransportSpec,
} from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import type { AppRuntime } from '../../app-runtime/index.js';
import { Icon, type IconName } from '../../components/icons.js';
import { McpServiceIcon } from '../../components/mcp-service-icon.js';
import { useI18n, type MessageKey } from '../../i18n/index.js';
import { canManageTeamBot } from '../../bot-config-navigation/index.js';

type ConnectorApi = Pick<
  AppRuntime['mainRpc'],
  | 'listAgentConnectors'
  | 'listMcpPresets'
  | 'checkMcpRuntimes'
  | 'parseMcpSnippet'
  | 'upsertAgentConnector'
  | 'deleteAgentConnector'
  | 'testAgentConnector'
  | 'startOutlookDeviceCode'
  | 'pollOutlookDeviceCode'
  | 'openExternal'
>;

type Draft = {
  id?: string;
  name: string;
  enabled: boolean;
  preset_id?: string;
  draft_id?: string;
  spec: McpTransportSpec;
};

type ConnectorFeedback = {
  key: MessageKey;
  params?: Record<string, string>;
  error?: boolean;
  inline?: boolean;
};

function giteaAccountFeedback(error?: string | null): ConnectorFeedback {
  const status = /^gitea_account_http_([1-5]\d{2})$/.exec(error ?? '')?.[1];
  switch (status) {
    case '401':
      return { key: 'connectors.giteaAccountUnauthorized' };
    case '403':
      return { key: 'connectors.giteaAccountForbidden' };
    case '404':
      return { key: 'connectors.giteaAccountNotFound' };
  }
  if (status) {
    return {
      key: status.startsWith('3') ? 'connectors.giteaAccountRedirected' : 'connectors.giteaAccountHttp',
      params: { status },
    };
  }
  switch (error) {
    case 'gitea_account_timeout':
      return { key: 'connectors.giteaAccountTimeout' };
    case 'gitea_account_unreachable':
      return { key: 'connectors.giteaAccountUnreachable' };
    case 'gitea_account_invalid_profile':
      return { key: 'connectors.giteaAccountInvalidProfile' };
    default:
      return { key: 'connectors.connectionFailed' };
  }
}

const mask = '••••••••';
const knownIcons: Readonly<Record<string, IconName>> = {
  mail: 'mail',
  'git-branch': 'git-branch',
  globe: 'globe',
  database: 'database',
  'message-square': 'chat-bubble',
  'file-text': 'file-text',
  terminal: 'terminal',
};

function isRetiredTemplate(id?: string): boolean {
  return id === 'filesystem' || id === 'fetch';
}

function isRetiredServer(server: AgentConnector['server'], kind = server.spec?.transport): boolean {
  return kind === 'stdio' && (isRetiredTemplate(server.preset_id) || (
    !server.preset_id && server.name.toLowerCase() === 'fetch' &&
    server.spec?.transport === 'stdio' && server.spec.command === 'uvx' &&
    server.spec.args.length === 1 && server.spec.args[0] === 'mcp-server-fetch' &&
    Object.keys(server.spec.env).length === 0
  ));
}

export const connectorLoadErrorLabel: Record<AgentConnectorsLoadError, MessageKey> = {
  not_found: 'connectors.endpointMissing',
  sign_in: 'connectors.signInRequired',
  forbidden: 'connectors.accessDenied',
  unavailable: 'connectors.loadError',
};

export function useAgentConnectors(agentId: string | undefined) {
  const runtime = useAppRuntime();
  const snapshot = useAppState();
  const revision = snapshot.stateRevisions.connectors;
  const login = snapshot.authSession?.session_token;
  const [entry, setEntry] = useState<{
    login: string;
    agentId: string;
    revision: number;
    data: AgentConnectorsResult;
  }>();
  useEffect(() => {
    if (!agentId || !login) return;
    let active = true;
    void runtime.mainRpc.listAgentConnectors({ agentId }).then(
      (data) => {
        if (active) setEntry({ agentId, login, revision, data });
      },
      () => {
        if (active) setEntry({ agentId, login, revision, data: { error: 'unavailable' } });
      },
    );
    return () => {
      active = false;
    };
  }, [runtime, agentId, login, revision]);
  if (!login || !entry || entry.agentId !== agentId || entry.login !== login) return undefined;
  if ('error' in entry.data && entry.revision !== revision) return undefined;
  return entry.data;
}

export function ConnectorsTab({ agent }: { agent: AgentProfile }) {
  const runtime = useAppRuntime();
  const state = useAppState();
  const result = useAgentConnectors(agent.id);
  const sharedServers = state.mcpServers.filter(({ server }) => !isRetiredServer(server));
  return (
    <ConnectorsPanel
      key={state.authSession?.session_token ?? ''}
      agentId={agent.id}
      team={agent.kind !== 'personal'}
      result={result}
      api={runtime.mainRpc}
      refresh={() => runtime.handleAgentStateChanged(agent.id, ['connectors'])}
      shared={
        sharedServers.length > 0 && (
          <SharedMcpServers
            agent={agent}
            servers={sharedServers}
            editable={agent.kind === 'team_bot'
              && canManageTeamBot(agent, state.authSession?.principal)
              && !!result && 'can_configure' in result && result.can_configure}
          />
        )
      }
    />
  );
}

function sharedMcpInheritance(agent: AgentProfile): McpInheritance {
  const policy = agent.mcp_inheritance ?? { mode: 'all' };
  return policy.mode === 'all' && agent.mcp_server_ids.length
    ? { mode: 'named', servers: agent.mcp_server_ids }
    : policy;
}

function matchesServer(entry: string, { id, name }: McpServerStatus['server']): boolean {
  const key = entry.trim().toLowerCase();
  return key === id.toLowerCase() || key === name.toLowerCase();
}

function inheritsServer(policy: McpInheritance, server: McpServerStatus['server']): boolean {
  if (policy.mode === 'all') return true;
  if (policy.mode === 'none') return false;
  const matches = policy.servers.some((entry) => matchesServer(entry, server));
  return policy.mode === 'named' ? matches : !matches;
}

function SharedMcpServers({
  agent, servers, editable,
}: { agent: AgentProfile; servers: McpServerStatus[]; editable: boolean }) {
  const { t } = useI18n();
  const runtime = useAppRuntime();
  const policy = sharedMcpInheritance(agent);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);

  async function setServer(server: McpServerStatus['server'], enabled: boolean) {
    if (!editable || busy) return;
    const mode = policy.mode === 'all' || policy.mode === 'except' ? 'except' : 'named';
    const entries = 'servers' in policy
      ? policy.servers.filter((entry) => !matchesServer(entry, server))
      : [];
    if (enabled === (mode === 'named')) entries.push(server.id);

    setBusy(true);
    setError(false);
    try {
      await runtime.updateAgent(agent.id, { mcp_inheritance: { mode, servers: entries } });
    } catch {
      setError(true);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="sand-connector-section" aria-label={t('connectors.sharedMcp')}>
      <h3>{t('connectors.sharedMcp')}</h3>
      {servers.map(({ server, connected }) => (
        <div className="sand-connector-card sand-connector-row" key={server.id}>
          <label className="sand-connector-check">
            <input type="checkbox" checked={inheritsServer(policy, server)}
              disabled={!editable || busy}
              onChange={(event) => void setServer(server, event.target.checked)}
            />
            <McpServiceIcon server={server} fallback={server.spec.transport === 'http' ? 'globe' : 'terminal'} size="md" />
            <span>{server.name}</span>
          </label>
          <span className="sand-connector-status" data-connected={connected}>
            {t(!server.enabled ? 'connectors.disabled' : connected
              ? 'connectors.sharedOnline' : 'connectors.sharedOffline')}
          </span>
        </div>
      ))}
      {error && <p role="alert" className="sand-connector-feedback">{t('connectors.actionError')}</p>}
    </section>
  );
}

const externalDraft = (transport: 'stdio' | 'http'): Draft => ({
  name: '',
  enabled: true,
  spec:
    transport === 'stdio'
      ? { transport, command: '', args: [], env: {} }
      : { transport, url: '', headers: {} },
});

function builtInDraft(transport: 'builtin_outlook' | 'builtin_gitea'): Draft {
  return transport === 'builtin_outlook'
    ? {
        name: 'outlook',
        preset_id: 'outlook',
        enabled: true,
        spec: {
          transport,
          require_write_approval: true,
          pub_auth: {
            mode: 'delegated_oauth',
            tenant_id: 'common',
            client_id: '',
          },
        },
      }
    : {
        name: 'gitea',
        preset_id: 'gitea',
        enabled: true,
        spec: {
          transport,
          base_url: '',
          access_token: '',
          default_owner: '',
          require_write_approval: true,
        },
      };
}

export function applyMcpPreset(preset: McpPresetTemplate, values: Record<string, string>): Draft {
  if (preset.transport === 'http') {
    return {
      name: preset.id,
      preset_id: preset.id,
      enabled: true,
      spec: { transport: 'http', url: preset.url ?? '', headers: values },
    };
  }
  const usedArgs = new Set<string>();
  const args = preset.args.map((arg) => {
    const key = arg.match(/^\{([^}]+)\}$/)?.[1];
    if (!key) return arg;
    usedArgs.add(key);
    return values[key] ?? '';
  });
  const env = Object.fromEntries(Object.entries(values).filter(([key]) => !usedArgs.has(key)));
  return {
    name: preset.id,
    preset_id: preset.id,
    enabled: true,
    spec: { transport: 'stdio', command: preset.command ?? '', args, env },
  };
}

export function ConnectorsPanel({
  agentId,
  team,
  result,
  api,
  refresh,
  shared,
}: {
  agentId: string;
  team: boolean;
  result: AgentConnectorsResult | undefined;
  api: ConnectorApi;
  refresh: () => void;
  shared?: React.ReactNode;
}) {
  const { t, formatNumber } = useI18n();
  const canConfigure = result != null && 'can_configure' in result && result.can_configure;
  const [presets, setPresets] = useState<McpPresetTemplate[]>([]);
  const [runtimes, setRuntimes] = useState<McpRuntimeCheck[]>([]);
  const [mode, setMode] = useState<'templates' | 'paste' | 'advanced'>('templates');
  const [template, setTemplate] = useState<McpPresetTemplate>();
  const [draft, setDraft] = useState<Draft>();
  const [snippet, setSnippet] = useState('');
  const [parsed, setParsed] = useState<McpSnippetServer[]>([]);
  const [busy, setBusy] = useState(false);
  const [feedback, setFeedback] = useState<ConnectorFeedback>();
  const [confirm, setConfirm] = useState<string>();

  useEffect(() => {
    if (!canConfigure) {
      setDraft(undefined);
      setTemplate(undefined);
      setSnippet('');
      setParsed([]);
      return;
    }
    let active = true;
    void api
      .listMcpPresets()
      .then((items) => {
        if (active) setPresets(items.filter((item) => !isRetiredTemplate(item.id)));
      })
      .catch(() => {
        if (active) setFeedback({ key: 'connectors.catalogError', error: true });
      });
    void api
      .checkMcpRuntimes()
      .then((items) => {
        if (active) setRuntimes(items);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [api, canConfigure]);

  if (result === undefined) return <p role="status">{t('common.loading')}</p>;
  if ('error' in result) {
    return (
      <div className="sand-connector-section">
        <p role="alert">{t(connectorLoadErrorLabel[result.error])}</p>
        <div className="sand-connector-actions">
          <button type="button" className="sand-btn" data-size="sm" onClick={refresh}>
            {t('connectors.retry')}
          </button>
        </div>
      </div>
    );
  }

  async function run(action: () => Promise<void>, errorKey: MessageKey = 'connectors.actionError') {
    setFeedback(undefined);
    setBusy(true);
    try {
      await action();
    } catch {
      setFeedback({ key: errorKey, error: true });
    } finally {
      setBusy(false);
    }
  }

  const statusFeedback = (status: McpServerStatus, latency?: number, inline = false) => {
    if (!status.connected && status.server.enabled && status.server.spec.transport === 'builtin_gitea') {
      setFeedback({ ...giteaAccountFeedback(status.error), error: true, inline });
      refresh();
      return;
    }
    setFeedback(
      status.connected
        ? {
            key: latency === undefined ? 'connectors.connected' : 'connectors.testOk',
            params: {
              count: formatNumber(status.tools.length),
              latency: formatNumber(latency ?? 0),
            },
          }
        : {
            key: !status.server.enabled
              ? 'connectors.disabled'
              : status.error === 'isolated_stdio_unavailable'
                ? 'connectors.stdioUnavailable'
                : 'connectors.connectionFailed',
            error: status.server.enabled,
          },
    );
    refresh();
  };

  const edit = (record: AgentConnector) => {
    if (!record.server.spec) return;
    const { id, name, enabled, preset_id, spec } = record.server;
    setDraft({ id, name, enabled, preset_id, spec });
    setTemplate(undefined);
    setFeedback(undefined);
  };

  const chooseParsed = (server: McpSnippetServer) => {
    setDraft({
      name: server.name,
      spec: server.spec,
      draft_id: server.draft_id ?? undefined,
      enabled: true,
    });
    setTemplate(undefined);
  };

  const save = (next: Draft, verify = false) =>
    run(async () => {
      const status = await api.upsertAgentConnector({ agentId, ...next });
      const probe = verify && status.connected
        ? await api.testAgentConnector({ agentId, connectorId: status.server.id })
        : undefined;
      const verified = probe?.status ?? status;
      const retryGitea = verify && verified.server.enabled && !verified.connected &&
        verified.server.spec.transport === 'builtin_gitea';
      statusFeedback(verified, probe?.latency_ms, retryGitea);
      if (retryGitea) {
        const { id, name, enabled, preset_id, spec } = verified.server;
        setDraft({ id, name, enabled, preset_id, spec });
        return;
      }
      setDraft(undefined);
      setTemplate(undefined);
      setParsed((items) => items.filter((item) => item.name !== next.name));
    });

  const cards = [
    {
      kind: 'builtin_outlook',
      title: team ? 'connectors.outlookTeam' : 'connectors.outlookPersonal',
      icon: 'mail',
    },
    { kind: 'builtin_gitea', title: 'connectors.gitea', icon: 'git-branch' },
  ] as const;
  const connectedBuiltIns = result.connectors.filter((item) => item.kind.startsWith('builtin_'));
  const external = result.connectors.filter((item) =>
    !item.kind.startsWith('builtin_') && !isRetiredServer(item.server, item.kind),
  );
  const configuredTemplates = presets.filter(
    (item) =>
      !item.id.startsWith('custom_') &&
      item.id !== 'outlook' &&
      (item.id !== 'gitea' || !team) &&
      (item.audience === 'both' || item.audience === (team ? 'team_bot' : 'personal')),
  );

  const renderCard = (item: AgentConnector) => {
    const card = cards.find((entry) => item.kind === entry.kind);
    const name = card ? t(card.title) : item.server.name;
    const status = item.connected
      ? t('connectors.connected', { count: formatNumber(item.tool_count) })
      : t(
          !item.server.enabled
            ? 'connectors.disabled'
            : item.error === 'isolated_stdio_unavailable'
              ? 'connectors.stdioUnavailable'
              : 'connectors.offline',
        );
    return (
      <article className="sand-connector-card" key={item.server.id}>
        <div className="sand-connector-row">
          <McpServiceIcon server={item.server} transport={item.kind}
            fallback={card?.icon ?? (item.kind === 'http' ? 'globe' : 'terminal')} />
          <div className="sand-connector-identity">
            <strong>{name}</strong>
            {item.server.account_identity && <span>{item.server.account_identity}</span>}
          </div>
          <span className="sand-connector-status" data-connected={item.connected}>
            {status}
          </span>
        </div>
        {canConfigure && item.server.spec && (
          <>
            <div className="sand-connector-actions">
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                onClick={() => edit(item)}
                disabled={busy}
              >
                {t(
                  item.kind === 'builtin_outlook' ? 'connectors.authorizeAgain' : 'connectors.edit',
                )}
              </button>
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                disabled={busy || !item.server.enabled}
                onClick={() =>
                  void run(async () => {
                    const report = await api.testAgentConnector({
                      agentId,
                      connectorId: item.server.id,
                    });
                    statusFeedback(report.status, report.latency_ms);
                  })
                }
              >
                {t('connectors.test')}
              </button>
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                disabled={busy}
                onClick={() => {
                  const { id, name, enabled, preset_id, spec } = item.server;
                  if (spec) void save({ id, name, enabled: !enabled, preset_id, spec });
                }}
              >
                {t(item.server.enabled ? 'connectors.disable' : 'connectors.enable')}
              </button>
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                onClick={() => setConfirm(item.server.id)}
                disabled={busy}
              >
                {t(card ? 'connectors.disconnect' : 'common.delete')}
              </button>
            </div>
            {confirm === item.server.id && (
              <div className="sand-connector-actions">
                <span>{t('connectors.deletePrompt', { name })}</span>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  disabled={busy}
                  onClick={() =>
                    void run(async () => {
                      await api.deleteAgentConnector({ agentId, connectorId: item.server.id });
                      setConfirm(undefined);
                      if (draft?.id === item.server.id) setDraft(undefined);
                      refresh();
                    })
                  }
                >
                  {t('connectors.confirmDelete')}
                </button>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() => setConfirm(undefined)}
                >
                  {t('common.cancel')}
                </button>
              </div>
            )}
            {item.tools && item.tools.length > 0 && (
              <details className="sand-connector-tools">
                <summary>{t('connectors.tools')}</summary>
                <ul>
                  {item.tools.map((tool) => (
                    <li key={tool.qualified_name}>
                      <code>{tool.qualified_name}</code>
                      {tool.description && <span>{tool.description}</span>}
                    </li>
                  ))}
                </ul>
              </details>
            )}
          </>
        )}
      </article>
    );
  };

  return (
    <div className="sand-connectors">
      <p className="sand-connector-banner">
        {t(
          canConfigure
            ? team
              ? 'connectors.teamBanner'
              : 'connectors.personalBanner'
            : 'connectors.readOnlyBanner',
        )}
      </p>
      {feedback && !feedback.inline && (
        <p className="sand-connector-feedback" role={feedback.error ? 'alert' : 'status'}>
          {t(feedback.key, feedback.params)}
        </p>
      )}
      <section className="sand-connector-section" aria-label={t('connectors.accounts')}>
        <h3>{t('connectors.accounts')}</h3>
        {connectedBuiltIns.map(renderCard)}
        {canConfigure &&
          cards
            .filter(
              (card) =>
                (team || card.kind === 'builtin_outlook') &&
                !connectedBuiltIns.some((item) => item.kind === card.kind),
            )
            .map((card) => (
              <article key={card.kind} className="sand-connector-card">
                <div className="sand-connector-row">
                  <McpServiceIcon server={{}} transport={card.kind} fallback={card.icon} />
                  <div className="sand-connector-identity">
                    <strong>{t(card.title)}</strong>
                    <span>
                      {t(
                        card.kind === 'builtin_outlook'
                          ? 'connectors.outlookDescription'
                          : 'connectors.giteaDescription',
                      )}
                    </span>
                  </div>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => {
                      setDraft(builtInDraft(card.kind));
                      setTemplate(undefined);
                      setFeedback(undefined);
                    }}
                  >
                    {t('connectors.configure')}
                  </button>
                </div>
              </article>
            ))}
        {!canConfigure && connectedBuiltIns.length === 0 && <p>{t('connectors.noAccounts')}</p>}
      </section>

      {canConfigure && draft?.spec.transport.startsWith('builtin_') && (
        <ConnectorEditor
          key={draft.id ?? draft.spec.transport}
          draft={draft}
          setDraft={setDraft}
          team={team}
          api={api}
          agentId={agentId}
          busy={busy}
          feedback={feedback?.inline ? feedback : undefined}
          save={(config) => void save(config, true)}
          cancel={() => {
            setDraft(undefined);
            if (feedback?.inline) setFeedback(undefined);
          }}
          onAuthorized={(status) => {
            statusFeedback(status);
            setDraft(undefined);
          }}
        />
      )}

      <section className="sand-connector-section" aria-label={t('connectors.mcp')}>
        <h3>{t('connectors.mcp')}</h3>
        {external.map(renderCard)}
        {!canConfigure && external.length === 0 && <p>{t('connectors.noMcp')}</p>}
        {canConfigure && (
          <>
            <div
              className="sand-segmented sand-connector-modes"
              role="group"
              aria-label={t('connectors.addMethod')}
            >
              {(['templates', 'paste', 'advanced'] as const).map((entry) => (
                <button
                  type="button"
                  key={entry}
                  className="sand-seg-item"
                  data-active={mode === entry}
                  aria-pressed={mode === entry}
                  onClick={() => {
                    setMode(entry);
                    setTemplate(undefined);
                    setFeedback(undefined);
                  }}
                >
                  {t(`connectors.${entry}`)}
                </button>
              ))}
            </div>
            {mode === 'templates' && (
              <div className="sand-connector-templates">
                {configuredTemplates.map((preset) => (
                  <button
                    className="sand-connector-template"
                    key={preset.id}
                    type="button"
                    aria-pressed={template?.id === preset.id}
                    onClick={() => {
                      if (preset.id === 'gitea') {
                        const existing = connectedBuiltIns.find(
                          (item) => item.kind === 'builtin_gitea',
                        );
                        if (existing) edit(existing);
                        else setDraft(builtInDraft('builtin_gitea'));
                        setTemplate(undefined);
                      } else {
                        setTemplate(preset);
                        setDraft(undefined);
                      }
                    }}
                  >
                    <McpServiceIcon server={{ preset_id: preset.id }} transport={preset.transport}
                      fallback={knownIcons[preset.icon] ?? 'terminal'} size="md" />
                    <span>
                      <strong>{t(preset.title_key as MessageKey)}</strong>
                      <small>{t(preset.description_key as MessageKey)}</small>
                    </span>
                  </button>
                ))}
              </div>
            )}
            {template && (
              <PresetForm
                key={template.id}
                preset={template}
                busy={busy}
                save={(config) => void save(config)}
                cancel={() => setTemplate(undefined)}
              />
            )}
            {mode === 'paste' && (
              <form
                className="sand-connector-editor"
                onSubmit={(event) => {
                  event.preventDefault();
                  void run(async () => {
                    const { servers } = await api.parseMcpSnippet({ snippet });
                    setParsed(servers);
                    setSnippet('');
                    if (servers.length) chooseParsed(servers[0]);
                  }, 'connectors.parseError');
                }}
              >
                <label>
                  {t('connectors.snippet')}
                  <textarea
                    className="sand-field-textarea"
                    value={snippet}
                    onChange={(event) => setSnippet(event.target.value)}
                    rows={4}
                    required
                    spellCheck={false}
                    placeholder={'{ "mcpServers": { … } }'}
                  />
                </label>
                <div className="sand-connector-actions">
                  <button
                    type="submit"
                    className="sand-btn"
                    data-size="sm"
                    disabled={busy || !snippet.trim()}
                  >
                    {t('connectors.parse')}
                  </button>
                  {parsed.length > 1 &&
                    parsed.map((server) => (
                      <button
                        className="sand-btn"
                        data-size="sm"
                        type="button"
                        key={server.name}
                        onClick={() => chooseParsed(server)}
                        aria-pressed={draft?.name === server.name}
                      >
                        {server.name}
                      </button>
                    ))}
                </div>
              </form>
            )}
            {mode === 'advanced' && (
              <div className="sand-connector-section">
                <RuntimeChecks runtimes={runtimes} />
                <div className="sand-connector-actions">
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => setDraft(externalDraft('stdio'))}
                  >
                    {t('connectors.customStdio')}
                  </button>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => setDraft(externalDraft('http'))}
                  >
                    {t('connectors.customHttp')}
                  </button>
                </div>
              </div>
            )}
            {draft && (draft.spec.transport === 'stdio' || draft.spec.transport === 'http') && (
              <ConnectorEditor
                key={draft.id ?? draft.spec.transport}
                draft={draft}
                setDraft={setDraft}
                team={team}
                api={api}
                agentId={agentId}
                busy={busy}
                save={(config) => void save(config)}
                cancel={() => setDraft(undefined)}
                onAuthorized={statusFeedback}
                runtimes={mode !== 'advanced' ? runtimes : undefined}
              />
            )}
          </>
        )}
      </section>
      {shared}
    </div>
  );
}

function Field({
  label,
  value,
  onChange,
  secret = false,
  required = false,
  placeholder,
  type = 'text',
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  secret?: boolean;
  required?: boolean;
  placeholder?: string;
  type?: string;
}) {
  const masked = secret && value.startsWith(mask);
  return (
    <label>
      <span className="sand-field-label">{label}</span>
      <span className="sand-field-control">
        <input
          type={secret ? 'password' : type}
          value={masked ? '' : value}
          placeholder={masked ? value : placeholder}
          required={required && !masked}
          onChange={(event) => onChange(event.target.value)}
          autoComplete={secret ? 'new-password' : 'off'}
          spellCheck={false}
        />
      </span>
    </label>
  );
}

function RuntimeChecks({ runtimes }: { runtimes: McpRuntimeCheck[] }) {
  const { t } = useI18n();
  if (runtimes.length === 0) return null;
  return (
    <ul className="sand-connector-runtimes" aria-label={t('connectors.runtimes')}>
      {runtimes.map(({ name, available, version }) => (
        <li key={name} data-connected={available}>
          {t(available ? 'connectors.runtimeReady' : 'connectors.runtimeMissing', {
            name,
            version: version ?? '',
          })}
        </li>
      ))}
    </ul>
  );
}

function PresetForm({
  preset,
  save,
  cancel,
  busy,
}: {
  preset: McpPresetTemplate;
  save: (draft: Draft) => void;
  cancel: () => void;
  busy: boolean;
}) {
  const { t } = useI18n();
  const [values, setValues] = useState(() =>
    Object.fromEntries(preset.fields.map((f) => [f.name, f.default ?? ''])),
  );
  return (
    <form
      className="sand-connector-editor"
      onSubmit={(event) => {
        event.preventDefault();
        save(applyMcpPreset(preset, values));
      }}
    >
      <strong>{t(preset.title_key as MessageKey)}</strong>
      {preset.fields.map((field) => (
        <Field
          key={field.name}
          label={t(field.label_key as MessageKey)}
          value={values[field.name] ?? ''}
          required={field.required}
          secret={field.secret}
          onChange={(value) => setValues((previous) => ({ ...previous, [field.name]: value }))}
        />
      ))}
      <div className="sand-connector-actions">
        <button className="sand-btn" data-variant="primary" type="submit" disabled={busy}>
          {t('connectors.addTemplate')}
        </button>
        <button className="sand-btn" type="button" onClick={cancel}>
          {t('common.cancel')}
        </button>
      </div>
    </form>
  );
}

function KeyValueEditor({
  label,
  values,
  onChange,
}: {
  label: string;
  values: Record<string, string>;
  onChange: (values: Record<string, string>) => void;
}) {
  const { t } = useI18n();
  const [rows, setRows] = useState(() => Object.entries(values));
  function update(next: [string, string][]) {
    setRows(next);
    onChange(
      Object.fromEntries(
        next.filter(([key]) => key.trim()).map(([key, value]) => [key.trim(), value]),
      ),
    );
  }
  return (
    <fieldset className="sand-connector-keyvalues">
      <legend>{label}</legend>
      {rows.map(([key, value], index) => (
        <div key={index} className="sand-connector-keyvalue">
          <Field
            label={t('connectors.key')}
            value={key}
            onChange={(next) => update(rows.map((row, i) => (i === index ? [next, value] : row)))}
          />
          <Field
            label={t('connectors.value')}
            value={value}
            secret
            onChange={(next) => update(rows.map((row, i) => (i === index ? [key, next] : row)))}
          />
          <button
            type="button"
            className="sand-btn"
            data-size="sm"
            aria-label={t('connectors.removeField', { name: key })}
            onClick={() => update(rows.filter((_, i) => i !== index))}
          >
            <Icon name="trash" size="sm" />
          </button>
        </div>
      ))}
      <button
        type="button"
        className="sand-btn"
        data-size="sm"
        onClick={() => update([...rows, ['', '']])}
      >
        {t('connectors.addField')}
      </button>
    </fieldset>
  );
}

function ConnectorEditor({
  draft,
  setDraft,
  team,
  api,
  agentId,
  busy,
  save,
  cancel,
  onAuthorized,
  runtimes,
  feedback,
}: {
  draft: Draft;
  setDraft: (draft: Draft) => void;
  team: boolean;
  api: ConnectorApi;
  agentId: string;
  busy: boolean;
  save: (draft: Draft) => void;
  cancel: () => void;
  onAuthorized: (status: McpServerStatus) => void;
  runtimes?: McpRuntimeCheck[];
  feedback?: ConnectorFeedback;
}) {
  const { t } = useI18n();
  const spec = draft.spec;
  const update = (next: McpTransportSpec) => setDraft({ ...draft, spec: next });
  const builtIn = spec.transport === 'builtin_outlook' || spec.transport === 'builtin_gitea';
  const delegated =
    spec.transport === 'builtin_outlook' && spec.pub_auth.mode === 'delegated_oauth';
  const canSave =
    spec.transport !== 'builtin_outlook' ||
    spec.pub_auth.mode !== 'delegated_oauth' ||
    Boolean(draft.id && (spec.pub_auth.access_token || spec.pub_auth.refresh_token));

  return (
    <form
      className="sand-connector-editor"
      onSubmit={(event) => {
        event.preventDefault();
        if (canSave) save(draft);
      }}
    >
      <strong>
        {t(
          spec.transport === 'builtin_outlook'
            ? team
              ? 'connectors.outlookTeam'
              : 'connectors.outlookPersonal'
            : spec.transport === 'builtin_gitea'
              ? 'connectors.gitea'
              : spec.transport === 'stdio'
                ? 'connectors.customStdio'
                : 'connectors.customHttp',
        )}
      </strong>
      {!builtIn && (
        <Field
          label={t('connectors.name')}
          value={draft.name}
          required
          onChange={(name) => setDraft({ ...draft, name })}
        />
      )}
      {spec.transport === 'stdio' && (
        <>
          {runtimes && <RuntimeChecks runtimes={runtimes} />}
          <Field
            label={t('connectors.command')}
            value={spec.command}
            required
            onChange={(command) => update({ ...spec, command })}
          />
          <label>
            {t('connectors.args')}
            <textarea
              className="sand-field-textarea"
              rows={3}
              value={spec.args.join('\n')}
              onChange={(event) => update({ ...spec, args: event.target.value.split('\n') })}
            />
          </label>
          <KeyValueEditor
            label={t('connectors.env')}
            values={spec.env}
            onChange={(env) => update({ ...spec, env })}
          />
        </>
      )}
      {spec.transport === 'http' && (
        <>
          <Field
            label={t('connectors.httpUrl')}
            value={spec.url}
            required
            type="url"
            onChange={(url) => update({ ...spec, url })}
          />
          <KeyValueEditor
            label={t('connectors.headers')}
            values={spec.headers}
            onChange={(headers) => update({ ...spec, headers })}
          />
        </>
      )}
      {spec.transport === 'builtin_outlook' && (
        <OutlookFields
          spec={spec}
          change={update}
          team={team}
          api={api}
          agentId={agentId}
          onAuthorized={onAuthorized}
        />
      )}
      {spec.transport === 'builtin_gitea' && (
        <div className="sand-connector-fields">
          <Field
            label={t('connectors.giteaUrl')}
            value={spec.base_url}
            placeholder="https://gitea.company.local"
            required
            type="url"
            onChange={(base_url) => update({ ...spec, base_url })}
          />
          <Field
            label={t(team ? 'connectors.employeeToken' : 'connectors.token')}
            secret
            required
            value={spec.access_token}
            onChange={(access_token) => update({ ...spec, access_token })}
          />
          <Field
            label={t('connectors.defaultOwner')}
            value={spec.default_owner ?? ''}
            onChange={(default_owner) => update({ ...spec, default_owner })}
          />
        </div>
      )}
      {builtIn && (
        <label className="sand-connector-check">
          <input
            type="checkbox"
            checked={spec.require_write_approval}
            onChange={(event) => update({ ...spec, require_write_approval: event.target.checked })}
          />
          {t(
            spec.transport === 'builtin_outlook'
              ? 'connectors.outlookApproval'
              : 'connectors.giteaApproval',
          )}
        </label>
      )}
      {feedback && (
        <p className="sand-connector-feedback" role="alert">
          {t(feedback.key, feedback.params)}
        </p>
      )}
      <div className="sand-connector-actions">
        {canSave && (
          <button className="sand-btn" data-variant="primary" type="submit" disabled={busy}>
            {t(builtIn && !delegated ? 'connectors.verifyAndSave' : 'common.save')}
          </button>
        )}
        <button className="sand-btn" type="button" onClick={cancel}>
          {t('common.cancel')}
        </button>
      </div>
    </form>
  );
}

function OutlookFields({
  spec,
  change,
  team,
  api,
  agentId,
  onAuthorized,
}: {
  spec: Extract<McpTransportSpec, { transport: 'builtin_outlook' }>;
  change: (spec: McpTransportSpec) => void;
  team: boolean;
  api: ConnectorApi;
  agentId: string;
  onAuthorized: (status: McpServerStatus) => void;
}) {
  const { t } = useI18n();
  const auth = spec.pub_auth;
  const [challenge, setChallenge] = useState<DeviceCodeChallenge>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<MessageKey>();
  const onAuthorizedRef = React.useRef(onAuthorized);
  onAuthorizedRef.current = onAuthorized;
  useEffect(() => {
    if (!challenge) return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const deadline = Date.now() + challenge.expires_in * 1_000;
    const schedule = (seconds: number) => {
      timer = setTimeout(
        () => {
          void poll();
        },
        Math.max(1, seconds) * 1_000,
      );
    };
    async function poll() {
      if (!challenge || !active) return;
      if (Date.now() > deadline) {
        setError('connectors.codeExpired');
        setChallenge(undefined);
        return;
      }
      try {
        const result = await api.pollOutlookDeviceCode({
          agentId,
          challenge_id: challenge.challenge_id,
        });
        if (!active) return;
        if (result.state === 'authorized') {
          setChallenge(undefined);
          onAuthorizedRef.current(result.status);
        } else if (result.state === 'pending') {
          schedule(result.interval);
        } else {
          setError(
            result.state === 'expired'
              ? 'connectors.codeExpired'
              : 'connectors.authorizationFailed',
          );
          setChallenge(undefined);
        }
      } catch {
        if (active) {
          setError('connectors.authorizationFailed');
          setChallenge(undefined);
        }
      }
    }
    schedule(challenge.interval);
    return () => {
      active = false;
      clearTimeout(timer);
    };
  }, [agentId, api, challenge]);

  return (
    <>
      {team && (
        <div
          className="sand-segmented sand-connector-modes"
          role="group"
          aria-label={t('connectors.outlookMethod')}
        >
          <button
            type="button"
            className="sand-seg-item"
            data-active={auth.mode === 'delegated_oauth'}
            aria-pressed={auth.mode === 'delegated_oauth'}
            onClick={() => {
              if (auth.mode === 'delegated_oauth') return;
              setChallenge(undefined);
              change({
                ...spec,
                pub_auth: {
                  mode: 'delegated_oauth',
                  tenant_id: auth.tenant_id,
                  client_id: auth.client_id,
                },
              });
            }}
          >
            {t('connectors.deviceMethod')}
          </button>
          <button
            type="button"
            className="sand-seg-item"
            data-active={auth.mode === 'client_credentials'}
            aria-pressed={auth.mode === 'client_credentials'}
            onClick={() => {
              if (auth.mode === 'client_credentials') return;
              setChallenge(undefined);
              change({
                ...spec,
                pub_auth: {
                  mode: 'client_credentials',
                  tenant_id: auth.tenant_id,
                  client_id: auth.client_id,
                  client_secret: '',
                  mailbox_email: '',
                },
              });
            }}
          >
            {t('connectors.appMethod')}
          </button>
        </div>
      )}
      <div className="sand-connector-fields">
        <Field
          label={t('connectors.tenant')}
          value={auth.tenant_id}
          required
          onChange={(tenant_id) => {
            setChallenge(undefined);
            change({
              ...spec,
              pub_auth:
                auth.mode === 'delegated_oauth'
                  ? { mode: auth.mode, tenant_id, client_id: auth.client_id }
                  : { ...auth, tenant_id },
            });
          }}
        />
        <Field
          label={t('connectors.clientId')}
          value={auth.client_id}
          required
          onChange={(client_id) => {
            setChallenge(undefined);
            change({
              ...spec,
              pub_auth:
                auth.mode === 'delegated_oauth'
                  ? { mode: auth.mode, tenant_id: auth.tenant_id, client_id }
                  : { ...auth, client_id },
            });
          }}
        />
        {auth.mode === 'client_credentials' && (
          <>
            <Field
              label={t('connectors.clientSecret')}
              value={auth.client_secret}
              required
              secret
              onChange={(client_secret) =>
                change({ ...spec, pub_auth: { ...auth, client_secret } })
              }
            />
            <Field
              label={t('connectors.mailbox')}
              value={auth.mailbox_email}
              required
              type="email"
              onChange={(mailbox_email) =>
                change({ ...spec, pub_auth: { ...auth, mailbox_email } })
              }
            />
          </>
        )}
      </div>
      {auth.mode === 'delegated_oauth' && (
        <>
          <div className="sand-connector-actions">
            <button
              type="button"
              className="sand-btn"
              data-variant="primary"
              disabled={busy || !auth.client_id.trim() || !auth.tenant_id.trim()}
              onClick={() => {
                setError(undefined);
                setChallenge(undefined);
                setBusy(true);
                void api
                  .startOutlookDeviceCode({
                    agentId,
                    tenant_id: auth.tenant_id,
                    client_id: auth.client_id,
                    graph_base_url: spec.graph_base_url,
                    authority_base_url: spec.authority_base_url,
                    require_write_approval: spec.require_write_approval,
                  })
                  .then(setChallenge, () => setError('connectors.authorizationFailed'))
                  .finally(() => setBusy(false));
              }}
            >
              {t('connectors.getCode')}
            </button>
          </div>
          {challenge && (
            <div className="sand-connector-code">
              <span>{t('connectors.signInCode')}</span>
              <strong>
                <code>{challenge.user_code}</code>
              </strong>
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                onClick={() => {
                  void api
                    .openExternal({ url: challenge.verification_uri })
                    .catch(() => setError('connectors.authorizationFailed'));
                }}
              >
                {t('connectors.openMicrosoft')} <Icon name="external-link" size="sm" />
              </button>
              <span role="status">{t('connectors.waiting')}</span>
            </div>
          )}
        </>
      )}
      {error && (
        <p role="alert" className="sand-connector-feedback">
          {t(error)}
        </p>
      )}
    </>
  );
}
