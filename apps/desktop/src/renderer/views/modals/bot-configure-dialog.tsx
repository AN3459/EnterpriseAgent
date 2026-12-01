/**
 * Grok Bot `BotConfigureDialog` hosting all 7 configuration tabs inside a `CardDialog`.
 */
import React, { useState } from 'react';
import type { BotConfigurationTab } from '../../../shared/link-registry/index.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { BOT_CONFIG_TABS } from '../../bot-config-navigation/index.js';
import { AgentAvatar, CardDialog } from '../../components/index.js';
import { AccessTab } from '../tabs/access-tab.js';
import { AutomationsTab } from '../tabs/automations-tab.js';
import { CheckpointsTab } from '../tabs/checkpoints-tab.js';
import { MemoriesTab } from '../tabs/memories-tab.js';
import { OverviewTab } from '../tabs/overview-tab.js';
import { SecretsTab } from '../tabs/secrets-tab.js';
import { SkillsTab } from '../tabs/skills-tab.js';

export const BotConfigureDialog: React.FC<{
  agentId: string;
  initialTab?: BotConfigurationTab;
}> = ({ agentId, initialTab = 'overview' }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const [tab, setTab] = useState<BotConfigurationTab>(initialTab);

  const agent = state.agents.find((a) => a.id === agentId);
  if (!agent) {
    return null;
  }

  const visibleTabs = BOT_CONFIG_TABS.filter((t) =>
    agent.kind === 'personal' && t.id === 'secrets' ? false : true,
  );
  const currentTab: BotConfigurationTab = visibleTabs.some((t) => t.id === tab) ? tab : 'overview';

  return (
    <CardDialog
      size="lg"
      title={
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: '10px' }}>
          <AgentAvatar
            shape={agent.avatar_shape}
            color={agent.avatar_color}
            seed={agent.id}
            size="sm"
            name={agent.name}
          />
          <span>Configure {agent.name}</span>
        </span>
      }
      tabs={
        <div style={{ overflowX: 'auto' }}>
          <div className="sand-segmented" role="tablist">
            {visibleTabs.map((item) => (
              <button
                key={item.id}
                type="button"
                role="tab"
                aria-selected={currentTab === item.id}
                data-active={currentTab === item.id}
                className="sand-seg-item"
                onClick={() => setTab(item.id)}
              >
                {item.label}
              </button>
            ))}
          </div>
        </div>
      }
      onClose={() => runtime.openModal(null)}
    >
      {currentTab === 'overview' && <OverviewTab agent={agent} />}
      {currentTab === 'skills' && <SkillsTab agent={agent} />}
      {currentTab === 'memories' && <MemoriesTab agent={agent} />}
      {currentTab === 'automations' && <AutomationsTab agent={agent} />}
      {currentTab === 'secrets' && <SecretsTab agent={agent} />}
      {currentTab === 'access' && <AccessTab agent={agent} />}
      {currentTab === 'checkpoints' && <CheckpointsTab />}
    </CardDialog>
  );
};
