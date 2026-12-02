import React from 'react';
import { useAppState, useSidebarState } from './app-runtime/index.js';
import { BotDetailsPane } from './views/bot-details-pane.js';
import { BotConfigureDialog } from './views/modals/bot-configure-dialog.js';
import { CommandPaletteModal } from './views/modals/command-palette-modal.js';
import { CreateGroupModal } from './views/modals/create-group-modal.js';
import { SettingsModal } from './views/modals/settings-modal.js';
import { SidebarPane } from './views/sidebar-pane.js';
import { TranscriptStage } from './views/transcript-stage.js';

export const AppShell: React.FC = () => {
  const state = useAppState();
  const sidebar = useSidebarState();

  const resolveSettingsSection = () => {
    if (state.modal?.kind === 'settings') return state.modal.section ?? 'models';
    if (state.modal?.kind === 'infra') {
      if (state.modal.section === 'principals') return 'principals';
      if (state.modal.section === 'audit') return 'security';
      return 'mcp';
    }
    return 'models';
  };

  return (
    <div
      className="sand-shell"
      data-theme={state.theme}
      data-sidebar-collapsed={sidebar.isCollapsed ? 'true' : 'false'}
    >
      <SidebarPane />
      <TranscriptStage />
      <BotDetailsPane />

      {state.modal?.kind === 'command-palette' && <CommandPaletteModal />}
      {state.modal?.kind === 'create-group' && <CreateGroupModal />}
      {state.modal?.kind === 'bot-config' && (
        <BotConfigureDialog agentId={state.modal.agentId} initialTab={state.modal.initialTab} />
      )}
      {(state.modal?.kind === 'settings' || state.modal?.kind === 'infra') && (
        <SettingsModal initialSection={resolveSettingsSection()} />
      )}
    </div>
  );
};
