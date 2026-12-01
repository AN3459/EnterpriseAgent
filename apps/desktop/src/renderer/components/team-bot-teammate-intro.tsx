/**
 * Empty-state centered companion/teammate landing header matching Grok Bot's `TeamBotTeammateIntro`.
 */
import React from 'react';
import type { AgentProfile } from '../../shared/ea-types.js';
import type { BotConfigurationTab } from '../../shared/link-registry/index.js';
import { AgentAvatar } from './agent-avatar.js';
import { Icon } from './icons.js';

export interface TeamBotTeammateIntroProps {
  agent: AgentProfile;
  skillCount: number;
  memoryCount: number;
  routineCount: number;
  secretCount: number;
  onConfigureTab: (tab: BotConfigurationTab) => void;
  onPickPrompt: (prompt: string) => void;
}

export const TeamBotTeammateIntro: React.FC<TeamBotTeammateIntroProps> = ({
  agent,
  skillCount,
  memoryCount,
  routineCount,
  secretCount,
  onConfigureTab,
  onPickPrompt,
}) => {
  const isTeam = agent.kind === 'team_bot';

  return (
    <div className="sand-teammate-intro">
      <AgentAvatar
        shape={agent.avatar_shape}
        color={agent.avatar_color}
        seed={agent.id}
        size="xl"
        name={agent.name}
        followPointer
      />

      <div style={{ display: 'flex', flexDirection: 'column', gap: '4px', alignItems: 'center' }}>
        <h2 className="sand-teammate-title">{agent.name}</h2>
        <p className="sand-teammate-desc">
          {agent.description ||
            (isTeam
              ? 'A shared teammate ready to run tasks inside isolated worktrees.'
              : 'Your private copilot for scheduled routines, research, and local code tasks.')}
        </p>
        {agent.owner_display_name && (
          <span className="sand-teammate-byline">
            {isTeam
              ? `Managed by ${agent.owner_display_name}`
              : `Personal assistant · @${agent.handle}`}
          </span>
        )}
      </div>

      <div className="sand-intro-pills">
        <button type="button" className="sand-setup-pill" onClick={() => onConfigureTab('skills')}>
          <Icon name="lightbulb" size="xs" />
          <span>Skills</span>
          <span style={{ color: 'var(--sand-text-tertiary)' }}>{skillCount}</span>
        </button>
        <button
          type="button"
          className="sand-setup-pill"
          onClick={() => onConfigureTab('memories')}
        >
          <Icon name="brain" size="xs" />
          <span>Memories</span>
          <span style={{ color: 'var(--sand-text-tertiary)' }}>{memoryCount}</span>
        </button>
        <button
          type="button"
          className="sand-setup-pill"
          onClick={() => onConfigureTab('automations')}
        >
          <Icon name="clock" size="xs" />
          <span>Routines</span>
          <span style={{ color: 'var(--sand-text-tertiary)' }}>{routineCount}</span>
        </button>
        {isTeam && (
          <button
            type="button"
            className="sand-setup-pill"
            onClick={() => onConfigureTab('secrets')}
          >
            <Icon name="key" size="xs" />
            <span>Secrets</span>
            <span style={{ color: 'var(--sand-text-tertiary)' }}>{secretCount}</span>
          </button>
        )}
      </div>

      {agent.suggested_prompts.length > 0 && (
        <div className="sand-suggestions-wrap">
          {agent.suggested_prompts.map((prompt, index) => (
            <button
              key={index}
              type="button"
              className="sand-suggestion-card"
              onClick={() => onPickPrompt(prompt)}
            >
              {prompt}
            </button>
          ))}
        </div>
      )}
    </div>
  );
};
