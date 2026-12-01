import React from 'react';
import { useAppState, useSidebarState } from './app-runtime/index.js';
import { BotDetailsPane } from './views/bot-details-pane.js';
import { CreateAgentModal } from './views/modals/create-agent-modal.js';
import { GlobalInfraModal } from './views/modals/global-infra-modal.js';
import { NewSessionModal } from './views/modals/new-session-modal.js';
import { SettingsModal } from './views/modals/settings-modal.js';
import { SidebarPane } from './views/sidebar-pane.js';
import { TranscriptStage } from './views/transcript-stage.js';

export const AppShell: React.FC = () => {
  const state = useAppState();
  const sidebar = useSidebarState();

  const shellClasses = [
    'app-shell',
    sidebar.isCollapsed ? 'sidebar-collapsed' : '',
    !sidebar.infoPaneOpen ? 'info-collapsed' : '',
  ]
    .filter(Boolean)
    .join(' ');

  return (
    <div className={shellClasses}>
      <SidebarPane />
      <TranscriptStage />
      <BotDetailsPane />

      {state.modal?.kind === 'create-agent' && (
        <CreateAgentModal defaultKind={state.modal.defaultKind} />
      )}
      {state.modal?.kind === 'new-session' && <NewSessionModal agentId={state.modal.agentId} />}
      {state.modal?.kind === 'settings' && <SettingsModal />}
      {state.modal?.kind === 'infra' && <GlobalInfraModal initialSection={state.modal.section} />}
    </div>
  );
};
