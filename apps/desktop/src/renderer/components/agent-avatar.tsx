/**
 * Authentic Grok Bot Mascot (`GrokBotMark`) & `AgentAvatar` SVG renderer.
 * Mirrors the organic mascot silhouettes, `jt` palette (`#1084FE`, `#9159FE`, `#00C972`, `#FF6700`, ...),
 * and interactive pointer-following eyes from `grok-bot-client-source`.
 */
import React, { useEffect, useRef, useState } from 'react';

export const GROK_AVATAR_SHAPES = [
  'blob',
  'cloud',
  'sparkle',
  'clover',
  'flower',
  'star',
  'hex',
  'shield',
  'gem',
  'squircle',
  'pebble',
  'heart',
] as const;

export type GrokAvatarShape = (typeof GROK_AVATAR_SHAPES)[number];

export interface GrokAvatarColorSpec {
  readonly id: string;
  readonly label: string;
  readonly value: string;
}

export const GROK_AVATAR_COLORS: readonly GrokAvatarColorSpec[] = [
  { id: 'black', label: 'Ink', value: '#1c1c1c' },
  { id: 'blue', label: 'Blue', value: '#1084FE' },
  { id: 'violet', label: 'Violet', value: '#9159FE' },
  { id: 'green', label: 'Green', value: '#00C972' },
  { id: 'orange', label: 'Orange', value: '#FF6700' },
  { id: 'red', label: 'Red', value: '#FF263C' },
  { id: 'yellow', label: 'Yellow', value: '#FF9800' },
  { id: 'cyan', label: 'Cyan', value: '#00BCA6' },
  { id: 'magenta', label: 'Magenta', value: '#FF309B' },
  { id: 'brown', label: 'Brown', value: '#936439' },
  { id: 'gray', label: 'Gray', value: '#777777' },
];

const SHAPE_ALIASES: Record<string, GrokAvatarShape> = {
  sparkles: 'sparkle',
  orb: 'blob',
  diamond: 'gem',
};

const COLOR_ALIASES: Record<string, string> = {
  purple: 'violet',
  emerald: 'green',
  amber: 'orange',
};

const COLOR_MAP = new Map(GROK_AVATAR_COLORS.map((c) => [c.id, c.value]));
const DEFAULT_SHAPES_BY_HASH: readonly GrokAvatarShape[] = [
  'blob',
  'cloud',
  'sparkle',
  'clover',
  'flower',
  'star',
  'hex',
  'pebble',
];

function fnv1a(input: string): number {
  let hash = 2166136261;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return hash >>> 0;
}

export function normalizeGrokShape(shape?: string | null, fallbackKey = ''): GrokAvatarShape {
  if (shape) {
    const mapped = SHAPE_ALIASES[shape] ?? shape;
    if ((GROK_AVATAR_SHAPES as readonly string[]).includes(mapped)) {
      return mapped as GrokAvatarShape;
    }
  }
  return DEFAULT_SHAPES_BY_HASH[fnv1a(fallbackKey) % DEFAULT_SHAPES_BY_HASH.length] ?? 'blob';
}

export function normalizeGrokColor(
  color?: string | null,
  fallbackKey = '',
): { id: string; hex: string } {
  if (color) {
    const mapped = COLOR_ALIASES[color] ?? color;
    const found = COLOR_MAP.get(mapped);
    if (found) {
      return { id: mapped, hex: found };
    }
  }
  const palette = GROK_AVATAR_COLORS.filter((c) => c.id !== 'black');
  const picked = palette[fnv1a(fallbackKey) % palette.length] ?? GROK_AVATAR_COLORS[1];
  return { id: picked.id, hex: picked.value };
}

export function resolveAgentAvatarAppearance(agent: {
  id: string;
  avatar_shape?: string | null;
  avatar_color?: string | null;
}): { shape: GrokAvatarShape; colorId: string; fill: string } {
  const shape = normalizeGrokShape(agent.avatar_shape, agent.id);
  const { id, hex } = normalizeGrokColor(agent.avatar_color, agent.id);
  return { shape, colorId: id, fill: hex };
}

function silhouettePath(shape: GrokAvatarShape): string {
  switch (shape) {
    case 'cloud':
      return 'M26 70c-9.5 0-17-7.2-17-16.2 0-7.6 5.4-14 12.8-15.6C24.2 27.6 33.4 20 44.5 20c10.2 0 19 6.5 22.3 15.6 1-.2 2.1-.3 3.2-.3 10 0 18 7.8 18 17.4C88 62.3 80.2 70 70.6 70H26z';
    case 'sparkle':
      return 'M48 8c4.4 22.5 14 32 40 40-26 8-35.6 17.5-40 40-4.4-22.5-14-32-40-40 26-8 35.6-17.5 40-40z';
    case 'clover':
      return 'M48 16c10.5 0 17.5 6.8 18 15.8 9 .5 15.8 7.5 15.8 18 0 10.5-6.8 17.5-15.8 18-.5 9-7.5 15.8-18 15.8s-17.5-6.8-18-15.8c-9-.5-15.8-7.5-15.8-18 0-10.5 6.8-17.5 15.8-18C30.5 22.8 37.5 16 48 16z';
    case 'flower':
      return 'M48 11c7.5 0 13.5 5.2 14.5 12.2 6.8-2.2 14.4.8 18 7 3.7 6.3 2.3 14.3-3 19.2 5.3 4.9 6.7 12.9 3 19.2-3.6 6.2-11.2 9.2-18 7-1 7-7 12.2-14.5 12.2s-13.5-5.2-14.5-12.2c-6.8 2.2-14.4-.8-18-7-3.7-6.3-2.3-14.3 3-19.2-5.3-4.9-6.7-12.9-3-19.2 3.6-6.2 11.2-9.2 18-7C34.5 16.2 40.5 11 48 11z';
    case 'star':
      return 'M48 10l10.6 22.6L83 36.2 65.2 53.6 69.6 78 48 66.2 26.4 78l4.4-24.4L13 36.2l24.4-3.6L48 10z';
    case 'hex':
      return 'M48 11c3.2 0 6.3.9 9 2.5l20.8 12.1a18 18 0 0 1 9 15.5v21.8a18 18 0 0 1-9 15.5L57 90.5a18 18 0 0 1-18 0L18.2 78.4a18 18 0 0 1-9-15.5V41.1a18 18 0 0 1 9-15.5L39 13.5c2.7-1.6 5.8-2.5 9-2.5z';
    case 'shield':
      return 'M48 10l29 11.5v22c0 19.5-12.2 34.4-29 42.5-16.8-8.1-29-23-29-42.5v-22L48 10z';
    case 'gem':
      return 'M48 10l31 24-13 50H30L17 34l31-24z';
    case 'squircle':
      return 'M14 48C14 21.5 21.5 14 48 14s34 7.5 34 34-7.5 34-34 34-34-7.5-34-34z';
    case 'pebble':
      return 'M49 14c21 0 35 12.5 35 32.5S70.5 82 47 82C24 82 11 69 11 48.5S28 14 49 14z';
    case 'heart':
      return 'M48 82S14 60.5 14 35.5C14 23.2 23.5 14 35 14c6.6 0 11 3.3 13 7.5 2-4.2 6.4-7.5 13-7.5 11.5 0 21 9.2 21 21.5C82 60.5 48 82 48 82z';
    case 'blob':
    default:
      return 'M48 13c17 0 33 10.5 34.5 29.5 1.4 17.5-9.5 39-33 40C25 83.6 13 66 13.5 47.5 14 27 30 13 48 13z';
  }
}

const SIZE_MAP = {
  xs: 20,
  sm: 24,
  md: 36,
  lg: 52,
  xl: 68,
} as const;

export interface AgentAvatarProps {
  shape?: string | null;
  color?: string | null;
  seed?: string;
  size?: keyof typeof SIZE_MAP | number;
  name?: string;
  followPointer?: boolean;
  isWorking?: boolean;
}

export const AgentAvatar: React.FC<AgentAvatarProps> = ({
  shape,
  color,
  seed = 'agent',
  size = 'md',
  name,
  followPointer = false,
  isWorking = false,
}) => {
  const hostRef = useRef<HTMLSpanElement | null>(null);
  const [gaze, setGaze] = useState<{ x: number; y: number }>({ x: 0, y: 0 });

  useEffect(() => {
    if (!followPointer) return;
    const onMove = (ev: PointerEvent) => {
      const el = hostRef.current;
      if (!el) return;
      const rect = el.getBoundingClientRect();
      const cx = rect.left + rect.width / 2;
      const cy = rect.top + rect.height / 2;
      const dx = ev.clientX - cx;
      const dy = ev.clientY - cy;
      const dist = Math.hypot(dx, dy) || 1;
      const factor = Math.min(1, dist / 240);
      setGaze({
        x: (dx / dist) * 3.8 * factor,
        y: (dy / dist) * 3.2 * factor,
      });
    };
    window.addEventListener('pointermove', onMove, { passive: true });
    return () => window.removeEventListener('pointermove', onMove);
  }, [followPointer]);

  const resolvedShape = normalizeGrokShape(shape, seed);
  const { hex } = normalizeGrokColor(color, seed);
  const px = typeof size === 'number' ? size : SIZE_MAP[size];
  const eyeScaleY = isWorking ? 0.72 : 1;

  return (
    <span
      ref={hostRef}
      aria-label={name ? `${name} mascot` : undefined}
      style={{
        display: 'inline-grid',
        placeItems: 'center',
        width: px,
        height: px,
        flexShrink: 0,
        position: 'relative',
      }}
    >
      <svg
        width={px}
        height={px}
        viewBox="0 0 96 96"
        aria-hidden="true"
        style={{
          display: 'block',
          transition: 'transform 160ms ease',
          transform: isWorking ? 'scale(1.04)' : undefined,
        }}
      >
        <path d={silhouettePath(resolvedShape)} fill={hex} />
        <g
          transform={`translate(${gaze.x.toFixed(2)}, ${gaze.y.toFixed(2)})`}
          style={{ transition: 'transform 80ms linear' }}
        >
          <rect x="33.5" y="38.5" width="8.5" height={16 * eyeScaleY} rx="4.25" fill="#ffffff" />
          <rect x="54" y="38.5" width="8.5" height={16 * eyeScaleY} rx="4.25" fill="#ffffff" />
        </g>
      </svg>
    </span>
  );
};
