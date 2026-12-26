/**
 * Authentic Grok Bot Two-Column Settings Window (`sand-settings-dialog`).
 * Left navigation rail switches cleanly between Models (full custom provider & model config),
 * Daemon Supervisor, Appearance (Sand Dark / Sand Light), Security & Audit, and Principals.
 */
import React, { useEffect, useId, useState } from 'react';
import type {
  DaemonReadiness,
  ProactivePreferences,
  ProviderKind,
  SecurityPreset,
} from '../../../shared/ea-types.js';
import type { SettingsSectionId } from '../../app-runtime/index.js';
import { useAppRuntime, useAppState, useSidebarState } from '../../app-runtime/index.js';
import { LOCALE_META, SUPPORTED_LOCALES, useI18n } from '../../i18n/index.js';
import type { MessageKey } from '../../i18n/index.js';
import { canConfigureSystem, canCreateTeamBot, getSystemRoleLabel } from '../../bot-config-navigation/index.js';
import { AccountEmailEditor } from './account-email-editor.js';
import { AccountPasswordEditor } from './account-password-editor.js';
import { AdminConsolePanel } from './admin-console-panel.js';
import { OfficeTemplatesPanel } from './office-templates-panel.js';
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
  { id: 'office', labelKey: 'settings.sections.office', icon: 'file-text' },
  { id: 'principals', labelKey: 'settings.sections.principals', icon: 'users' },
  { id: 'notifications', labelKey: 'settings.sections.notifications', icon: 'bell' },
];

export const SettingsModal: React.FC<{ initialSection?: SettingsSectionId }> = ({
  initialSection = 'models',
}) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const { t, locale } = useI18n();
  const titleId = useId();

  const currentPrincipal = state.authSession?.principal ?? null;
  const isSysAdmin = canConfigureSystem(currentPrincipal);
  const canCreate = canCreateTeamBot(currentPrincipal);
  const isDeptAdmin = Boolean(
    currentPrincipal &&
      (state.departments ?? []).some(
        (d) =>
          d.status === 'active' &&
          (d.can_manage ||
            d.owner_principal_id === currentPrincipal.id ||
            d.members.some(
              (m) => m.principal_id === currentPrincipal.id && m.role === 'admin',
            )),
      ),
  );

  const visibleNavItems = NAV_ITEMS.filter((item) => {
    if (
      item.id === 'account' ||
      item.id === 'appearance' ||
      item.id === 'language' ||
      item.id === 'notifications'
    ) {
      return true;
    }
    if (item.id === 'principals') return canCreate || isDeptAdmin;
    return item.id === 'office' ? canCreate : isSysAdmin;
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
  const studio = cfg?.inference?.mac_studio_preset;
  const [providerKind, setProviderKind] = useState<ProviderKind>(cfg?.provider.kind ?? 'deep_seek');
  const [baseUrl, setBaseUrl] = useState(cfg?.provider.base_url ?? 'https://api.deepseek.com/v1');
  const [model, setModel] = useState(cfg?.provider.model ?? 'deepseek-chat');
  const [apiKey, setApiKey] = useState(cfg?.provider.api_key ?? '');
  const [contextWindow, setContextWindow] = useState(
    String(cfg?.provider.context_window ?? 128000),
  );
  const [maxTokens, setMaxTokens] = useState(String(cfg?.provider.max_output_tokens ?? 8192));
  const [temperature, setTemperature] = useState(String(cfg?.provider.temperature ?? 0.2));

  // Unedited scheduler limits follow the daemon even if settings load after mount.
  const [contextOverride, setContextOverride] = useState<string>();
  const [outputOverride, setOutputOverride] = useState<string>();
  const taskWindow = contextOverride ?? String(cfg?.inference?.task_context_tokens ?? 32768);
  const taskOutput = outputOverride ?? String(cfg?.inference?.task_output_tokens ?? 4096);
  const effectiveWindow = Math.min(Number(contextWindow), Number(taskWindow));
  const effectiveOutput = Math.min(Number(maxTokens), Number(taskOutput));
  const validLimits = [contextWindow, maxTokens, taskWindow, taskOutput].every((value) =>
    Number.isInteger(Number(value)) && Number(value) > 0 && Number(value) <= 0xffff_ffff,
  ) && Number(contextWindow) >= 4096 && Number(maxTokens) >= 256 &&
    Number(maxTokens) < Number(contextWindow) && Number(taskOutput) < Number(taskWindow);

  // Security & Egress state
  const [security, setSecurity] = useState<SecurityPreset>(cfg?.security ?? 'auto_safe');
  const [allowedHosts, setAllowedHosts] = useState((cfg?.allowed_egress_hosts ?? []).join(', '));
  const [allowPrivateIps, setAllowPrivateIps] = useState(cfg?.allow_private_egress_ips ?? false);
  const [webhookUrl, setWebhookUrl] = useState(cfg?.notification_webhook_url ?? '');
  const [deploymentMode, setDeploymentMode] = useState<'legacy' | 'enterprise'>(
    cfg?.enterprise?.mode ?? 'legacy',
  );
  const [allowPersonalAgent, setAllowPersonalAgent] = useState(
    cfg?.enterprise?.personal_agent_enabled ?? true,
  );
  const [allowTeamBots, setAllowTeamBots] = useState(cfg?.enterprise?.team_bot_enabled ?? true);
  const [allowCloudFallback, setAllowCloudFallback] = useState(
    cfg?.enterprise?.cloud_fallback_enabled ?? true,
  );
  const [maxInFlight, setMaxInFlight] = useState(String(cfg?.inference?.max_in_flight ?? 2));
  const [autoCompact, setAutoCompact] = useState(cfg?.inference?.automatic_compaction ?? true);
  const [conversationWrites, setConversationWrites] = useState(
    cfg?.inference?.conversation_memory_writes ?? true,
  );
  const [automaticMemory, setAutomaticMemory] = useState(cfg?.inference?.automatic_personal_memory ?? true);
  const [segments,setSegments] = useState(cfg?.inference?.max_task_segments ?? 1);
  const [maxPending, setMaxPending] = useState(String(cfg?.inference?.max_pending ?? 16));
  const [backgroundIdleOnly, setBackgroundIdleOnly] = useState(
    cfg?.inference?.background_idle_only ?? true,
  );
  const [readiness, setReadiness] = useState<DaemonReadiness | null>(null);
  const [proactivePrefs, setProactivePrefs] = useState<ProactivePreferences>({
    timezone: 'UTC',
    quiet_start_hour: null,
    quiet_end_hour: null,
    cooldown_secs: 60,
  });
  const [proactiveSaved, setProactiveSaved] = useState(false);
  const [saving, setSaving] = useState(false);
  const [notificationTestFeedback, setNotificationTestFeedback] = useState<string | null>(null);

  // Hook form
  const [hookName, setHookName] = useState('');
  const [hookEvent, setHookEvent] = useState('PreToolUse');
  const [hookMatcher, setHookMatcher] = useState('');
  const [hookCmd, setHookCmd] = useState('');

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
    if (section === 'daemon' && isSysAdmin) {
      void runtime.getDaemonReadiness().then((next) => {
        if (next) setReadiness(next);
      });
    }
    if (section === 'notifications') {
      void runtime.getProactivePreferences().then((next) => {
        if (next) setProactivePrefs(next);
      });
    }
  }, [isSysAdmin, section, runtime, state.selectedSessionId]);

  const applyPreset = (preset: 'deepseek' | 'macstudio' | 'openai' | 'mock') => {
    setApiKey('');
    if (preset === 'deepseek') {
      setProviderKind('deep_seek');
      setBaseUrl('https://api.deepseek.com/v1');
      setModel('deepseek-chat');
      setContextWindow('128000');
      setMaxTokens('8192');
    } else if (preset === 'macstudio') {
      if (!studio) return;
      setProviderKind(studio.kind);
      setBaseUrl(studio.base_url);
      setModel(studio.model);
      setContextWindow(String(studio.context_window));
      setMaxTokens(String(studio.max_output_tokens));
      setTemperature(String(studio.temperature ?? 0.2));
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
    if (!validLimits) {
      runtime.setError(t('settings.models.invalidBudget'));
      return;
    }
    setSaving(true);
    try {
      const { serverChanged } = await runtime.saveDaemonEndpoint({
        daemonUrl: daemonUrl.trim(),
        authToken: authToken.trim(),
      });
      if (serverChanged) return;
      await runtime.mainRpc.updateDaemonConfig({
        enterprise: {
          mode: deploymentMode,
          personal_agent_enabled: allowPersonalAgent,
          personal_routines_enabled: cfg?.enterprise?.personal_routines_enabled ?? allowPersonalAgent,
          personal_connectors_enabled:
            cfg?.enterprise?.personal_connectors_enabled ?? allowPersonalAgent,
          team_bot_enabled: allowTeamBots,
          group_chat_enabled: cfg?.enterprise?.group_chat_enabled ?? true,
          group_boro_enabled: cfg?.enterprise?.group_boro_enabled ?? allowPersonalAgent,
          cloud_fallback_enabled: allowCloudFallback,
        },
        inference: {
          max_in_flight: Math.max(1, Number(maxInFlight) || 2),
          max_heavy_test_runners: cfg?.inference?.max_heavy_test_runners ?? 1,
          max_heavy_tasks_per_user: cfg?.inference?.max_heavy_tasks_per_user ?? 2,
          max_subagents_per_task: cfg?.inference?.max_subagents_per_task ?? 2,
          interactive_context_tokens: cfg?.inference?.interactive_context_tokens ?? 16384,
          task_context_tokens: Number(taskWindow),
          interactive_output_tokens: cfg?.inference?.interactive_output_tokens ?? 1024,
          task_output_tokens: Number(taskOutput),
          automatic_compaction: autoCompact,
          conversation_memory_writes: conversationWrites,
          automatic_personal_memory: automaticMemory,
          max_task_segments: segments,
          max_pending: Math.max(1, Number(maxPending) || 16),
          background_idle_only: backgroundIdleOnly,
          ...(studio ? { mac_studio_preset: studio } : {}),
        },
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

  const currentNav = visibleNavItems.find((n) => n.id === section) ?? visibleNavItems[0];

  return (
    <div className="sand-dialog-scrim" onClick={() => runtime.openModal(null)}>
      <div
        className="sand-settings-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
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
            titleId={titleId}
            trailing={
              <IconButton
                icon="close"
                label={t('settings.close')}
                shape="circle"
                onClick={() => runtime.openModal(null)}
              />
            }
          />

          <div className="sand-dialog-body" key={section}>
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
                  {currentPrincipal && (
                    <AccountEmailEditor key={currentPrincipal.id} email={currentPrincipal.email} />
                  )}
                  {currentPrincipal?.location && (
                    <CardItem
                      title={t('settings.account.location')}
                      description={`${currentPrincipal.location}${currentPrincipal.manager_name ? t('settings.account.locationWithManager', { manager: currentPrincipal.manager_name }) : ''}`}
                    />
                  )}
                </CardItems>

                {currentPrincipal && <AccountPasswordEditor key={currentPrincipal.id} />}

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
                    disabled={!studio}
                    title={!studio ? t('settings.models.studioUnavailable') : studio.model}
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
                      onChange={(e) => { setApiKey(''); setProviderKind(e.target.value as ProviderKind); }}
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
                    onChange={(e) => { setApiKey(''); setBaseUrl(e.target.value); }}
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

                <div className="sand-row-2">
                  <CardField label={t('settings.models.taskContext')}>
                    <input type="number" min={2} data-testid="task-window" value={taskWindow}
                      onChange={(e) => setContextOverride(e.target.value)} />
                  </CardField>
                  <CardField label={t('settings.models.taskOutput')}>
                    <input type="number" min={1} data-testid="task-output" value={taskOutput}
                      onChange={(e) => setOutputOverride(e.target.value)} />
                  </CardField>
                </div>
                <div className="sand-field-hint" data-testid="task-budget" aria-live="polite">
                  {validLimits ? t('settings.models.taskBudget', {
                    input: (effectiveWindow - effectiveOutput).toLocaleString(locale),
                    output: effectiveOutput.toLocaleString(locale),
                  }) : <span role="alert">{t('settings.models.invalidBudget')}</span>}
                </div>

                <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: '4px' }}>
                  <button
                    type="button"
                    className="sand-btn"
                    data-variant="primary"
                    disabled={saving || !validLimits}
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
                  {readiness && (
                    <CardItem
                      title={t('settings.daemon.readinessTitle')}
                      description={t('settings.daemon.readinessState', {
                        mode: readiness.deployment_mode ?? deploymentMode,
                        checks: readiness.enterprise_prerequisites_ok
                          ? t('settings.daemon.checksPass')
                          : t('settings.daemon.checksFail'),
                        status: readiness.draining
                          ? t('adminConsole.opsDrainActive')
                          : t('adminConsole.opsDrainInactive'),
                      })}
                      trailing={
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          data-testid="settings-daemon-drain-btn"
                          onClick={() =>
                            void runtime
                              .setDaemonDrain(!readiness.draining)
                              .then(() => runtime.getDaemonReadiness())
                              .then((next) => {
                                if (next) setReadiness(next);
                              })
                          }
                        >
                          {readiness.draining
                            ? t('adminConsole.opsDrainDisableBtn')
                            : t('adminConsole.opsDrainEnableBtn')}
                        </button>
                      }
                    />
                  )}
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

                <CardItems title={t('settings.security.enterpriseSectionTitle')}>
                  <div className="sand-row-2">
                    <CardField label={t('settings.security.deploymentMode')}>
                      <select
                        data-testid="settings-deployment-mode"
                        value={deploymentMode}
                        onChange={(e) =>
                          setDeploymentMode(e.target.value as 'legacy' | 'enterprise')
                        }
                      >
                        <option value="legacy">{t('settings.security.modeLegacy')}</option>
                        <option value="enterprise">{t('settings.security.modeEnterprise')}</option>
                      </select>
                    </CardField>
                    <CardField label={t('settings.security.maxInFlight')}>
                      <input
                        type="number"
                        min={1}
                        value={maxInFlight}
                        onChange={(e) => setMaxInFlight(e.target.value)}
                      />
                    </CardField>
                  </div>
                  <div data-testid="conversation-controls">
                    <label className="sand-checkbox-row">
                      <input type="checkbox" checked={autoCompact}
                        onChange={(e) => setAutoCompact(e.target.checked)} />
                      <span>{t('settings.security.automaticCompaction')}</span>
                    </label>
                    <label className="sand-checkbox-row">
                      <input type="checkbox" checked={conversationWrites}
                        onChange={(e) => setConversationWrites(e.target.checked)} />
                      <span>{t('settings.security.conversationWrites')}</span>
                    </label>
                    <label className="sand-checkbox-row">
                      <input type="checkbox" checked={conversationWrites && automaticMemory} disabled={!conversationWrites}
                        onChange={(e) => setAutomaticMemory(e.target.checked)} />
                      <span>{t('settings.security.automaticPersonalMemory')}</span>
                    </label>
                  </div>
                  <CardField label={t('settings.security.segments')}>
                    <select data-testid="segment-limit" value={segments} onChange={e=>setSegments(Number(e.target.value))}>
                      {[1,2,3,4].map(n=><option key={n} value={n}>{t('settings.security.segmentLimit',{n:String(n),calls:String(n*64),tokens:(n*65536).toLocaleString(locale)})}</option>)}
                    </select>
                  </CardField>
                  <div className="sand-row-2">
                    <CardField label={t('settings.security.maxPending')}>
                      <input
                        type="number"
                        min={1}
                        value={maxPending}
                        onChange={(e) => setMaxPending(e.target.value)}
                      />
                    </CardField>
                    <div style={{ display: 'flex', flexDirection: 'column', gap: '8px', justifyContent: 'center' }}>
                      <label className="sand-checkbox-row">
                        <input
                          type="checkbox"
                          checked={allowPersonalAgent}
                          onChange={(e) => setAllowPersonalAgent(e.target.checked)}
                        />
                        <span>{t('settings.security.allowPersonalAgent')}</span>
                      </label>
                      <label className="sand-checkbox-row">
                        <input
                          type="checkbox"
                          checked={allowTeamBots}
                          onChange={(e) => setAllowTeamBots(e.target.checked)}
                        />
                        <span>{t('settings.security.allowTeamBots')}</span>
                      </label>
                      <label className="sand-checkbox-row">
                        <input
                          type="checkbox"
                          checked={allowCloudFallback}
                          onChange={(e) => setAllowCloudFallback(e.target.checked)}
                        />
                        <span>{t('settings.security.allowCloudFallback')}</span>
                      </label>
                      <label className="sand-checkbox-row">
                        <input
                          type="checkbox"
                          checked={backgroundIdleOnly}
                          onChange={(e) => setBackgroundIdleOnly(e.target.checked)}
                        />
                        <span>{t('settings.security.backgroundIdleOnly')}</span>
                      </label>
                    </div>
                  </div>
                </CardItems>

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

            {section === 'notifications' && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: '14px' }}>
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

                <CardItems title={t('settings.notifications.proactiveTitle')}>
                  <div className="sand-row-2">
                    <CardField label={t('settings.notifications.proactiveTimezone')}>
                      <input
                        value={proactivePrefs.timezone}
                        onChange={(e) => {
                          setProactiveSaved(false);
                          setProactivePrefs((prev) => ({ ...prev, timezone: e.target.value }));
                        }}
                      />
                    </CardField>
                    <CardField label={t('settings.notifications.proactiveCooldown')}>
                      <input
                        type="number"
                        min={0}
                        value={String(proactivePrefs.cooldown_secs)}
                        onChange={(e) => {
                          setProactiveSaved(false);
                          setProactivePrefs((prev) => ({
                            ...prev,
                            cooldown_secs: Math.max(0, Number(e.target.value) || 0),
                          }));
                        }}
                      />
                    </CardField>
                  </div>
                  <div className="sand-row-2">
                    <CardField label={t('settings.notifications.proactiveQuietStart')}>
                      <input
                        type="number"
                        min={0}
                        max={23}
                        value={proactivePrefs.quiet_start_hour ?? ''}
                        onChange={(e) => {
                          setProactiveSaved(false);
                          setProactivePrefs((prev) => ({
                            ...prev,
                            quiet_start_hour:
                              e.target.value === '' ? null : Math.min(23, Math.max(0, Number(e.target.value))),
                          }));
                        }}
                      />
                    </CardField>
                    <CardField label={t('settings.notifications.proactiveQuietEnd')}>
                      <input
                        type="number"
                        min={0}
                        max={23}
                        value={proactivePrefs.quiet_end_hour ?? ''}
                        onChange={(e) => {
                          setProactiveSaved(false);
                          setProactivePrefs((prev) => ({
                            ...prev,
                            quiet_end_hour:
                              e.target.value === '' ? null : Math.min(23, Math.max(0, Number(e.target.value))),
                          }));
                        }}
                      />
                    </CardField>
                  </div>
                  <div style={{ display: 'flex', alignItems: 'center', gap: '8px', justifyContent: 'flex-end' }}>
                    {proactiveSaved && (
                      <span className="sand-notification-delivery-feedback">
                        {t('settings.notifications.proactiveSaved')}
                      </span>
                    )}
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      data-testid="settings-proactive-save"
                      onClick={() => {
                        void runtime
                          .updateProactivePreferences({
                            timezone: proactivePrefs.timezone.trim() || 'UTC',
                            quiet_start_hour: proactivePrefs.quiet_start_hour ?? null,
                            quiet_end_hour: proactivePrefs.quiet_end_hour ?? null,
                            cooldown_secs: proactivePrefs.cooldown_secs,
                          })
                          .then((next) => {
                            setProactivePrefs(next);
                            setProactiveSaved(true);
                          });
                      }}
                    >
                      {t('settings.notifications.proactiveSave')}
                    </button>
                  </div>
                </CardItems>
              </div>
            )}
            {section === 'office' && canCreate && <OfficeTemplatesPanel />}
            {section === 'principals' && (canCreate || isDeptAdmin) && <AdminConsolePanel />}
          </div>
        </section>
      </div>
    </div>
  );
};
