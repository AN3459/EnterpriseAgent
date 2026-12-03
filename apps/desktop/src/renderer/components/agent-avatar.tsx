/**
 * Unified Boro 3D Avatar component replacing legacy 2D custom bot shapes.
 * Renders the live interactive Three.js floating-head model at stage/drawer scales
 * (`interactive3D` or `size >= 72`), and 2x Retina 3D-baked PNG sprites (with SVG fallback)
 * for compact icons in headers, sidebars, and chat rows.
 */
import React, { useEffect, useState } from 'react';
import {
  BoroCompanion3D,
  BoroFallbackSvg,
  getBoroAvatarSprite,
  subscribeBoroSprites,
  type MascotMoodId,
} from '../boro-3d/index.js';
import { useI18n } from '../i18n/index.js';

const SIZE_MAP = {
  xs: 20,
  sm: 24,
  md: 36,
  lg: 52,
  xl: 68,
} as const;

export interface AgentAvatarProps {
  /** Legacy 2D props accepted for signature compatibility and ignored in favor of Boro 3D. */
  shape?: string | null;
  color?: string | null;
  seed?: string;
  size?: keyof typeof SIZE_MAP | number;
  name?: string;
  followPointer?: boolean;
  isWorking?: boolean;
  mood?: MascotMoodId;
  theme?: 'dark' | 'light';
  interactive3D?: boolean;
  interactiveOrbit?: boolean;
  onPat?: () => void;
}

export const AgentAvatar: React.FC<AgentAvatarProps> = ({
  size = 'md',
  name = 'Boro',
  isWorking = false,
  mood,
  theme = 'dark',
  interactive3D = false,
  interactiveOrbit = false,
  onPat,
}) => {
  const { t } = useI18n();
  const px = typeof size === 'number' ? size : SIZE_MAP[size];
  const resolvedMood: MascotMoodId = mood ?? (isWorking ? 'think' : 'smile');

  const [, setSpriteVersion] = useState(0);

  useEffect(() => {
    if (interactive3D || px >= 72) return;
    return subscribeBoroSprites(() => {
      setSpriteVersion((v) => v + 1);
    });
  }, [interactive3D, px]);

  if (interactive3D || px >= 72) {
    return (
      <BoroCompanion3D
        size={px}
        mood={resolvedMood}
        theme={theme}
        interactiveOrbit={interactiveOrbit}
        onPat={onPat}
      />
    );
  }

  const spriteUrl = getBoroAvatarSprite(resolvedMood, theme);

  return (
    <span
      aria-label={t('chat.assistantAvatarAria', { name })}
      style={{
        display: 'inline-grid',
        placeItems: 'center',
        width: px,
        height: px,
        flexShrink: 0,
        position: 'relative',
        borderRadius: '10px',
        overflow: 'hidden',
      }}
    >
      {spriteUrl ? (
        <img
          src={spriteUrl}
          alt={name}
          width={px}
          height={px}
          draggable={false}
          style={{
            display: 'block',
            width: '100%',
            height: '100%',
            objectFit: 'contain',
          }}
        />
      ) : (
        <BoroFallbackSvg size={px} mood={resolvedMood} />
      )}
    </span>
  );
};
