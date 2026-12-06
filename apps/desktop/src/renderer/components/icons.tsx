/**
 * Minimal crisp 1.6px-stroke SVG icon set and `<IconButton />` modeling Grok Bot's cursor-icons primitives.
 */
import React from 'react';

export type IconName =
  | 'sidebar-left'
  | 'sidebar-right'
  | 'magnifying-glass'
  | 'pencil-square'
  | 'plus'
  | 'check'
  | 'close'
  | 'chevron-left'
  | 'chevron-right'
  | 'chevron-down'
  | 'pin'
  | 'pin-filled'
  | 'sliders'
  | 'settings-gear'
  | 'arrow-up'
  | 'stop'
  | 'eye'
  | 'eye-slash'
  | 'folder'
  | 'git-branch'
  | 'terminal'
  | 'file-code'
  | 'sparkles'
  | 'cpu'
  | 'brain'
  | 'lightbulb'
  | 'clock'
  | 'key'
  | 'shield'
  | 'users'
  | 'trash'
  | 'copy'
  | 'play'
  | 'refresh'
  | 'external-link'
  | 'sun'
  | 'bell'
  | 'moon'
  | 'chat-bubble'
  | 'reply'
  | 'paperclip'
  | 'file-text'
  | 'image'
  | 'download'
  | 'arrow-down'
  | 'globe'
  | 'info'
  | 'mail'
  | 'database';

const SIZE_PX: Record<'xs' | 'sm' | 'md' | 'lg' | 'xl', number> = {
  xs: 12,
  sm: 14,
  md: 16,
  lg: 18,
  xl: 20,
};

function renderGlyph(name: IconName): React.ReactNode {
  switch (name) {
    case 'mail':
      return <><rect x="3" y="5" width="18" height="14" rx="2" /><path d="m4 7 8 6 8-6" /></>;
    case 'database':
      return <><ellipse cx="12" cy="5.5" rx="8" ry="3.5" /><path d="M4 5.5v13c0 2 3.6 3.5 8 3.5s8-1.5 8-3.5v-13M4 12c0 2 3.6 3.5 8 3.5s8-1.5 8-3.5" /></>;

    case 'sidebar-left':
      return (
        <>
          <rect x="3" y="4" width="18" height="16" rx="3" />
          <path d="M9 4v16" />
        </>
      );
    case 'sidebar-right':
      return (
        <>
          <rect x="3" y="4" width="18" height="16" rx="3" />
          <path d="M15 4v16" />
        </>
      );
    case 'magnifying-glass':
      return (
        <>
          <circle cx="11" cy="11" r="6.5" />
          <path d="M16 16l4 4" />
        </>
      );
    case 'pencil-square':
      return (
        <>
          <path d="M12 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-6" />
          <path d="M18.5 3.5a2.1 2.1 0 0 1 2 2L12 14l-3.5.5.5-3.5 9.5-7.5z" />
        </>
      );
    case 'plus':
      return <path d="M12 5v14M5 12h14" />;
    case 'check':
      return <path d="M5 12.5l4.5 4.5L19 7" />;
    case 'close':
      return <path d="M6 6l12 12M18 6L6 18" />;
    case 'chevron-left':
      return <path d="M15 6l-6 6 6 6" />;
    case 'chevron-right':
      return <path d="M9 6l6 6-6 6" />;
    case 'chevron-down':
      return <path d="M6 9l6 6 6-6" />;
    case 'pin':
      return (
        <path d="M14.5 4.5l5 5-2 2-1.5-.5-4 4 .5 3-2 2-3.5-3.5-4 4-1.5-1.5 4-4L3 11.5l2-2 3 .5 4-4-.5-1.5 3-1z" />
      );
    case 'pin-filled':
      return (
        <path
          fill="currentColor"
          stroke="none"
          d="M15.2 3.8a1 1 0 0 1 1.4 0l3.6 3.6a1 1 0 0 1 0 1.4l-1.9 1.9a1 1 0 0 1-.9.26l-.88-.22-3.5 3.5.35 2.4a1 1 0 0 1-.28.86l-1.6 1.6a.8.8 0 0 1-1.14 0L6.6 15.3l-3.4 3.4a.8.8 0 1 1-1.13-1.13l3.4-3.4-3.75-3.75a.8.8 0 0 1 0-1.14l1.6-1.6a1 1 0 0 1 .86-.28l2.4.35 3.5-3.5-.22-.88a1 1 0 0 1 .26-.9l1.9-1.9z"
        />
      );
    case 'sliders':
      return (
        <>
          <path d="M4 7h10M18 7h2M4 17h4M12 17h8" />
          <circle cx="16" cy="7" r="2" />
          <circle cx="10" cy="17" r="2" />
        </>
      );
    case 'bell':
      return (
        <>
          <path d="M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9" />
          <path d="M13.7 21a2 2 0 0 1-3.4 0" />
        </>
      );
    case 'settings-gear':
      return (
        <>
          <circle cx="12" cy="12" r="3" />
          <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.08a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.08a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
        </>
      );
    case 'arrow-up':
      return <path d="M12 19V5M6 11l6-6 6 6" />;
    case 'stop':
      return (
        <rect x="6.5" y="6.5" width="11" height="11" rx="2" fill="currentColor" stroke="none" />
      );
    case 'eye':
      return (
        <>
          <path d="M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6-9.5-6-9.5-6z" />
          <circle cx="12" cy="12" r="2.5" />
        </>
      );
    case 'eye-slash':
      return (
        <>
          <path d="M4 4l16 16M10.5 6.2A9.7 9.7 0 0 1 12 6c6 0 9.5 6 9.5 6a16.4 16.4 0 0 1-3.1 3.9M6.2 8.3A15.8 15.8 0 0 0 2.5 12s3.5 6 9.5 6c1.5 0 2.9-.3 4.1-.9" />
        </>
      );
    case 'folder':
      return (
        <path d="M3 7a2 2 0 0 1 2-2h4.2l2 2H19a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z" />
      );
    case 'git-branch':
      return (
        <>
          <circle cx="7" cy="6" r="2" />
          <circle cx="17" cy="8" r="2" />
          <circle cx="7" cy="18" r="2" />
          <path d="M7 8v8M17 10c0 3-3 4-10 4" />
        </>
      );
    case 'terminal':
      return (
        <>
          <rect x="3" y="4" width="18" height="16" rx="3" />
          <path d="M7 9.5l3 2.5-3 2.5M12 15h5" />
        </>
      );
    case 'file-code':
      return (
        <>
          <path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8l-5-5z" />
          <path d="M14 3v5h5M10 13l-2 2 2 2M14 13l2 2-2 2" />
        </>
      );
    case 'sparkles':
      return (
        <path d="M12 3l1.8 4.8L18.5 9.5l-4.7 1.7L12 16l-1.8-4.8L5.5 9.5l4.7-1.7L12 3zM18.5 15l.7 2 2 .8-2 .7-.7 2-.8-2-2-.7 2-.8.8-2z" />
      );
    case 'cpu':
      return (
        <>
          <rect x="7" y="7" width="10" height="10" rx="2" />
          <path d="M9 3v4M15 3v4M9 17v4M15 17v4M3 9h4M3 15h4M17 9h4M17 15h4" />
        </>
      );
    case 'brain':
      return (
        <path d="M9 5a3 3 0 0 0-3 3v.5a2.5 2.5 0 0 0-1.5 4.2A3 3 0 0 0 7 18h2V5zM15 5a3 3 0 0 1 3 3v.5a2.5 2.5 0 0 1 1.5 4.2A3 3 0 0 1 17 18h-2V5z" />
      );
    case 'lightbulb':
      return (
        <>
          <path d="M9 17h6M10 20h4M8.5 14a5 5 0 1 1 7 0c-.8.7-1.2 1.5-1.3 2.5H9.8c-.1-1-.5-1.8-1.3-2.5z" />
        </>
      );
    case 'clock':
      return (
        <>
          <circle cx="12" cy="12" r="8.5" />
          <path d="M12 7.5V12l3 2" />
        </>
      );
    case 'key':
      return (
        <>
          <circle cx="8" cy="15" r="3.5" />
          <path d="M10.7 12.3L19 4M16 7l2.5 2.5M14 9l2 2" />
        </>
      );
    case 'shield':
      return <path d="M12 3l7 3v5c0 4.8-3.2 8.4-7 10-3.8-1.6-7-5.2-7-10V6l7-3z" />;
    case 'users':
      return (
        <>
          <circle cx="9" cy="8.5" r="3" />
          <path d="M3.5 19a5.5 5.5 0 0 1 11 0" />
          <circle cx="16.5" cy="9.5" r="2.2" />
          <path d="M17 14.3A4.5 4.5 0 0 1 20.5 19" />
        </>
      );
    case 'trash':
      return (
        <>
          <path d="M4 7h16M9 7V4.5h6V7M7 7l1 12.5a1.5 1.5 0 0 0 1.5 1.5h5a1.5 1.5 0 0 0 1.5-1.5L17 7" />
        </>
      );
    case 'copy':
      return (
        <>
          <rect x="9" y="9" width="11" height="11" rx="2" />
          <path d="M6 15H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v1" />
        </>
      );
    case 'play':
      return <path d="M7 5.5l11 6.5-11 6.5V5.5z" fill="currentColor" stroke="none" />;
    case 'refresh':
      return (
        <>
          <path d="M4 11a8 8 0 0 1 14-4l1.5 1.5M20 4v4.5h-4.5M20 13a8 8 0 0 1-14 4L4.5 15.5M4 20v-4.5h4.5" />
        </>
      );
    case 'external-link':
      return (
        <>
          <path d="M14 5h5v5M10 14L19 5M19 13v5a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h5" />
        </>
      );
    case 'sun':
      return (
        <>
          <circle cx="12" cy="12" r="4" />
          <path d="M12 2.5v2M12 19.5v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2.5 12h2M19.5 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" />
        </>
      );
    case 'moon':
      return <path d="M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z" />;
    case 'chat-bubble':
      return (
        <path d="M4.5 6.5A2.5 2.5 0 0 1 7 4h10a2.5 2.5 0 0 1 2.5 2.5v7A2.5 2.5 0 0 1 17 16H9.5l-4 3.5V16H7a2.5 2.5 0 0 1-2.5-2.5v-7z" />
      );
    case 'reply':
      return (
        <>
          <path d="M9 14L4 9l5-5" />
          <path d="M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5v1.5" />
        </>
      );
    case 'paperclip':
      return (
        <path d="M21.44 11.05l-8.49 8.49a5.5 5.5 0 0 1-7.78-7.78l8.49-8.49a3.5 3.5 0 0 1 4.95 4.95l-8.49 8.48a1.5 1.5 0 0 1-2.12-2.12l7.78-7.78" />
      );
    case 'file-text':
      return (
        <>
          <path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8l-5-5z" />
          <path d="M14 3v5h5M8.5 13h7M8.5 17h4.5" />
        </>
      );
    case 'image':
      return (
        <>
          <rect x="3" y="4" width="18" height="16" rx="2.5" />
          <circle cx="8.5" cy="9.5" r="1.5" />
          <path d="M21 15.5l-4.5-4.5L6.5 20" />
        </>
      );
    case 'download':
      return (
        <>
          <path d="M12 4v11M7 11l5 5 5-5M5 20h14" />
        </>
      );
    case 'arrow-down':
      return <path d="M12 5v14M6 13l6 6 6-6" />;
    case 'globe':
      return (
        <>
          <circle cx="12" cy="12" r="9" />
          <path d="M3 12h18M12 3a15 15 0 0 1 0 18M12 3a15 15 0 0 0 0 18" />
        </>
      );
    case 'info':
      return (
        <>
          <circle cx="12" cy="12" r="9" />
          <path d="M12 16v-4M12 8h.01" />
        </>
      );
  }
}

export const Icon: React.FC<{
  name: IconName;
  size?: 'xs' | 'sm' | 'md' | 'lg' | 'xl';
  className?: string;
}> = ({ name, size = 'md', className }) => {
  const px = SIZE_PX[size];
  return (
    <svg
      width={px}
      height={px}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      className={className}
      style={{ flexShrink: 0, display: 'block' }}
    >
      {renderGlyph(name)}
    </svg>
  );
};

export interface IconButtonProps extends React.ButtonHTMLAttributes<HTMLButtonElement> {
  icon: IconName;
  label: string;
  size?: 'sm' | 'md';
  variant?: 'ghost' | 'secondary';
  shape?: 'rounded' | 'circle';
}

export const IconButton: React.FC<IconButtonProps> = ({
  icon,
  label,
  size = 'md',
  variant = 'ghost',
  shape = 'rounded',
  className,
  ...rest
}) => (
  <button
    type="button"
    aria-label={label}
    title={rest.title ?? label}
    data-size={size}
    data-variant={variant}
    data-shape={shape}
    className={`sand-icon-btn ${className ?? ''}`.trim()}
    {...rest}
  >
    <Icon name={icon} size={size === 'sm' ? 'sm' : 'md'} />
  </button>
);
