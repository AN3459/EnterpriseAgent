/**
 * Boro Assistant Configuration Dialog (`BotConfigureDialog`) focused on personal assistant controls:
 * Persona (`overview`), Routines (`automations`), Memories (`memories`), and Skills (`skills`).
 */
import React, { useState } from 'react';
import type { BotConfigurationTab } from '../../../shared/link-registry/index.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { AgentAvatar, CardDialog } from '../../components/index.js';
import { AutomationsTab } from '../tabs/automations-tab.js';
import { MemoriesTab } from '../tabs/memories-tab.js';
import { OverviewTab } from '../tabs/overview-tab.js';
import { SkillsTab } from '../tabs/skills-tab.js';

type AssistantTab = 'overview' | 'automations' | 'memories' | 'skills';

const ASSISTANT_TABS: readonly { id: AssistantTab; label: string }[] = [
  { id: 'overview', label: '性格设定' },
  { id: 'automations', label: '定时任务' },
  { id: 'memories', label: '长期记忆' },
  { id: 'skills', label: '技能手册' },
];

export const BotConfigureDialog: React.FC<{
  agentId: string;
  initialTab?: BotConfigurationTab;
}> = ({ agentId, initialTab = 'overview' }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const resolvedInitial: AssistantTab = ASSISTANT_TABS.some((t) => t.id === initialTab)
    ? (initialTab as AssistantTab)
    : 'overview';
  const [tab, setTab] = useState<AssistantTab>(resolvedInitial);

  const agent = state.agents.find((a) => a.id === agentId);
  if (!agent) {
    return null;
  }

  return (
    <CardDialog
      size="lg"
      title={
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: '10px' }}>
          <AgentAvatar size="sm" name={agent.name} theme={state.theme} />
          <span>{agent.name} · 助手设置</span>
        </span>
      }
      tabs={
        <div style={{ overflowX: 'auto' }}>
          <div className="sand-segmented" role="tablist">
            {ASSISTANT_TABS.map((item) => (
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
    </CardDialog>
  );
};
