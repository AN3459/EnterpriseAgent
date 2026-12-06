/**
 * Authentic Grok Bot Two-Column Settings Window (`sand-settings-dialog`).
 * Left navigation rail switches cleanly between Models (full custom provider & model config),
 * Daemon Supervisor, Appearance (Sand Dark / Sand Light), Security & Audit, MCP & Hooks, and Principals.
 */
import React, { useEffect, useState } from 'react';
import type {
  McpDoctorReport,
  ProviderKind,
  SecurityPreset,
  SystemRole,
} from '../../../shared/ea-types.js';
import type { SettingsSectionId } from '../../app-runtime/index.js';
import { useAppRuntime, useAppState, useSidebarState } from '../../app-runtime/index.js';
import { LOCALE_META, SUPPORTED_LOCALES, useI18n } from '../../i18n/index.js';
import type { MessageKey } from '../../i18n/index.js';
import { canConfigureSystem, getSystemRoleLabel } from '../../bot-config-navigation/index.js';
import { AdminConsolePanel } from './admin-console-panel.js';
import { MemoryImportPanel } from './memory-import-panel.js';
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

const NAV_ITEMS: readonly { id: SettingsSectionId; labelKey: MessageKey; icon: IconName }[] = [
  { id: 'account', labelKey: 'settings.sections.account', icon: 'users' },
  { id: 'models', labelKey: 'settings.sections.models', icon: 'sparkles' },
  { id: 'daemon', labelKey: 'settings.sections.daemon', icon: 'cpu' },
  { id: 'appearance', labelKey: 'settings.sections.appearance', icon: 'sun' },
  { id: 'language', labelKey: 'settings.sections.language', icon: 'globe' },
  { id: 'security', labelKey: 'settings.sections.security', icon: 'shield' },
  { id: 'mcp', labelKey: 'settings.sections.mcp', icon: 'sliders' },
  { id: 'principals', labelKey: 'settings.sections.principals', icon: 'users' },
  { id: 'memory', labelKey: 'settings.sections.memory', icon: 'sparkles' },
  { id: 'notifications', labelKey: 'settings.sections.notifications', icon: 'bell' },
];

export const SettingsModal: React.FC<{ initialSection?: SettingsSectionId }> = ({
  initialSection = 'models',
}) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const { t, locale } = useI18n();

  const currentPrincipal = state.authSession?.principal ?? null;
  const isSysAdmin = canConfigureSystem(currentPrincipal);
  const isBotAdminOrAbove = isSysAdmin || currentPrincipal?.system_role === 'team_bot_admin';

  const visibleNavItems = NAV_ITEMS.filter((item) => {
    if (
      item.id === 'account' ||
      item.id === 'appearance' ||
      item.id === 'language' ||
      item.id === 'memory' ||
      item.id === 'notifications'
    ) {
      return true;
    }
    if (item.id === 'mcp') return isBotAdminOrAbove;
    return isSysAdmin;
  });

  const resolvedSection: SettingsSectionId = visibleNavItems.some((n) => n.id === initialSection)
    ? initialSection
    : (visibleNavItems[0]?.id ?? 'account');

  const [section, setSection] = useState<SettingsSectionId>(resolvedSection);

  // Daemon endpoint state
  const [daemonUrl, setDaemonUrl] = useState(
    state.endpointSettings?.daemonUrl ?? 'http://127.0.0.1:9800',
  );
  const [authToken, setAuthToken] = useState(state.endpointSettings?.authToken ?? '');
  const [logs, setLogs] = useState<string[]>(state.daemonStatus?.logs ?? []);
  const [workspaceRoots, setWorkspaceRoots] = useState(
    (state.daemonConfig?.workspace_roots ?? []).join('\n'),
  );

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
  const [notificationTestFeedback, setNotificationTestFeedback] = useState<string | null>(null);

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
  const [pEmpId, setPEmpId] = useState('');
  const [pName, setPName] = useState('');
  const [pEmail, setPEmail] = useState('');
  const [pRole, setPRole] = useState('');
  const [pDept, setPDept] = useState('');
  const [pSysRole, setPSysRole] = useState<SystemRole>('member');
  const [pPassword, setPPassword] = useState('');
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
        workspace_roots: workspaceRoots
          .split(/\r?\n/)
          .map((value) => value.trim())
          .filter(Boolean),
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
    if (!isSysAdmin || !pId.trim() || !pName.trim()) return;
    try {
      await runtime.mainRpc.upsertEnterprisePrincipal({
        id: pId.trim(),
        employee_id: pEmpId.trim() || undefined,
        display_name: pName.trim(),
        email: pEmail.trim(),
        role_title: pRole.trim() || 'Employee',
        department: pDept.trim() || undefined,
        system_role: pSysRole,
        password: pPassword.trim() || undefined,
      });
      const principals = await runtime.mainRpc.listEnterprisePrincipals();
      runtime.appStore.update((prev) => ({ ...prev, principals }));
      setPId('');
      setPEmpId('');
      setPName('');
      setPEmail('');
      setPRole('');
      setPDept('');
      setPSysRole('member');
      setPPassword('');
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  const currentNav = visibleNavItems.find((n) => n.id === section) ?? visibleNavItems[0];

  return (
    <div className="sand-dialog-scrim" onClick={() => runtime.openModal(null)}>
      <div
        className="sand-settings-dialog"
        role="dialog"
        aria-modal="true"
        onClick={(e) => e.stopPropagation()}
      >
        <nav className="sand-settings-nav" aria-label={t('settings.navAria')}>
          <div className="sand-settings-nav-title">{t('settings.navTitle')}</div>
          {visibleNavItems.map((item) => (
            <button
              key={item.id}
              type="button"
              className="sand-settings-nav-btn"
              data-active={section === item.id}
              onClick={() => setSection(item.id)}
            >
              <Icon name={item.icon} size="sm" />
              <span>{t(item.labelKey)}</span>
            </button>
          ))}
        </nav>

        <section className="sand-settings-content">
          <SettingsPaneHeader
            title={t(currentNav.labelKey)}
            trailing={
              <IconButton
                icon="close"
                label={t('settings.close')}
                shape="circle"
                onClick={() => runtime.openModal(null)}
              />
            }
          />

          <div className="sand-dialog-body">
            {section === 'account' && (
              <>
                <CardItems title={t('settings.account.profileTitle')}>
                  <CardItem
                    title={`${currentPrincipal?.display_name ?? t('settings.account.unknownEmployee')} (${currentPrincipal?.employee_id || currentPrincipal?.id || '—'})`}
                    description={`${currentPrincipal?.role_title || t('roles.member')}${currentPrincipal?.department ? ` · ${currentPrincipal.department}` : ''}`}
                    trailing={
                      <span className="sand-lead-pill">{getSystemRoleLabel(currentPrincipal)}</span>
                    }
                  />
                  {currentPrincipal?.email && (
                    <CardItem
                      title={t('settings.account.email')}
                      description={currentPrincipal.email}
                    />
                  )}
                  {currentPrincipal?.location && (
                    <CardItem
                      title={t('settings.account.location')}
                      description={`${currentPrincipal.location}${currentPrincipal.manager_name ? t('settings.account.locationWithManager', { manager: currentPrincipal.manager_name }) : ''}`}
                    />
                  )}
                </CardItems>

                <CardItems title={t('settings.account.permissionsTitle')}>
                  <CardItem
                    title={t('settings.account.modelAccess')}
                    description={
                      state.authSession?.capabilities.can_configure_system
                        ? t('settings.account.modelAccessGranted')
                        : t('settings.account.modelAccessLocked')
                    }
                  />
                  <CardItem
                    title={t('settings.account.teamBotAccess')}
                    description={
                      state.authSession?.capabilities.can_manage_team_bots
                        ? t('settings.account.teamBotGranted')
                        : t('settings.account.teamBotLocked')
                    }
                  />
                </CardItems>

                <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                  <button
                    type="button"
                    className="sand-btn"
                    data-variant="danger"
                    onClick={() => void runtime.logout()}
                  >
                    {t('settings.account.logout')}
                  </button>
                </div>
              </>
            )}

            {section === 'models' && isSysAdmin && (
              <>
                <div style={{ display: 'flex', gap: '8px', flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => applyPreset('deepseek')}
                  >
                    {t('settings.models.presetDeepSeek')}
                  </button>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => applyPreset('macstudio')}
                  >
                    {t('settings.models.presetMacStudio')}
                  </button>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => applyPreset('openai')}
                  >
                    {t('settings.models.presetOpenAI')}
                  </button>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => applyPreset('mock')}
                  >
                    {t('settings.models.presetMock')}
                  </button>
                </div>

                <div className="sand-row-2">
                  <CardField label={t('settings.models.providerProtocol')}>
                    <select
                      value={providerKind}
                      onChange={(e) => setProviderKind(e.target.value as ProviderKind)}
                    >
                      <option value="deep_seek">{t('settings.models.providerDeepSeek')}</option>
                      <option value="open_ai_compat">
                        {t('settings.models.providerOpenAICompat')}
                      </option>
                      <option value="mock">{t('settings.models.providerMock')}</option>
                    </select>
                  </CardField>
                  <CardField label={t('settings.models.customModelId')}>
                    <input
                      value={model}
                      placeholder={t('settings.models.customModelPlaceholder')}
                      onChange={(e) => setModel(e.target.value)}
                    />
                  </CardField>
                </div>

                <CardField
                  label={t('settings.models.baseUrl')}
                  hint={t('settings.models.baseUrlHint')}
                >
                  <input
                    value={baseUrl}
                    placeholder="https://api.deepseek.com/v1"
                    onChange={(e) => setBaseUrl(e.target.value)}
                  />
                </CardField>

                <PasswordField
                  label={t('settings.models.apiKey')}
                  hint={t('settings.models.apiKeyHint')}
                  placeholder={t('settings.models.apiKeyPlaceholder')}
                  value={apiKey}
                  onChange={setApiKey}
                />

                <div className="sand-row-3">
                  <CardField label={t('settings.models.contextWindow')}>
                    <input
                      type="number"
                      min={4096}
                      value={contextWindow}
                      onChange={(e) => setContextWindow(e.target.value)}
                    />
                  </CardField>
                  <CardField label={t('settings.models.maxOutputTokens')}>
                    <input
                      type="number"
                      min={256}
                      value={maxTokens}
                      onChange={(e) => setMaxTokens(e.target.value)}
                    />
                  </CardField>
                  <CardField label={t('settings.models.temperature')}>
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
                    {saving ? t('settings.models.applying') : t('settings.models.apply')}
                  </button>
                </div>
              </>
            )}

            {section === 'daemon' && isSysAdmin && (
              <>
                <CardItems title={t('settings.daemon.title')}>
                  <CardItem
                    title={
                      state.daemonStatus?.reachable
                        ? t('settings.daemon.connected', {
                            pid: String(state.daemonStatus.pid ?? t('settings.daemon.external')),
                          })
                        : t('settings.daemon.unreachable', {
                            error: state.daemonStatus?.lastError ?? t('settings.daemon.offline'),
                          })
                    }
                    description={`${state.daemonStatus?.binaryPath ?? t('settings.daemon.managedBinary')} · ${t('settings.daemon.portFixed')}`}
                    trailing={
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        onClick={() => void handleRestartDaemon()}
                      >
                        {t('settings.daemon.restart')}
                      </button>
                    }
                  />
                </CardItems>

                <div className="sand-row-2">
                  <CardField
                    label={t('settings.daemon.endpoint')}
                    hint={t('settings.daemon.endpointHint')}
                  >
                    <input value={daemonUrl} onChange={(e) => setDaemonUrl(e.target.value)} />
                  </CardField>
                  <PasswordField
                    label={t('settings.daemon.token')}
                    placeholder={t('settings.daemon.tokenPlaceholder')}
                    value={authToken}
                    onChange={setAuthToken}
                  />
                </div>

                <CardField
                  label={t('settings.daemon.workspaceRoots')}
                  hint={t('settings.daemon.workspaceRootsHint')}
                  asTextarea
                >
                  <textarea
                    className="sand-field-textarea"
                    rows={3}
                    placeholder={t('settings.daemon.workspaceRootsPlaceholder')}
                    value={workspaceRoots}
                    onChange={(e) => setWorkspaceRoots(e.target.value)}
                  />
                </CardField>

                <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                  <button
                    type="button"
                    className="sand-btn"
                    data-variant="primary"
                    disabled={saving}
                    onClick={() => void handleSaveDaemonAndModel()}
                  >
                    {saving ? t('common.saving') : t('settings.daemon.save')}
                  </button>
                </div>

                <div className="sand-card-group">
                  <span className="sand-card-group-title">{t('settings.daemon.logsTitle')}</span>
                  <pre className="sand-mono-box">
                    {logs.length > 0 ? logs.slice(-40).join('\n') : t('settings.daemon.noLogs')}
                  </pre>
                </div>
              </>
            )}

            {section === 'appearance' && (
              <>
                <CardItems title={t('settings.appearance.themeTitle')}>
                  <CardItem
                    leading={<Icon name="moon" size="md" />}
                    title={t('settings.appearance.darkTitle')}
                    description={t('settings.appearance.darkDesc')}
                    trailing={
                      <button
                        type="button"
                        className="sand-btn"
                        data-variant={state.theme === 'dark' ? 'primary' : undefined}
                        data-size="sm"
                        onClick={() => void runtime.setTheme('dark')}
                      >
                        {state.theme === 'dark' ? t('common.active') : t('common.select')}
                      </button>
                    }
                  />
                  <CardItem
                    leading={<Icon name="sun" size="md" />}
                    title={t('settings.appearance.lightTitle')}
                    description={t('settings.appearance.lightDesc')}
                    trailing={
                      <button
                        type="button"
                        className="sand-btn"
                        data-variant={state.theme === 'light' ? 'primary' : undefined}
                        data-size="sm"
                        onClick={() => void runtime.setTheme('light')}
                      >
                        {state.theme === 'light' ? t('common.active') : t('common.select')}
                      </button>
                    }
                  />
                </CardItems>

                <CardItems title={t('settings.appearance.layoutTitle')}>
                  <CardItem
                    title={t('settings.appearance.compactTitle')}
                    description={t('settings.appearance.compactDesc')}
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

            {section === 'language' && (
              <>
                <p
                  style={{
                    margin: 0,
                    fontSize: '12px',
                    lineHeight: '18px',
                    color: 'var(--sand-text-secondary)',
                  }}
                >
                  {t('settings.language.description')}
                </p>

                <CardItems title={t('settings.language.optionsTitle')}>
                  {SUPPORTED_LOCALES.map((code) => {
                    const meta = LOCALE_META[code];
                    const isActive = locale === code;
                    return (
                      <CardItem
                        key={code}
                        leading={<Icon name="globe" size="md" />}
                        title={meta.nativeName}
                        description={t('settings.language.useLanguage', {
                          language: meta.nativeName,
                        })}
                        trailing={
                          <button
                            type="button"
                            className="sand-btn"
                            data-variant={isActive ? 'primary' : undefined}
                            data-size="sm"
                            aria-pressed={isActive}
                            onClick={() => void runtime.setLocale(code)}
                          >
                            {isActive ? t('common.active') : t('common.select')}
                          </button>
                        }
                      />
                    );
                  })}
                </CardItems>

                <p
                  style={{
                    margin: 0,
                    fontSize: '12px',
                    lineHeight: '18px',
                    color: 'var(--sand-text-secondary)',
                  }}
                >
                  {t('settings.language.current', {
                    language: LOCALE_META[locale].nativeName,
                  })}{' '}
                  · {t('settings.language.savedHint')}
                </p>
              </>
            )}

            {section === 'security' && isSysAdmin && (
              <>
                <div className="sand-row-2">
                  <CardField label={t('settings.security.preset')}>
                    <select
                      value={security}
                      onChange={(e) => setSecurity(e.target.value as SecurityPreset)}
                    >
                      <option value="auto_safe">{t('settings.security.autoSafe')}</option>
                      <option value="strict_ask">{t('settings.security.strictAsk')}</option>
                      <option value="full_auto">{t('settings.security.fullAuto')}</option>
                    </select>
                  </CardField>
                  <CardField label={t('settings.security.webhook')}>
                    <input
                      placeholder="https://hooks.slack.com/services/..."
                      value={webhookUrl}
                      onChange={(e) => setWebhookUrl(e.target.value)}
                    />
                  </CardField>
                </div>

                <CardField label={t('settings.security.egressHosts')}>
                  <input value={allowedHosts} onChange={(e) => setAllowedHosts(e.target.value)} />
                </CardField>

                <label className="sand-checkbox-row">
                  <input
                    type="checkbox"
                    checked={allowPrivateIps}
                    onChange={(e) => setAllowPrivateIps(e.target.checked)}
                  />
                  <span>{t('settings.security.allowPrivate')}</span>
                </label>

                <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                  <button
                    type="button"
                    className="sand-btn"
                    data-variant="primary"
                    disabled={saving}
                    onClick={() => void handleSaveDaemonAndModel()}
                  >
                    {saving ? t('common.saving') : t('settings.security.savePolicy')}
                  </button>
                </div>

                <CardItems
                  title={t('settings.security.auditTitle')}
                  action={
                    <IconButton
                      icon="refresh"
                      label={t('settings.security.refreshAudit')}
                      size="sm"
                      onClick={() => void runtime.refreshSentinelAudits()}
                    />
                  }
                >
                  {state.audits.length === 0 ? (
                    <CardItem title={t('settings.security.noAudits')} />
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

            {section === 'mcp' && isBotAdminOrAbove && (
              <>
                <CardItems title={t('settings.mcp.title')}>
                  {state.mcpServers.length === 0 ? (
                    <CardItem title={t('settings.mcp.empty')} />
                  ) : (
                    state.mcpServers.map((status) => {
                      const docReport = doctorReports[status.server.id];
                      const sourceBadge = status.source ? ` [${status.source}]` : '';
                      const descText = docReport
                        ? docReport.ok
                          ? `${t('settings.mcp.doctorOk', {
                              latency: docReport.latency_ms,
                              oauth: docReport.oauth_status,
                            })} · ${t('settings.mcp.connectedTools', {
                              count: docReport.tool_count,
                            })}`
                          : t('settings.mcp.doctorFail', {
                              latency: docReport.latency_ms,
                              detail: docReport.detail || t('common.unknownError'),
                            })
                        : status.connected
                          ? `${t('settings.mcp.connectedTools', { count: status.tools.length })}${sourceBadge}`
                          : `${status.error ?? t('settings.mcp.disconnected')}${sourceBadge}`;
                      return (
                        <CardItem
                          key={status.server.id}
                          title={status.server.name}
                          description={descText}
                          trailing={
                            isSysAdmin ? (
                              <div style={{ display: 'flex', gap: '4px', alignItems: 'center' }}>
                                <button
                                  type="button"
                                  className="sand-btn"
                                  data-size="sm"
                                  disabled={doctorBusyId === status.server.id}
                                  onClick={() => void runMcpDoctor(status.server.id)}
                                >
                                  {doctorBusyId === status.server.id
                                    ? t('settings.mcp.diagnosing')
                                    : t('settings.mcp.doctor')}
                                </button>
                                <IconButton
                                  icon="refresh"
                                  label={t('settings.mcp.reconnect')}
                                  size="sm"
                                  onClick={() =>
                                    void runtime.mainRpc
                                      .refreshMcpServer({ serverId: status.server.id })
                                      .then(() => runtime.refreshGlobalIntegrations())
                                  }
                                />
                                <IconButton
                                  icon="trash"
                                  label={t('settings.mcp.remove')}
                                  size="sm"
                                  onClick={() =>
                                    void runtime.mainRpc
                                      .deleteMcpServer({ serverId: status.server.id })
                                      .then(() => runtime.refreshGlobalIntegrations())
                                  }
                                />
                              </div>
                            ) : (
                              <span className="sand-nav-badge">
                                {status.connected
                                  ? t('settings.mcp.available')
                                  : t('settings.mcp.offline')}
                              </span>
                            )
                          }
                        />
                      );
                    })
                  )}
                </CardItems>

                {isSysAdmin && (
                  <>
                    <form
                      onSubmit={(e) => void handleAddMcp(e)}
                      style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}
                    >
                      <div className="sand-row-3">
                        <CardField label={t('settings.mcp.connectorName')}>
                          <input
                            placeholder={t('settings.mcp.connectorNamePlaceholder')}
                            value={mcpName}
                            onChange={(e) => setMcpName(e.target.value)}
                          />
                        </CardField>
                        <CardField label={t('settings.mcp.transport')}>
                          <select
                            value={mcpTransport}
                            onChange={(e) => setMcpTransport(e.target.value as 'stdio' | 'http')}
                          >
                            <option value="stdio">stdio</option>
                            <option value="http">http</option>
                          </select>
                        </CardField>
                        <CardField
                          label={
                            mcpTransport === 'stdio'
                              ? t('settings.mcp.command')
                              : t('settings.mcp.url')
                          }
                        >
                          <input
                            placeholder={
                              mcpTransport === 'stdio'
                                ? t('settings.mcp.commandPlaceholder')
                                : t('settings.mcp.urlPlaceholder')
                            }
                            value={mcpTarget}
                            onChange={(e) => setMcpTarget(e.target.value)}
                          />
                        </CardField>
                      </div>
                      {mcpTransport === 'stdio' && (
                        <CardField label={t('settings.mcp.arguments')}>
                          <input
                            placeholder={t('settings.mcp.argumentsPlaceholder')}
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
                          {t('settings.mcp.connect')}
                        </button>
                      </div>
                    </form>

                    <CardItems title={t('settings.mcp.hooksTitle')}>
                      {state.hooks.length === 0 ? (
                        <CardItem title={t('settings.mcp.noHooks')} />
                      ) : (
                        state.hooks.map((hook) => (
                          <CardItem
                            key={hook.id}
                            title={`${hook.name} · ${hook.event}`}
                            description={hook.command ?? hook.webhook_url ?? ''}
                            trailing={
                              <IconButton
                                icon="trash"
                                label={t('settings.mcp.deleteHook', { name: hook.name })}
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
                        <CardField label={t('settings.mcp.hookName')}>
                          <input
                            placeholder={t('settings.mcp.hookNamePlaceholder')}
                            value={hookName}
                            onChange={(e) => setHookName(e.target.value)}
                          />
                        </CardField>
                        <CardField label={t('settings.mcp.event')}>
                          <select value={hookEvent} onChange={(e) => setHookEvent(e.target.value)}>
                            <option value="PreToolUse">PreToolUse</option>
                            <option value="PostToolUse">PostToolUse</option>
                            <option value="SessionStart">SessionStart</option>
                            <option value="Stop">Stop</option>
                          </select>
                        </CardField>
                        <CardField label={t('settings.mcp.toolMatcher')}>
                          <input
                            placeholder={t('settings.mcp.toolMatcherPlaceholder')}
                            value={hookMatcher}
                            onChange={(e) => setHookMatcher(e.target.value)}
                          />
                        </CardField>
                      </div>
                      <CardField label={t('settings.mcp.shellCommand')}>
                        <input
                          placeholder={t('settings.mcp.shellCommandPlaceholder')}
                          value={hookCmd}
                          onChange={(e) => setHookCmd(e.target.value)}
                        />
                      </CardField>
                      <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                        <button type="submit" className="sand-btn" data-size="sm">
                          {t('settings.mcp.addHook')}
                        </button>
                      </div>
                    </form>
                  </>
                )}
              </>
            )}

            {section === 'memory' && <MemoryImportPanel />}
            {section === 'notifications' && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: '14px' }}>
                <h3 style={{ margin: 0 }}>{t('settings.notifications.title')}</h3>
                {(
                  [
                    ['minimizeToTray', 'settings.notifications.minimizeToTray'],
                    ['desktopNotifications', 'settings.notifications.desktopNotifications'],
                    ['notificationSound', 'settings.notifications.notificationSound'],
                    ['doNotDisturb', 'settings.notifications.doNotDisturb'],
                  ] as const
                ).map(([key, label]) => (
                  <label key={key} className="sand-checkbox-row">
                    <input
                      type="checkbox"
                      checked={state.notificationPreferences?.[key] ?? false}
                      onChange={(e) =>
                        void runtime.updateNotificationPreferences({ [key]: e.target.checked })
                      }
                    />
                    <span>{t(label)}</span>
                  </label>
                ))}
                <div style={{ display: 'flex', alignItems: 'center', gap: '8px', flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className="sand-btn"
                    data-variant="primary"
                    data-size="sm"
                    onClick={() => {
                      void runtime.sendTestNotification().then((delivery) => {
                        const key =
                          delivery.deliveredVia === 'macos_osascript'
                            ? 'settings.notifications.testDeliveryMacos'
                            : delivery.deliveredVia === 'win_balloon'
                              ? 'settings.notifications.testDeliveryWindows'
                              : delivery.deliveredVia === 'electron'
                                ? 'settings.notifications.testDeliveryElectron'
                                : 'settings.notifications.testDeliveryBlocked';
                        setNotificationTestFeedback(t(key));
                      });
                    }}
                  >
                    {t('settings.notifications.test')}
                  </button>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => void runtime.mainRpc.openSystemNotificationSettings()}
                  >
                    {t('settings.notifications.openSystemNotificationSettings')}
                  </button>
                  {notificationTestFeedback && (
                    <span className="sand-notification-delivery-feedback">
                      {notificationTestFeedback}
                    </span>
                  )}
                </div>
              </div>
            )}
            {section === 'principals' && isSysAdmin && <AdminConsolePanel />}
            {section === 'memory' && <MemoryImportPanel />}
            {section === 'notifications' && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: '14px' }}>
                <h3 style={{ margin: 0 }}>{t('settings.notifications.title')}</h3>
                {(
                  [
                    ['minimizeToTray', 'settings.notifications.minimizeToTray'],
                    ['desktopNotifications', 'settings.notifications.desktopNotifications'],
                    ['notificationSound', 'settings.notifications.notificationSound'],
                    ['doNotDisturb', 'settings.notifications.doNotDisturb'],
                  ] as const
                ).map(([key, label]) => (
                  <label key={key} className="sand-checkbox-row">
                    <input
                      type="checkbox"
                      checked={state.notificationPreferences?.[key] ?? false}
                      onChange={(e) =>
                        void runtime.updateNotificationPreferences({ [key]: e.target.checked })
                      }
                    />
                    <span>{t(label)}</span>
                  </label>
                ))}
                <div>
                  <button
                    type="button"
                    className="sand-btn"
                    data-variant="primary"
                    data-size="sm"
                    onClick={() => void runtime.sendTestNotification()}
                  >
                    {t('settings.notifications.test')}
                  </button>
                </div>
              </div>
            )}
            {section === 'principals' && isSysAdmin && (
              <>
                <CardItems title={t('settings.principals.title')}>
                  {state.principals.map((p) => (
                    <CardItem
                      key={p.id}
                      title={`${p.display_name} (${p.employee_id || p.id})`}
                      description={`${p.role_title}${p.department ? ` · ${p.department}` : ''} · ${p.email} · ${getSystemRoleLabel(p)}`}
                      trailing={
                        <div style={{ display: 'flex', gap: '6px', alignItems: 'center' }}>
                          {p.id === state.activePrincipalId ? (
                            <span style={{ fontSize: '11px', color: 'var(--sand-success-bright)' }}>
                              {t('settings.principals.current')}
                            </span>
                          ) : (
                            state.principals.length > 1 && (
                              <IconButton
                                icon="trash"
                                label={t('settings.principals.delete', {
                                  name: p.display_name,
                                })}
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
                            )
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
                  <div className="sand-row-3">
                    <CardField label={t('settings.principals.principalId')}>
                      <input
                        placeholder={t('settings.principals.principalIdPlaceholder')}
                        value={pId}
                        onChange={(e) => setPId(e.target.value)}
                      />
                    </CardField>
                    <CardField label={t('settings.principals.employeeId')}>
                      <input
                        placeholder={t('settings.principals.employeeIdPlaceholder')}
                        value={pEmpId}
                        onChange={(e) => setPEmpId(e.target.value)}
                      />
                    </CardField>
                    <CardField label={t('settings.principals.displayName')}>
                      <input
                        placeholder={t('settings.principals.displayNamePlaceholder')}
                        value={pName}
                        onChange={(e) => setPName(e.target.value)}
                      />
                    </CardField>
                  </div>
                  <div className="sand-row-3">
                    <CardField label={t('settings.principals.email')}>
                      <input
                        placeholder={t('settings.principals.emailPlaceholder')}
                        value={pEmail}
                        onChange={(e) => setPEmail(e.target.value)}
                      />
                    </CardField>
                    <CardField label={t('settings.principals.department')}>
                      <input
                        placeholder={t('settings.principals.departmentPlaceholder')}
                        value={pDept}
                        onChange={(e) => setPDept(e.target.value)}
                      />
                    </CardField>
                    <CardField label={t('settings.principals.roleTitle')}>
                      <input
                        placeholder={t('settings.principals.roleTitlePlaceholder')}
                        value={pRole}
                        onChange={(e) => setPRole(e.target.value)}
                      />
                    </CardField>
                  </div>
                  <div className="sand-row-2">
                    <CardField label={t('settings.principals.systemRole')}>
                      <select
                        value={pSysRole}
                        onChange={(e) => setPSysRole(e.target.value as SystemRole)}
                      >
                        <option value="member">{t('settings.principals.roleMember')}</option>
                        <option value="team_bot_admin">
                          {t('settings.principals.roleTeamBotAdmin')}
                        </option>
                        <option value="system_admin">
                          {t('settings.principals.roleSystemAdmin')}
                        </option>
                      </select>
                    </CardField>
                    <CardField label={t('settings.principals.initialPassword')}>
                      <input
                        type="password"
                        placeholder={t('settings.principals.initialPasswordPlaceholder')}
                        value={pPassword}
                        onChange={(e) => setPPassword(e.target.value)}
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
                      {t('settings.principals.save')}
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
