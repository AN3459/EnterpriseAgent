/**
 * Overlapping multi-member group avatar cluster modeled on Grok Bot's `sand-group-avatar`.
 */
import React from 'react';
import type { AgentProfile } from '../../shared/ea-types.js';
import { AgentAvatar } from './agent-avatar.js';

export interface GroupAvatarProps {
  members: readonly AgentProfile[];
  theme: 'dark' | 'light';
  size?: 'sm' | 'md' | 'lg';
}

export const GroupAvatar: React.FC<GroupAvatarProps> = ({
  members,
  theme,
  size = 'md',
}) => {
  const shown = members.slice(0, 3);
  if (shown.length === 0) {
    return (
      <span className="sand-group-avatar" data-size={size}>
        <span className="sand-group-avatar__tile" style={{ background: '#52525b' }}>
          G
        </span>
      </span>
    );
  }

  return (
    <span className="sand-group-avatar" data-size={size} aria-hidden="true">
      {shown.map((member, index) => {
        const isPersonal = member.kind === 'personal' || member.handle === 'boro';
        return (
          <span
            key={member.id}
            className="sand-group-avatar__slot"
            data-slot={index}
          >
            {isPersonal ? (
              <AgentAvatar
                size={size === 'lg' ? 'sm' : 'xs'}
                name={member.name}
                theme={theme}
                mood="smile"
              />
            ) : (
              <span
                className="sand-group-avatar__tile"
                style={{ background: member.avatar_color || '#6366f1' }}
              >
                {member.name.slice(0, 1).toUpperCase()}
              </span>
            )}
          </span>
        );
      })}
    </span>
  );
};
