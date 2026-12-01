import React from 'react';

export interface AgentAvatarProps {
  shape: string;
  color: string;
  size?: 'sm' | 'md' | 'xl';
  name?: string;
}

function normalizeColor(color: string): string {
  switch (color) {
    case 'purple':
    case 'violet':
      return 'avatar-purple';
    case 'green':
    case 'emerald':
      return 'avatar-green';
    case 'amber':
    case 'orange':
      return 'avatar-amber';
    default:
      return 'avatar-blue';
  }
}

function renderShapeIcon(shape: string) {
  switch (shape) {
    case 'shield':
      return (
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          aria-hidden="true"
        >
          <path d="M12 3l7 3v5c0 5-3.5 8.5-7 10-3.5-1.5-7-5-7-10V6l7-3z" />
          <path d="M9.5 12l1.8 1.8L15 10" />
        </svg>
      );
    case 'hex':
      return (
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          aria-hidden="true"
        >
          <path d="M12 2.5l8 4.6v9.8l-8 4.6-8-4.6V7.1l8-4.6z" />
          <circle cx="12" cy="12" r="2.8" />
        </svg>
      );
    case 'diamond':
      return (
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          aria-hidden="true"
        >
          <path d="M12 3l9 9-9 9-9-9 9-9z" />
          <path d="M12 8v8M8 12h8" />
        </svg>
      );
    case 'sparkles':
      return (
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          aria-hidden="true"
        >
          <path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3z" />
          <path d="M18.5 15.5l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8.8-2.2z" />
        </svg>
      );
    default:
      return (
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          aria-hidden="true"
        >
          <circle cx="12" cy="12" r="8" />
          <path d="M9 12a3 3 0 1 0 6 0 3 3 0 1 0-6 0z" />
        </svg>
      );
  }
}

export const AgentAvatar: React.FC<AgentAvatarProps> = ({ shape, color, size = 'md', name }) => {
  const sizeClass = size === 'sm' ? 'avatar-sm' : size === 'xl' ? 'avatar-xl' : '';
  return (
    <span
      className={`avatar-badge ${normalizeColor(color)} ${sizeClass}`.trim()}
      aria-label={name ? `${name} avatar` : undefined}
    >
      {renderShapeIcon(shape)}
    </span>
  );
};
