/**
 * Authentic Grok Bot Two-Column Settings Window (`sand-settings-dialog`).
 * Left navigation rail switches cleanly between Models (full custom provider & model config),
 * Daemon Supervisor, Appearance (Sand Dark / Sand Light), Security & Audit, MCP & Hooks, and Principals.
 */
import React, { useEffect, useState } from 'react';
import type { McpDoctorReport, ProviderKind, SecurityPreset } from '../../../shared/ea-types.js';
import type { SettingsSectionId } from '../../app-runtime/index.js';
import { useAppRuntime, useAppState, useSidebarState } from '../../app-runtime/index.js';
import {
  CardField,
  CardItem,
  CardItems,
  Icon,
  IconButton,
  PasswordField,
  SettingsPaneHeader,
} from '../../components/index.js';
import type { IconName } from '../../components/index.js';

const NAV_ITEMS: readonly { id: SettingsSectionId; label: string; icon: IconName }[] = [
  { id: 'models', label: 'Models', icon: 'sparkles' },
  { id: 'daemon', label: 'Daemon', icon: 'cpu' },
  { id: 'appearance', label: 'Appearance', icon: 'sun' },
  { id: 'security', label: 'Security & Audit', icon: 'shield' },
  { id: 'mcp', label: 'MCP & Hooks', icon: 'sliders' },
  { id: 'principals', label: 'Principals', icon: 'users' },
];

export const SettingsModal: React.FC<{ initialSection?: SettingsSectionId }> = ({
  initialSection = 'models',
}) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();

  const [section, setSection] = useState<SettingsSectionId>(initialSection);

  // Daemon endpoint state
  const [daemonUrl, setDaemonUrl] = useState(
    state.endpointSettings?.daemonUrl ?? 'http://127.0.0.1:9800',
  );
  const [authToken, setAuthToken] = useState(state.endpointSettings?.authToken ?? '');
  const [logs, setLogs] = useState<string[]>(state.daemonStatus?.logs ?? []);

  // Custom Model & Provider state
  const cfg = state.daemonConfig;
  const [providerKind, setProviderKind] = useState<ProviderKind>(cfg?.provider.kind ?? 'deep_seek');
  const [baseUrl, setBaseUrl] = useState(cfg?.provider.base_url ?? 'https://api.deepseek.com/v1');
  const [model, setModel] = useState(cfg?.provider.model ?? 'deepseek-chat');
  const [apiKey, setApiKey] = useState(cfg?.provider.api_key ?? '');
  const [contextWindow, setContextWindow] = useState(
    String(cfg?.provider.context_window ?? 128000),
  );
  const [maxTokens, setMaxTokens] = useState(String(cfg?.provider.max_output_tokens ?? 8192));
  const [temperature, setTemperature] = useState(String(cfg?.provider.temperature ?? 0.2));

  // Security & Egress state
  const [security, setSecurity] = useState<SecurityPreset>(cfg?.security ?? 'auto_safe');
  const [allowedHosts, setAllowedHosts] = useState((cfg?.allowed_egress_hosts ?? []).join(', '));
  const [allowPrivateIps, setAllowPrivateIps] = useState(cfg?.allow_private_egress_ips ?? false);
  const [webhookUrl, setWebhookUrl] = useState(cfg?.notification_webhook_url ?? '');
  const [saving, setSaving] = useState(false);

  // MCP form
  const [mcpName, setMcpName] = useState('');
  const [mcpTransport, setMcpTransport] = useState<'stdio' | 'http'>('stdio');
  const [mcpTarget, setMcpTarget] = useState('');
  const [mcpArgs, setMcpArgs] = useState('');

  // Hook form
  const [hookName, setHookName] = useState('');
  const [hookEvent, setHookEvent] = useState('PreToolUse');
  const [hookMatcher, setHookMatcher] = useState('');
  const [hookCmd, setHookCmd] = useState('');

  // Principal form
  const [pId, setPId] = useState('');
  const [pName, setPName] = useState('');
  const [pEmail, setPEmail] = useState('');
  const [pRole, setPRole] = useState('');
  const [doctorBusyId, setDoctorBusyId] = useState<string | null>(null);
  const [doctorReports, setDoctorReports] = useState<Record<string, McpDoctorReport>>({});

  const runMcpDoctor = async (serverId: string) => {
    setDoctorBusyId(serverId);
    try {
      const report = await runtime.doctorMcpServer(serverId);
      setDoctorReports((prev) => ({ ...prev, [serverId]: report }));
    } catch (err) {
      setDoctorReports((prev) => ({
        ...prev,
        [serverId]: {
          server_id: serverId,
          server_name: serverId,
          ok: false,
          transport: 'unknown',
          oauth_status: 'error',
          tool_count: 0,
          latency_ms: 0,
          detail: err instanceof Error ? err.message : String(err),
          checked_at_ms: Date.now(),
        },
      }));
    } finally {
      setDoctorBusyId(null);
    }
  };

  useEffect(() => {
    void runtime.mainRpc
      .getHostDaemonLogs()
      .then(setLogs)
      .catch(() => {});
  }, [runtime]);

  useEffect(() => {
    if (section === 'security') {
      void runtime.refreshSentinelAudits(state.selectedSessionId ?? undefined);
    }
  }, [section, runtime, state.selectedSessionId]);

  const applyPreset = (preset: 'deepseek' | 'macstudio' | 'openai' | 'mock') => {
    if (preset === 'deepseek') {
      setProviderKind('deep_seek');
      setBaseUrl('https://api.deepseek.com/v1');
      setModel('deepseek-chat');
      setContextWindow('128000');
      setMaxTokens('8192');
    } else if (preset === 'macstudio') {
      setProviderKind('open_ai_compat');
      setBaseUrl('http://192.168.1.50:8000/v1');
      setModel('qwen3.8-next');
      setContextWindow('131072');
      setMaxTokens('8192');
      setAllowPrivateIps(true);
    } else if (preset === 'openai') {
      setProviderKind('open_ai_compat');
      setBaseUrl('https://api.openai.com/v1');
      setModel('gpt-4o');
      setContextWindow('128000');
      setMaxTokens('4096');
    } else {
      setProviderKind('mock');
      setBaseUrl('http://localhost:0');
      setModel('mock-local');
    }
  };

  const handleSaveDaemonAndModel = async () => {
    if (saving) return;
    setSaving(true);
    try {
      await runtime.mainRpc.setEndpointSettings({
        daemonUrl: daemonUrl.trim(),
        authToken: authToken.trim(),
      });
      await runtime.mainRpc.updateDaemonConfig({
        provider: {
          kind: providerKind,
          base_url: baseUrl.trim(),
          api_key: apiKey.trim() || null,
          model: model.trim() || 'deepseek-chat',
          context_window: Math.max(4096, Number(contextWindow) || 128000),
          max_output_tokens: Math.max(256, Number(maxTokens) || 8192),
          temperature: Number.isFinite(Number(temperature)) ? Number(temperature) : 0.2,
        },
        security,
        allowed_egress_hosts: allowedHosts
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean),
        allow_private_egress_ips: allowPrivateIps,
        notification_webhook_url: webhookUrl.trim() || null,
      });
      if (state.selectedSessionId) {
        await runtime.configureActiveSession({
          security,
          provider: {
            kind: providerKind,
            base_url: baseUrl.trim(),
            api_key: apiKey.trim() || null,
            model: model.trim() || 'deepseek-chat',
            context_window: Math.max(4096, Number(contextWindow) || 128000),
            max_output_tokens: Math.max(256, Number(maxTokens) || 8192),
            temperature: Number.isFinite(Number(temperature)) ? Number(temperature) : 0.2,
          },
        });
      }
      await runtime.refreshGlobalIntegrations();
      runtime.openModal(null);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleRestartDaemon = async () => {
    try {
      const next = await runtime.mainRpc.restartHostDaemon();
      runtime.appStore.update((prev) => ({ ...prev, daemonStatus: next }));
      setLogs(next.logs);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleAddMcp = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!mcpName.trim() || !mcpTarget.trim()) return;
    try {
      await runtime.mainRpc.upsertMcpServer({
        name: mcpName.trim(),
        enabled: true,
        spec:
          mcpTransport === 'stdio'
            ? {
                transport: 'stdio',
                command: mcpTarget.trim(),
                args: mcpArgs.split(/\s+/).filter(Boolean),
                env: {},
              }
            : { transport: 'http', url: mcpTarget.trim(), headers: {} },
      });
      setMcpName('');
      setMcpTarget('');
      setMcpArgs('');
      await runtime.refreshGlobalIntegrations();
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleAddHook = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!hookName.trim() || !hookCmd.trim()) return;
    try {
      await runtime.mainRpc.createLifecycleHook({
        name: hookName.trim(),
        event: hookEvent,
        tool_matcher: hookMatcher.trim() || null,
        command: hookCmd.trim(),
        webhook_url: null,
        enabled: true,
      });
      setHookName('');
      setHookMatcher('');
      setHookCmd('');
      await runtime.refreshGlobalIntegrations();
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const handleAddPrincipal = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!pId.trim() || !pName.trim()) return;
    try {
      await runtime.mainRpc.upsertEnterprisePrincipal({
        id: pId.trim(),
        display_name: pName.trim(),
        email: pEmail.trim(),
        role_title: pRole.trim(),
      });
      const principals = await runtime.mainRpc.listEnterprisePrincipals();
      runtime.appStore.update((prev) => ({ ...prev, principals }));
      setPId('');
      setPName('');
      setPEmail('');
      setPRole('');
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const currentNav = NAV_ITEMS.find((n) => n.id === section) ?? NAV_ITEMS[0];

  return (
    <div className="sand-dialog-scrim" onClick={() => runtime.openModal(null)}>
      <div
        className="sand-settings-dialog"
        role="dialog"
        aria-modal="true"
        onClick={(e) => e.stopPropagation()}
      >
        <nav className="sand-settings-nav" aria-label="Settings Navigation">
          <div className="sand-settings-nav-title">Settings</div>
          {NAV_ITEMS.map((item) => (
            <button
              key={item.id}
              type="button"
              className="sand-settings-nav-btn"
              data-active={section === item.id}
              onClick={() => setSection(item.id)}
            >
              <Icon name={item.icon} size="sm" />
              <span>{item.label}</span>
            </button>
          ))}
        </nav>

        <section className="sand-settings-content">
          <SettingsPaneHeader
            title={currentNav.label}
            trailing={
              <IconButton
                icon="close"
                label="Close settings"
                shape="circle"
                onClick={() => runtime.openModal(null)}
              />
            }
          />

          <div className="sand-dialog-body">
            {section === 'models' && (
              <>
                <div style={{ display: 'flex', gap: '8px', flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => applyPreset('deepseek')}
                  >
                    DeepSeek Cloud
                  </button>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => applyPreset('macstudio')}
                  >
                    Mac Studio Qwen 3.8 Next
                  </button>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => applyPreset('openai')}
                  >
                    OpenAI Compatible
                  </button>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => applyPreset('mock')}
                  >
                    Mock Local
                  </button>
                </div>

                <div className="sand-row-2">
                  <CardField label="Provider Protocol">
                    <select
                      value={providerKind}
                      onChange={(e) => setProviderKind(e.target.value as ProviderKind)}
                    >
                      <option value="deep_seek">DeepSeek API</option>
                      <option value="open_ai_compat">
                        OpenAI-Compatible (vLLM / MLX / SGLang)
                      </option>
                      <option value="mock">Mock Deterministic</option>
                    </select>
                  </CardField>
                  <CardField label="Custom Model ID">
                    <input
                      value={model}
                      placeholder="deepseek-chat / qwen3.8-next / custom-id"
                      onChange={(e) => setModel(e.target.value)}
                    />
                  </CardField>
                </div>

                <CardField label="Inference Base URL" hint="Applied to daemon & active thread">
                  <input
                    value={baseUrl}
                    placeholder="https://api.deepseek.com/v1"
                    onChange={(e) => setBaseUrl(e.target.value)}
                  />
                </CardField>

                <PasswordField
                  label="Provider API Key"
                  hint="Leave blank to inherit daemon env"
                  placeholder="sk-..."
                  value={apiKey}
                  onChange={setApiKey}
                />

                <div className="sand-row-3">
                  <CardField label="Context Window">
                    <input
                      type="number"
                      min={4096}
                      value={contextWindow}
                      onChange={(e) => setContextWindow(e.target.value)}
                    />
                  </CardField>
                  <CardField label="Max Output Tokens">
                    <input
                      type="number"
                      min={256}
                      value={maxTokens}
                      onChange={(e) => setMaxTokens(e.target.value)}
                    />
                  </CardField>
                  <CardField label="Temperature">
                    <input
                      type="number"
                      step="0.05"
                      min={0}
                      max={2}
                      value={temperature}
                      onChange={(e) => setTemperature(e.target.value)}
                    />
                  </CardField>
                </div>

                <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: '4px' }}>
                  <button
                    type="button"
                    className="sand-btn"
                    data-variant="primary"
                    disabled={saving}
                    onClick={() => void handleSaveDaemonAndModel()}
                  >
                    {saving ? 'Applying…' : 'Save & Apply Model'}
                  </button>
                </div>
              </>
            )}

            {section === 'daemon' && (
              <>
                <CardItems title="Daemon Process">
                  <CardItem
                    title={
                      state.daemonStatus?.reachable
                        ? `Connected · PID ${state.daemonStatus.pid ?? 'external'}`
                        : `Unreachable · ${state.daemonStatus?.lastError ?? 'offline'}`
                    }
                    description={state.daemonStatus?.binaryPath ?? 'Managed local ea-daemon'}
                    trailing={
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        onClick={() => void handleRestartDaemon()}
                      >
                        Restart
                      </button>
                    }
                  />
                </CardItems>

                <div className="sand-row-2">
                  <CardField label="Daemon Endpoint URL" hint="Local or Mac mini">
                    <input value={daemonUrl} onChange={(e) => setDaemonUrl(e.target.value)} />
                  </CardField>
                  <PasswordField
                    label="Bearer Auth Token"
                    placeholder="Optional LAN token"
                    value={authToken}
                    onChange={setAuthToken}
                  />
                </div>

                <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                  <button
                    type="button"
                    className="sand-btn"
                    data-variant="primary"
                    disabled={saving}
                    onClick={() => void handleSaveDaemonAndModel()}
                  >
                    {saving ? 'Saving…' : 'Save Endpoint'}
                  </button>
                </div>

                <div className="sand-card-group">
                  <span className="sand-card-group-title">Supervisor Logs</span>
                  <pre className="sand-mono-box">
                    {logs.length > 0 ? logs.slice(-40).join('\n') : 'No daemon logs buffered.'}
                  </pre>
                </div>
              </>
            )}

            {section === 'appearance' && (
              <>
                <CardItems title="Theme">
                  <CardItem
                    leading={<Icon name="moon" size="md" />}
                    title="Sand Dark"
                    description="Signature #0e0e0e sidebar & #161616 floating chat stage"
                    trailing={
                      <button
                        type="button"
                        className="sand-btn"
                        data-variant={state.theme === 'dark' ? 'primary' : undefined}
                        data-size="sm"
                        onClick={() => void runtime.setTheme('dark')}
                      >
                        {state.theme === 'dark' ? 'Active' : 'Select'}
                      </button>
                    }
                  />
                  <CardItem
                    leading={<Icon name="sun" size="md" />}
                    title="Sand Light"
                    description="Crisp #fcfcfc chrome & high-contrast ink bubbles"
                    trailing={
                      <button
                        type="button"
                        className="sand-btn"
                        data-variant={state.theme === 'light' ? 'primary' : undefined}
                        data-size="sm"
                        onClick={() => void runtime.setTheme('light')}
                      >
                        {state.theme === 'light' ? 'Active' : 'Select'}
                      </button>
                    }
                  />
                </CardItems>

                <CardItems title="Layout">
                  <CardItem
                    title="Compact Sidebar Rail"
                    description="Collapse sidebar into 76px avatar rail"
                    trailing={
                      <input
                        type="checkbox"
                        checked={sidebar.isCollapsed}
                        onChange={() => void runtime.toggleSidebarCollapsed()}
                      />
                    }
                  />
                </CardItems>
              </>
            )}

            {section === 'security' && (
              <>
                <div className="sand-row-2">
                  <CardField label="Default Security Preset">
                    <select
                      value={security}
                      onChange={(e) => setSecurity(e.target.value as SecurityPreset)}
                    >
                      <option value="auto_safe">Auto Safe</option>
                      <option value="strict_ask">Strict Ask</option>
                      <option value="full_auto">Full Auto</option>
                    </select>
                  </CardField>
                  <CardField label="Notification Webhook URL">
                    <input
                      placeholder="https://hooks.slack.com/services/..."
                      value={webhookUrl}
                      onChange={(e) => setWebhookUrl(e.target.value)}
                    />
                  </CardField>
                </div>

                <CardField label="Allowed Egress Hosts (comma separated)">
                  <input value={allowedHosts} onChange={(e) => setAllowedHosts(e.target.value)} />
                </CardField>

                <label className="sand-checkbox-row">
                  <input
                    type="checkbox"
                    checked={allowPrivateIps}
                    onChange={(e) => setAllowPrivateIps(e.target.checked)}
                  />
                  <span>Allow private/LAN IPs (required for Mac Studio LAN inference)</span>
                </label>

                <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                  <button
                    type="button"
                    className="sand-btn"
                    data-variant="primary"
                    disabled={saving}
                    onClick={() => void handleSaveDaemonAndModel()}
                  >
                    {saving ? 'Saving…' : 'Save Policy'}
                  </button>
                </div>

                <CardItems
                  title="Recent Sentinel Audit Trail"
                  action={
                    <IconButton
                      icon="refresh"
                      label="Refresh audit log"
                      size="sm"
                      onClick={() => void runtime.refreshSentinelAudits()}
                    />
                  }
                >
                  {state.audits.length === 0 ? (
                    <CardItem title="No audit events yet" />
                  ) : (
                    state.audits
                      .slice(0, 15)
                      .map((a) => (
                        <CardItem
                          key={a.id}
                          title={`${a.actor} · ${a.category} (${a.decision})`}
                          description={`${a.target} — ${a.reason}`}
                        />
                      ))
                  )}
                </CardItems>
              </>
            )}

            {section === 'mcp' && (
              <>
                <CardItems title="MCP Connectors">
                  {state.mcpServers.length === 0 ? (
                    <CardItem title="No MCP servers configured" />
                  ) : (
                    state.mcpServers.map((status) => {
                      const docReport = doctorReports[status.server.id];
                      const sourceBadge = status.source ? ` [${status.source}]` : '';
                      const descText = docReport
                        ? docReport.ok
                          ? `Doctor OK · ${docReport.tool_count} tools · ${docReport.latency_ms}ms · OAuth: ${docReport.oauth_status}`
                          : `Doctor FAIL (${docReport.latency_ms}ms): ${docReport.detail || 'Unknown error'}`
                        : status.connected
                          ? `${status.tools.length} tool(s) connected${sourceBadge}`
                          : `${status.error ?? 'Disconnected'}${sourceBadge}`;
                      return (
                        <CardItem
                          key={status.server.id}
                          title={status.server.name}
                          description={descText}
                          trailing={
                            <div style={{ display: 'flex', gap: '4px', alignItems: 'center' }}>
                              <button
                                type="button"
                                className="sand-btn"
                                data-size="sm"
                                disabled={doctorBusyId === status.server.id}
                                onClick={() => void runMcpDoctor(status.server.id)}
                              >
                                {doctorBusyId === status.server.id ? '诊断中…' : 'Doctor'}
                              </button>
                              <IconButton
                                icon="refresh"
                                label="Reconnect"
                                size="sm"
                                onClick={() =>
                                  void runtime.mainRpc
                                    .refreshMcpServer({ serverId: status.server.id })
                                    .then(() => runtime.refreshGlobalIntegrations())
                                }
                              />
                              <IconButton
                                icon="trash"
                                label="Remove"
                                size="sm"
                                onClick={() =>
                                  void runtime.mainRpc
                                    .deleteMcpServer({ serverId: status.server.id })
                                    .then(() => runtime.refreshGlobalIntegrations())
                                }
                              />
                            </div>
                          }
                        />
                      );
                    })
                  )}
                </CardItems>

                <form
                  onSubmit={(e) => void handleAddMcp(e)}
                  style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}
                >
                  <div className="sand-row-3">
                    <CardField label="Connector Name">
                      <input
                        placeholder="github"
                        value={mcpName}
                        onChange={(e) => setMcpName(e.target.value)}
                      />
                    </CardField>
                    <CardField label="Transport">
                      <select
                        value={mcpTransport}
                        onChange={(e) => setMcpTransport(e.target.value as 'stdio' | 'http')}
                      >
                        <option value="stdio">stdio</option>
                        <option value="http">http</option>
                      </select>
                    </CardField>
                    <CardField label={mcpTransport === 'stdio' ? 'Command' : 'URL'}>
                      <input
                        placeholder={mcpTransport === 'stdio' ? 'npx' : 'http://127.0.0.1:8888/mcp'}
                        value={mcpTarget}
                        onChange={(e) => setMcpTarget(e.target.value)}
                      />
                    </CardField>
                  </div>
                  {mcpTransport === 'stdio' && (
                    <CardField label="Arguments (space-separated)">
                      <input
                        placeholder="-y @modelcontextprotocol/server-github"
                        value={mcpArgs}
                        onChange={(e) => setMcpArgs(e.target.value)}
                      />
                    </CardField>
                  )}
                  <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                    <button
                      type="submit"
                      className="sand-btn"
                      data-variant="primary"
                      data-size="sm"
                    >
                      Connect MCP
                    </button>
                  </div>
                </form>

                <CardItems title="Lifecycle Hooks">
                  {state.hooks.length === 0 ? (
                    <CardItem title="No hooks configured" />
                  ) : (
                    state.hooks.map((hook) => (
                      <CardItem
                        key={hook.id}
                        title={`${hook.name} · ${hook.event}`}
                        description={hook.command ?? hook.webhook_url ?? ''}
                        trailing={
                          <IconButton
                            icon="trash"
                            label={`Delete ${hook.name}`}
                            size="sm"
                            onClick={() =>
                              void runtime.mainRpc
                                .deleteLifecycleHook({ hookId: hook.id })
                                .then(() => runtime.refreshGlobalIntegrations())
                            }
                          />
                        }
                      />
                    ))
                  )}
                </CardItems>

                <form
                  onSubmit={(e) => void handleAddHook(e)}
                  style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}
                >
                  <div className="sand-row-3">
                    <CardField label="Hook Name">
                      <input
                        placeholder="Cargo Check Guard"
                        value={hookName}
                        onChange={(e) => setHookName(e.target.value)}
                      />
                    </CardField>
                    <CardField label="Event">
                      <select value={hookEvent} onChange={(e) => setHookEvent(e.target.value)}>
                        <option value="PreToolUse">PreToolUse</option>
                        <option value="PostToolUse">PostToolUse</option>
                        <option value="SessionStart">SessionStart</option>
                        <option value="Stop">Stop</option>
                      </select>
                    </CardField>
                    <CardField label="Tool Matcher">
                      <input
                        placeholder="Write|Shell"
                        value={hookMatcher}
                        onChange={(e) => setHookMatcher(e.target.value)}
                      />
                    </CardField>
                  </div>
                  <CardField label="Shell Command">
                    <input
                      placeholder="echo Tool invoked >> /tmp/ea-hooks.log"
                      value={hookCmd}
                      onChange={(e) => setHookCmd(e.target.value)}
                    />
                  </CardField>
                  <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                    <button type="submit" className="sand-btn" data-size="sm">
                      Add Hook
                    </button>
                  </div>
                </form>
              </>
            )}

            {section === 'principals' && (
              <>
                <CardItems title="Enterprise Principals (SQLite)">
                  {state.principals.map((p) => (
                    <CardItem
                      key={p.id}
                      title={p.display_name}
                      description={`${p.role_title} · ${p.email} (${p.id})`}
                      trailing={
                        <div style={{ display: 'flex', gap: '6px', alignItems: 'center' }}>
                          {p.id !== state.activePrincipalId ? (
                            <button
                              type="button"
                              className="sand-btn"
                              data-size="sm"
                              onClick={() => void runtime.switchPrincipal(p.id)}
                            >
                              Switch
                            </button>
                          ) : (
                            <span style={{ fontSize: '11px', color: 'var(--sand-success-bright)' }}>
                              Active
                            </span>
                          )}
                          {state.principals.length > 1 && p.id !== state.activePrincipalId && (
                            <IconButton
                              icon="trash"
                              label={`Remove ${p.display_name}`}
                              size="sm"
                              onClick={() => {
                                void runtime.mainRpc
                                  .deleteEnterprisePrincipal({ principalId: p.id })
                                  .then(() => runtime.mainRpc.listEnterprisePrincipals())
                                  .then((principals) =>
                                    runtime.appStore.update((prev) => ({ ...prev, principals })),
                                  );
                              }}
                            />
                          )}
                        </div>
                      }
                    />
                  ))}
                </CardItems>

                <form
                  onSubmit={(e) => void handleAddPrincipal(e)}
                  style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}
                >
                  <div className="sand-row-2">
                    <CardField label="Principal ID">
                      <input
                        placeholder="usr_david"
                        value={pId}
                        onChange={(e) => setPId(e.target.value)}
                      />
                    </CardField>
                    <CardField label="Display Name">
                      <input
                        placeholder="David Kim"
                        value={pName}
                        onChange={(e) => setPName(e.target.value)}
                      />
                    </CardField>
                  </div>
                  <div className="sand-row-2">
                    <CardField label="Email">
                      <input
                        placeholder="david@enterprise.local"
                        value={pEmail}
                        onChange={(e) => setPEmail(e.target.value)}
                      />
                    </CardField>
                    <CardField label="Role Title">
                      <input
                        placeholder="Platform Engineer"
                        value={pRole}
                        onChange={(e) => setPRole(e.target.value)}
                      />
                    </CardField>
                  </div>
                  <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                    <button
                      type="submit"
                      className="sand-btn"
                      data-variant="primary"
                      data-size="sm"
                    >
                      Save Principal
                    </button>
                  </div>
                </form>
              </>
            )}
          </div>
        </section>
      </div>
    </div>
  );
};
