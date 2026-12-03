/**
 * Unified Configuration Dialog (`BotConfigureDialog`):
 * - Personal Boro Assistant: Persona (`overview`), Routines (`automations`), Memories (`memories`), Skills (`skills`).
 * - Team Bot Digital Employee: Full Parameter Tuning (`overview`), Skill Configuration (`skills`),
 *   Automations, Shared Memories, and (for Admins/Managers) Service Secrets & Access Governance.
 */
import React, { useState } from 'react';
import type { BotConfigurationTab } from '../../../shared/link-registry/index.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageTeamBot } from '../../bot-config-navigation/index.js';
import { AgentAvatar, CardDialog } from '../../components/index.js';
import { AccessTab } from '../tabs/access-tab.js';
import { AutomationsTab } from '../tabs/automations-tab.js';
import { MemoriesTab } from '../tabs/memories-tab.js';
import { OverviewTab } from '../tabs/overview-tab.js';
import { SecretsTab } from '../tabs/secrets-tab.js';
import { SkillsTab } from '../tabs/skills-tab.js';

const PERSONAL_TABS: readonly { id: BotConfigurationTab; label: string }[] = [
  { id: 'overview', label: '性格设定' },
  { id: 'automations', label: '定时任务' },
  { id: 'memories', label: '长期记忆' },
  { id: 'skills', label: '技能手册' },
];

const TEAM_BOT_TABS: readonly { id: BotConfigurationTab; label: string }[] = [
  { id: 'overview', label: '参数微调' },
  { id: 'skills', label: '技能配置 (Skill)' },
  { id: 'automations', label: '定时任务' },
  { id: 'memories', label: '共享记忆' },
  { id: 'secrets', label: '服务凭据' },
  { id: 'access', label: '审批与权限' },
];

export const BotConfigureDialog: React.FC<{
  agentId: string;
  initialTab?: BotConfigurationTab;
}> = ({ agentId, initialTab = 'overview' }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const currentPrincipal = state.authSession?.principal ?? null;

  const agent = state.agents.find((a) => a.id === agentId);
  const isTeamBot = agent?.kind === 'team_bot';
  const isAdmin = canManageTeamBot(agent, currentPrincipal);

  const tabsList = isTeamBot
    ? isAdmin
      ? TEAM_BOT_TABS
      : TEAM_BOT_TABS.filter((t) => t.id !== 'secrets' && t.id !== 'access')
    : PERSONAL_TABS;

  const resolvedInitial: BotConfigurationTab = tabsList.some((t) => t.id === initialTab)
    ? initialTab
    : 'overview';
  const [tab, setTab] = useState<BotConfigurationTab>(resolvedInitial);

  if (!agent) {
    return null;
  }

  return (
    <CardDialog
      size="lg"
      title={
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: '10px' }}>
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
            {agent.name} · {isTeamBot ? 'Team Bot 参数与 Skill 工作台' : '助手设置'}
          </span>
        </span>
      }
      tabs={
        <div style={{ overflowX: 'auto' }}>
          <div className="sand-segmented" role="tablist">
            {tabsList.map((item) => (
              <button
                key={item.id}
                type="button"
                role="tab"
                aria-selected={tab === item.id}
                data-active={tab === item.id}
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
      {tab === 'overview' && <OverviewTab agent={agent} />}
      {tab === 'automations' && <AutomationsTab agent={agent} />}
      {tab === 'memories' && <MemoriesTab agent={agent} />}
      {tab === 'skills' && <SkillsTab agent={agent} />}
      {tab === 'secrets' && isTeamBot && isAdmin && <SecretsTab agent={agent} />}
      {tab === 'access' && isTeamBot && isAdmin && <AccessTab agent={agent} />}
    </CardDialog>
  );
};
