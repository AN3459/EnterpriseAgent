/**
 * Reusable Grok Bot Sand UI primitives (`CardItems`, `CardItem`, `CardField`, `PasswordField`,
 * `SegmentedControl`, `CardDialog`, `SettingsPaneHeader`).
 */
import React, { useState } from 'react';
import { useI18n } from '../i18n/index.js';
import { Icon, IconButton } from './icons.js';

export const CardItems: React.FC<{
  title?: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}> = ({ title, action, children }) => (
  <section className="sand-card-group">
    {(title || action) && (
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: '8px',
        }}
      >
        {title && <span className="sand-card-group-title">{title}</span>}
        {action}
      </div>
    )}
    <div className="sand-card-items">{children}</div>
  </section>
);

export const CardItem: React.FC<{
  title: React.ReactNode;
  description?: React.ReactNode;
  leading?: React.ReactNode;
  trailing?: React.ReactNode;
  onClick?: () => void;
}> = ({ title, description, leading, trailing, onClick }) => {
  const interactive = Boolean(onClick);
  const content = (
    <>
      {leading && (
        <span style={{ display: 'inline-flex', color: 'var(--sand-icon-secondary)' }}>
          {leading}
        </span>
      )}
      <span className="sand-card-item-main">
        <span className="sand-card-item-title">{title}</span>
        {description != null && description !== '' && (
          <span className="sand-card-item-desc">{description}</span>
        )}
      </span>
      {trailing != null ? (
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: '6px' }}>{trailing}</span>
      ) : interactive ? (
        <Icon name="chevron-right" size="sm" />
      ) : null}
    </>
  );

  if (interactive && onClick) {
    return (
      <button type="button" className="sand-card-item" data-interactive="true" onClick={onClick}>
        {content}
      </button>
    );
  }
  return <div className="sand-card-item">{content}</div>;
};

export const CardField: React.FC<{
  label: string;
  hint?: string;
  htmlFor?: string;
  children: React.ReactNode;
  asTextarea?: boolean;
}> = ({ label, hint, htmlFor, children, asTextarea = false }) => (
  <div className="sand-field-root">
    <div className="sand-field-label-row">
      <label className="sand-field-label" htmlFor={htmlFor}>
        {label}
      </label>
      {hint && <span className="sand-field-hint">{hint}</span>}
    </div>
    {asTextarea ? children : <div className="sand-field-control">{children}</div>}
  </div>
);

export const PasswordField: React.FC<{
  id?: string;
  label: string;
  hint?: string;
  placeholder?: string;
  value: string;
  disabled?: boolean;
  onChange: (value: string) => void;
}> = ({ id, label, hint, placeholder, value, disabled, onChange }) => {
  const { t } = useI18n();
  const [revealed, setRevealed] = useState(false);
  return (
    <CardField label={label} hint={hint} htmlFor={id}>
      <input
        id={id}
        type={revealed ? 'text' : 'password'}
        placeholder={placeholder}
        value={value}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value)}
      />
      <IconButton
        icon={revealed ? 'eye-slash' : 'eye'}
        label={t(revealed ? 'common.hideField' : 'common.revealField', { label })}
        size="sm"
        onClick={() => setRevealed((prev) => !prev)}
      />
    </CardField>
  );
};

export function SegmentedControl<T extends string>({
  value,
  options,
  onChange,
  ariaLabel,
}: {
  value: T;
  options: readonly { value: T; label: string }[];
  onChange: (next: T) => void;
  ariaLabel?: string;
}) {
  return (
    <div className="sand-segmented" role="tablist" aria-label={ariaLabel}>
      {options.map((opt) => (
        <button
          key={opt.value}
          type="button"
          role="tab"
          aria-selected={opt.value === value}
          data-active={opt.value === value}
          className="sand-seg-item"
          onClick={() => onChange(opt.value)}
        >
          {opt.label}
        </button>
      ))}
    </div>
  );
}

export const SettingsPaneHeader: React.FC<{
  title: React.ReactNode;
  trailing?: React.ReactNode;
}> = ({ title, trailing }) => (
  <header className="sand-settings-pane-header">
    <h2>{title}</h2>
    {trailing ?? null}
  </header>
);

export const CardDialog: React.FC<{
  title: React.ReactNode;
  size?: 'md' | 'lg';
  tabs?: React.ReactNode;
  footer?: React.ReactNode;
  onClose: () => void;
  children: React.ReactNode;
}> = ({ title, size = 'md', tabs, footer, onClose, children }) => {
  const { t } = useI18n();
  return (
    <div className="sand-dialog-scrim" onClick={onClose}>
      <div
        className="sand-card-dialog"
        data-size={size}
        role="dialog"
        aria-modal="true"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="sand-dialog-header">
          <div className="sand-dialog-titlebar">
            <h2 className="sand-dialog-title">{title}</h2>
            <IconButton
              icon="close"
              label={t('common.closeDialog')}
              shape="circle"
              onClick={onClose}
            />
          </div>
          {tabs ?? null}
        </div>
        <div className="sand-dialog-body">{children}</div>
        {footer ? <div className="sand-dialog-footer">{footer}</div> : null}
      </div>
    </div>
  );
};
