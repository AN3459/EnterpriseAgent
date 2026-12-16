import React from 'react';
import { useAppRuntime, useAppState, useSidebarState } from './app-runtime/index.js';
import { BotDetailsPane } from './views/bot-details-pane.js';
import { LoginPage } from './views/login/login-page.js';
import { BotConfigureDialog } from './views/modals/bot-configure-dialog.js';
import { CommandPaletteModal } from './views/modals/command-palette-modal.js';
import { canCreateTeamBot } from './bot-config-navigation/index.js';
import { CreateTeamBotModal } from './views/modals/create-team-bot-modal.js';
import { CreateGroupModal } from './views/modals/create-group-modal.js';
import { SettingsModal } from './views/modals/settings-modal.js';
import { useI18n } from './i18n/index.js';
import { NewConversationStage } from './views/new-conversation-stage.js';
import { SidebarPane } from './views/sidebar-pane.js';
import { NotificationCenter } from './components/notification-center.js';
import { SoulMemoryDocModal } from './components/bot-brain-docs.js';
import { TranscriptStage } from './views/transcript-stage.js';

export const AppShell: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();
  const { t } = useI18n();
  const probeEndpoint = React.useCallback(
    (input: NonNullable<typeof state.endpointSettings>) => runtime.mainRpc.testDaemonEndpoint(input),
    [runtime],
  );
  const saveEndpoint = React.useCallback(
    (input: NonNullable<typeof state.endpointSettings>) => runtime.saveDaemonEndpoint(input),
    [runtime],
  );

  const canConfigureSystem = Boolean(state.authSession?.capabilities.can_configure_system);
  const canCreate = canCreateTeamBot(state.authSession?.principal);

  if (!state.authChecked) {
    return (
      <div
        className="boro-login-root boro-drafting-dot-grid"
        style={{ alignItems: 'center', justifyContent: 'center' }}
      >
        <span style={{ fontSize: '13px', color: '#4C5568' }}>{t('app.bootCheck')}</span>
      </div>
    );
  }

  if (!state.authSession) {
    return (
      <LoginPage
        endpoint={state.endpointSettings}
        onProbeEndpoint={probeEndpoint}
        onSaveEndpoint={saveEndpoint}
        onAuthenticate={(req) => runtime.authenticateEmployee(req)}
        onLoginComplete={(session) => void runtime.completeLogin(session)}
      />
    );
  }

  const resolveSettingsSection = () => {
    if (state.modal?.kind === 'settings') {
      const requested = state.modal.section ?? (canConfigureSystem ? 'models' : 'appearance');
      if (
        !canConfigureSystem &&
        (requested === 'models' ||
          requested === 'daemon' ||
          requested === 'security' ||
          (requested === 'principals' && !canCreate))
      ) {
        return 'appearance';
      }
      return requested;
    }
    if (state.modal?.kind === 'infra') {
      if (state.modal.section === 'principals')
        return canCreate ? 'principals' : 'account';
      return canConfigureSystem ? 'security' : 'account';
    }
    return canConfigureSystem ? 'models' : 'appearance';
  };
  const identityKey = JSON.stringify([state.authSession.principal.id, state.endpointSettings?.daemonUrl]);
  const brainModal = state.modal?.kind === 'brain-doc' ? state.modal : null;
  const brainAgent = brainModal && state.agents.find((agent) => agent.id === brainModal.agentId);

  return (
    <div
      className="sand-shell"
      data-theme={state.theme}
      data-sidebar-collapsed={sidebar.isCollapsed ? 'true' : 'false'}
    >
      <SidebarPane />
      {state.composingNewChat ? <NewConversationStage /> : <TranscriptStage />}
      <BotDetailsPane key={JSON.stringify([identityKey, state.selectedAgentId, state.selectedSessionId])} />
      <NotificationCenter />

      {state.modal?.kind === 'command-palette' && <CommandPaletteModal />}
      {state.modal?.kind === 'create-group' && <CreateGroupModal />}
      {state.modal?.kind === 'create-team-bot' && canCreate && <CreateTeamBotModal key={identityKey} />}
      {state.modal?.kind === 'bot-config' && (
        <BotConfigureDialog
          key={`${state.modal.agentId}:${state.modal.initialTab ?? ''}`}
          agentId={state.modal.agentId}
          initialTab={state.modal.initialTab}
        />
      )}
      {brainModal && brainAgent && (
        <SoulMemoryDocModal
          key={`${brainModal.agentId}:${brainModal.docKind}`}
          agent={brainAgent}
          kind={brainModal.docKind}
          onClose={() => runtime.openModal(null)}
        />
      )}
      {(state.modal?.kind === 'settings' || state.modal?.kind === 'infra') && (
        <SettingsModal key={identityKey} initialSection={resolveSettingsSection()} />
      )}
    </div>
  );
};
