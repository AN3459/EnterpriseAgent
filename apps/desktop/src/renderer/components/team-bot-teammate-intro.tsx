import React from 'react';
import type { AgentProfile } from '../../shared/ea-types.js';
import type { BotConfigurationTab } from '../../shared/link-registry/index.js';
import { AgentAvatar } from './agent-avatar.js';

export interface TeamBotTeammateIntroProps {
  agent: AgentProfile;
  skillCount: number;
  memoryCount: number;
  routineCount: number;
  secretCount: number;
  onJumpToTab: (tab: BotConfigurationTab) => void;
  onPickPrompt: (prompt: string) => void;
}

export const TeamBotTeammateIntro: React.FC<TeamBotTeammateIntroProps> = ({
  agent,
  skillCount,
  memoryCount,
  routineCount,
  secretCount,
  onJumpToTab,
  onPickPrompt,
}) => {
  const isTeam = agent.kind === 'team_bot';

  return (
    <div className="teammate-intro">
      <AgentAvatar
        shape={agent.avatar_shape}
        color={agent.avatar_color}
        size="xl"
        name={agent.name}
      />
      <h2 style={{ marginTop: '14px' }}>{agent.name}</h2>
      <div style={{ display: 'flex', justifyContent: 'center', gap: '8px', marginBottom: '10px' }}>
        <span className={`kind-pill ${isTeam ? 'kind-team' : 'kind-personal'}`}>
          {isTeam ? 'TEAM BOT' : 'PERSONAL'}
        </span>
        <span className="badge badge-neutral">@{agent.handle}</span>
        {agent.isolate_worktree && <span className="worktree-pill">Git Worktree Isolation</span>}
      </div>
      <p>
        {agent.description || 'Enterprise desktop assistant powered by EnterpriseAgent Daemon.'}
      </p>

      <div className="resource-pills-row">
        <button type="button" className="resource-pill-btn" onClick={() => onJumpToTab('skills')}>
          Skills <span>{skillCount}</span>
        </button>
        <button type="button" className="resource-pill-btn" onClick={() => onJumpToTab('memories')}>
          Memories <span>{memoryCount}</span>
        </button>
        <button
          type="button"
          className="resource-pill-btn"
          onClick={() => onJumpToTab('automations')}
        >
          Automations <span>{routineCount}</span>
        </button>
        {isTeam && (
          <button
            type="button"
            className="resource-pill-btn"
            onClick={() => onJumpToTab('secrets')}
          >
            Secrets <span>{secretCount}</span>
          </button>
        )}
      </div>

      {agent.suggested_prompts.length > 0 && (
        <div className="suggestions-grid">
          {agent.suggested_prompts.map((prompt, index) => (
            <button
              key={index}
              type="button"
              className="suggestion-chip"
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
