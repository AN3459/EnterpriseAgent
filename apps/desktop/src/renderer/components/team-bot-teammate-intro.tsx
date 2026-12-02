/**
 * Hero Boro 3D empty-state landing header when opening the continuous assistant chat.
 * Features live interactive Three.js floating-head Boro, quick mood pills, and starter prompts.
 */
import React from 'react';
import type { AgentProfile } from '../../shared/ea-types.js';
import type { BotConfigurationTab } from '../../shared/link-registry/index.js';
import { BoroCompanion3D, MOOD_OPTIONS, type MascotMoodId } from '../boro-3d/index.js';
import { Icon } from './icons.js';

export interface TeamBotTeammateIntroProps {
  agent: AgentProfile;
  theme: 'dark' | 'light';
  mood: MascotMoodId;
  mountLive3D: boolean;
  onSelectMood: (mood: MascotMoodId | null) => void;
  skillCount: number;
  memoryCount: number;
  routineCount: number;
  onConfigureTab: (tab: BotConfigurationTab) => void;
  onPickPrompt: (prompt: string) => void;
}

const QUICK_MOOD_IDS: readonly MascotMoodId[] = ['smile', 'happy', 'love', 'wink', 'sleep'];

export const TeamBotTeammateIntro: React.FC<TeamBotTeammateIntroProps> = ({
  agent,
  theme,
  mood,
  mountLive3D,
  onSelectMood,
  skillCount,
  memoryCount,
  routineCount,
  onConfigureTab,
  onPickPrompt,
}) => {
  return (
    <div className="sand-teammate-intro">
      {mountLive3D && (
        <div className="sand-boro-hero-stage">
          <BoroCompanion3D size={212} mood={mood} theme={theme} interactiveOrbit />
        </div>
      )}

      <div style={{ display: 'flex', flexDirection: 'column', gap: '4px', alignItems: 'center' }}>
        <h2 className="sand-teammate-title">{agent.name}</h2>
        <p className="sand-teammate-desc">
          {agent.description ||
            '你好，我是波拉桑（Boro）。像和朋友聊天一样直接告诉我你想做什么，查阅、记忆与后台任务我来安静处理。'}
        </p>
      </div>

      {/* Interactive 3D expression quick-switch strip */}
      <div className="sand-mood-strip" role="group" aria-label="Boro 表情互动">
        {MOOD_OPTIONS.filter((m) => QUICK_MOOD_IDS.includes(m.id)).map((option) => (
          <button
            key={option.id}
            type="button"
            className="sand-mood-chip"
            data-active={mood === option.id}
            title={option.description}
            onClick={() =>
              onSelectMood(mood === option.id && option.id !== 'smile' ? null : option.id)
            }
          >
            {option.shortLabel}
          </button>
        ))}
      </div>

      <div className="sand-intro-pills">
        <button
          type="button"
          className="sand-setup-pill"
          onClick={() => onConfigureTab('automations')}
        >
          <Icon name="clock" size="xs" />
          <span>定时任务</span>
          <span style={{ color: 'var(--sand-text-tertiary)' }}>{routineCount}</span>
        </button>
        <button
          type="button"
          className="sand-setup-pill"
          onClick={() => onConfigureTab('memories')}
        >
          <Icon name="brain" size="xs" />
          <span>长期记忆</span>
          <span style={{ color: 'var(--sand-text-tertiary)' }}>{memoryCount}</span>
        </button>
        <button type="button" className="sand-setup-pill" onClick={() => onConfigureTab('skills')}>
          <Icon name="lightbulb" size="xs" />
          <span>技能手册</span>
          <span style={{ color: 'var(--sand-text-tertiary)' }}>{skillCount}</span>
        </button>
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
