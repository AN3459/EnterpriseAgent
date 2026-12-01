import React from 'react';
import { useAppRuntime, useAppState, useSidebarState } from '../app-runtime/index.js';
import { BOT_CONFIG_TABS } from '../bot-config-navigation/index.js';
import { AgentAvatar } from '../components/index.js';
import { AccessTab } from './tabs/access-tab.js';
import { AutomationsTab } from './tabs/automations-tab.js';
import { CheckpointsTab } from './tabs/checkpoints-tab.js';
import { MemoriesTab } from './tabs/memories-tab.js';
import { OverviewTab } from './tabs/overview-tab.js';
import { SecretsTab } from './tabs/secrets-tab.js';
import { SkillsTab } from './tabs/skills-tab.js';

export const BotDetailsPane: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const sidebar = useSidebarState();

  if (!sidebar.infoPaneOpen) {
    return null;
  }

  const activeAgent = state.agents.find((a) => a.id === state.selectedAgentId) ?? null;

  return (
    <aside className="info-pane">
      <div className="pane-header">
        <div style={{ display: 'flex', alignItems: 'center', gap: '8px', minWidth: 0 }}>
          {activeAgent && (
            <AgentAvatar
              shape={activeAgent.avatar_shape}
              color={activeAgent.avatar_color}
              size="sm"
              name={activeAgent.name}
            />
          )}
          <h3>{activeAgent ? `${activeAgent.name} Inspector` : 'Agent Inspector'}</h3>
        </div>
        <button
          type="button"
          className="btn-ghost"
          title="Close inspector (Cmd/Ctrl+I)"
          onClick={() => runtime.toggleInfoPane()}
        >
          ×
        </button>
      </div>

      <div className="info-tabs" role="tablist">
        {BOT_CONFIG_TABS.filter((tab) =>
          activeAgent?.kind === 'personal' && tab.id === 'secrets' ? false : true,
        ).map((tab) => (
          <button
            key={tab.id}
            type="button"
            role="tab"
            aria-selected={sidebar.infoTab === tab.id}
            className={`info-tab ${sidebar.infoTab === tab.id ? 'active' : ''}`}
            onClick={() => runtime.setInfoTab(tab.id)}
          >
            {tab.label}
          </button>
        ))}
      </div>

      <div className="info-pane-body">
        {!activeAgent ? (
          <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
            Select an agent from the sidebar to inspect or edit its capabilities.
          </div>
        ) : (
          <>
            {sidebar.infoTab === 'overview' && <OverviewTab agent={activeAgent} />}
            {sidebar.infoTab === 'skills' && <SkillsTab agent={activeAgent} />}
            {sidebar.infoTab === 'memories' && <MemoriesTab agent={activeAgent} />}
            {sidebar.infoTab === 'automations' && <AutomationsTab agent={activeAgent} />}
            {sidebar.infoTab === 'secrets' && <SecretsTab agent={activeAgent} />}
            {sidebar.infoTab === 'access' && <AccessTab agent={activeAgent} />}
            {sidebar.infoTab === 'checkpoints' && <CheckpointsTab />}
          </>
        )}
      </div>
    </aside>
  );
};
