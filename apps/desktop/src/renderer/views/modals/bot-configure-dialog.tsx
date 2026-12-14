import React, { useEffect, useState } from 'react';
import type { BotConfigurationTab } from '../../../shared/link-registry/index.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { BOT_CONFIG_TABS, canManageTeamBot } from '../../bot-config-navigation/index.js';
import { AgentAvatar, CardDialog, SegmentedControl } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';
import type { MessageKey } from '../../i18n/index.js';
import { AccessTab } from '../tabs/access-tab.js';
import { ConnectorsTab } from '../tabs/connectors-tab.js';
import { ChannelsTab } from '../tabs/channels-tab.js';
import { AutomationsTab } from '../tabs/automations-tab.js';
import { OverviewTab } from '../tabs/overview-tab.js';
import { SecretsTab } from '../tabs/secrets-tab.js';
import { SkillsTab } from '../tabs/skills-tab.js';
import { ToolsTab } from '../tabs/tools-tab.js';

const GROUP_TABS = [
  { id: 'automations', labelKey: 'botConfig.tabs.automations' },
] as const;

const PERSONAL_TABS: readonly { id: BotConfigurationTab; labelKey: MessageKey }[] = [
  { id: 'connectors', labelKey: 'botConfig.tabs.connectors' },
  ...GROUP_TABS,
  { id: 'skills', labelKey: 'botConfig.tabs.skills' },
];

export const BotConfigureDialog: React.FC<{
  agentId: string;
  initialTab?: BotConfigurationTab;
}> = ({ agentId, initialTab }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const currentPrincipal = state.authSession?.principal ?? null;

  const agent = state.agents.find((a) => a.id === agentId);
  const isTeamBot = agent?.kind === 'team_bot';
  const isGroup = agent?.kind === 'group';
  const isAdmin = canManageTeamBot(agent, currentPrincipal);

  const tabsList = isGroup ? GROUP_TABS : isTeamBot
    ? isAdmin
      ? BOT_CONFIG_TABS
      : BOT_CONFIG_TABS.filter((t) => t.id !== 'secrets' && t.id !== 'access' && t.id !== 'channels')
    : PERSONAL_TABS;

  const [selectedTab, setTab] = useState(initialTab);
  const tab = tabsList.find((item) => item.id === selectedTab)?.id ?? tabsList[0].id;
  const legacyDoc = initialTab === 'memories' ? 'memory'
    : initialTab === 'overview' && agent?.kind === 'personal' ? 'soul' : null;

  useEffect(() => {
    if (legacyDoc && agent) runtime.openModal({ kind: 'brain-doc', agentId, docKind: legacyDoc });
  }, [agent, agentId, legacyDoc, runtime]);

  if (!agent || legacyDoc) {
    return null;
  }

  return (
    <CardDialog
      size="lg"
      title={
        <span className="sand-bot-config-title">
          {isTeamBot ? (
            <span
              className="sand-speaker-dot"
              style={{ background: agent.avatar_color || '#6366f1' }}
            >
              {agent.name.slice(0, 1).toUpperCase()}
            </span>
          ) : (
            <AgentAvatar size="sm" name={agent.name} theme={state.theme} />
          )}
          <span>
            {isGroup ? agent.name : `${agent.name} · ${t(isTeamBot ? 'botConfig.teamSuffix' : 'botConfig.personalSuffix')}`}
          </span>
        </span>
      }
      tabs={
        <div className="sand-bot-config-tabs">
          <SegmentedControl<BotConfigurationTab>
            value={tab}
            onChange={setTab}
            options={tabsList.map((item) => ({ value: item.id, label: t(item.labelKey) }))}
          />
        </div>
      }
      bodyKey={tab}
      onClose={() => runtime.openModal(null)}
    >
      {tab === 'overview' && <OverviewTab key={agent.id} agent={agent} />}
      {tab === 'tools' && isTeamBot && <ToolsTab key={agent.id} agent={agent} />}
      {tab === 'automations' && <AutomationsTab agent={agent} />}
      {tab === 'skills' && <SkillsTab agent={agent} />}
      {tab === 'connectors' && <ConnectorsTab key={agent.id} agent={agent} />}
      {tab === 'secrets' && isTeamBot && isAdmin && <SecretsTab agent={agent} />}
      {tab === 'access' && isTeamBot && isAdmin && <AccessTab agent={agent} />}
      {tab === 'channels' && isTeamBot && isAdmin && <ChannelsTab agent={agent} />}
    </CardDialog>
  );
};
