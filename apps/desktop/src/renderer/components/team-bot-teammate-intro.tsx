/**
 * Clean Grok Bot empty-state intro (`sand-teammate-intro`) for 1:1 Boro companion chat.
 * Preserves live interactive Boro 3D head + concise greeting + clickable starter prompt cards,
 * stripping out custom mood-chip toolbars and capability badge rows that clash with Grok Bot chrome.
 */
import React from 'react';
import type { AgentProfile } from '../../shared/ea-types.js';
import { BoroCompanion3D, type MascotMoodId } from '../boro-3d/index.js';
import { useI18n } from '../i18n/index.js';

export interface TeamBotTeammateIntroProps {
  agent: AgentProfile;
  theme: 'dark' | 'light';
  mood: MascotMoodId;
  mountLive3D: boolean;
  onPickPrompt: (prompt: string) => void;
}

export const TeamBotTeammateIntro: React.FC<TeamBotTeammateIntroProps> = ({
  agent,
  theme,
  mood,
  mountLive3D,
  onPickPrompt,
}) => {
  const { t } = useI18n();
  return (
    <div className="sand-teammate-intro">
      {mountLive3D && (
        <div className="sand-boro-hero-stage">
          <BoroCompanion3D size={168} mood={mood} theme={theme} interactiveOrbit />
        </div>
      )}

      <div className="sand-teammate-heading">
        <h2 className="sand-teammate-title">{agent.name}</h2>
        <p className="sand-teammate-desc">{agent.description || t('chat.teammateDesc')}</p>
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
