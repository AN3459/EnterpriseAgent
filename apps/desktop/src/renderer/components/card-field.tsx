/**
 * Reusable Grok Bot Sand UI primitives (`CardItems`, `CardItem`, `CardField`, `PasswordField`,
 * `SegmentedControl`, `CardDialog`, `SettingsPaneHeader`).
 */
import React, { useId, useState } from 'react';
import { useI18n } from '../i18n/index.js';
import { Icon, IconButton } from './icons.js';

export const CardItems: React.FC<{
  title?: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}> = ({ title, action, children }) => (
  <section className="sand-card-group">
    {(title || action) && (
      <div className="sand-card-group-header">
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
  const details = (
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
    </>
  );
  const accessory = trailing != null && <div className="sand-card-item-trailing">{trailing}</div>;

  if (interactive && onClick) {
    if (accessory) {
      return (
        <div className="sand-card-item sand-card-item-with-actions">
          <button type="button" className="sand-card-item-link" onClick={onClick}>
            {details}
          </button>
          {accessory}
        </div>
      );
    }
    return (
      <button type="button" className="sand-card-item" data-interactive="true" onClick={onClick}>
        {details}
        <Icon name="chevron-right" size="sm" />
      </button>
    );
  }
  return (
    <div className="sand-card-item">
      {details}
      {accessory}
    </div>
  );
};

export const CardField: React.FC<{
  label: string;
  hint?: string;
  htmlFor?: string;
  children: React.ReactNode;
  asTextarea?: boolean;
}> = ({ label, hint, htmlFor, children, asTextarea = false }) => {
  const generatedId = useId();
  let controlId = htmlFor;
  let control = children;
  if (
    React.isValidElement<{ id?: string }>(children) &&
    (children.type === 'input' || children.type === 'select' || children.type === 'textarea')
  ) {
    controlId = children.props.id ?? htmlFor ?? generatedId;
    control = React.cloneElement(children, { id: controlId });
  }

  return (
    <div className="sand-field-root">
      <div className="sand-field-label-row">
        <label className="sand-field-label" htmlFor={controlId}>
          {label}
        </label>
        {hint && <span className="sand-field-hint">{hint}</span>}
      </div>
      {asTextarea ? control : <div className="sand-field-control">{control}</div>}
    </div>
  );
};

export const SearchField: React.FC<{
  label: string;
  value: string;
  onChange: (value: string) => void;
  clearLabel?: string;
}> = ({ label, value, onChange, clearLabel }) => (
  <div className="sand-field-control sand-form-search">
    <Icon name="magnifying-glass" size="sm" />
    <input
      type="search"
      aria-label={label}
      placeholder={label}
      value={value}
      onChange={(event) => onChange(event.target.value)}
    />
    {clearLabel && value && (
      <IconButton icon="close" label={clearLabel} size="sm" onClick={() => onChange('')} />
    )}
  </div>
);

export const PasswordField: React.FC<{
  id?: string;
  testId?: string;
  autoComplete?: string;
  label: string;
  hint?: string;
  placeholder?: string;
  value: string;
  disabled?: boolean;
  onChange: (value: string) => void;
}> = ({ id, testId, autoComplete, label, hint, placeholder, value, disabled, onChange }) => {
  const { t } = useI18n();
  const generatedId = useId();
  const inputId = id ?? generatedId;
  const [revealed, setRevealed] = useState(false);
  return (
    <CardField label={label} hint={hint} htmlFor={inputId}>
      <input
        id={inputId}
        data-testid={testId}
        autoComplete={autoComplete}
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
  titleId?: string;
  trailing?: React.ReactNode;
}> = ({ title, titleId, trailing }) => (
  <header className="sand-settings-pane-header">
    <h2 id={titleId}>{title}</h2>
    {trailing ?? null}
  </header>
);

export const CardDialog: React.FC<{
  title: React.ReactNode;
  size?: 'md' | 'lg';
  tabs?: React.ReactNode;
  bodyKey?: string;
  footer?: React.ReactNode;
  onClose: () => void;
  children: React.ReactNode;
}> = ({ title, size = 'md', tabs, bodyKey, footer, onClose, children }) => {
  const { t } = useI18n();
  const titleId = useId();
  return (
    <div className="sand-dialog-scrim" onClick={onClose}>
      <div
        className="sand-card-dialog"
        data-size={size}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="sand-dialog-header">
          <div className="sand-dialog-titlebar">
            <h2 className="sand-dialog-title" id={titleId}>
              {title}
            </h2>
            <IconButton
              icon="close"
              label={t('common.closeDialog')}
              shape="circle"
              onClick={onClose}
            />
          </div>
          {tabs ?? null}
        </div>
        <div className="sand-dialog-body" key={bodyKey}>
          {children}
        </div>
        {footer ? <div className="sand-dialog-footer">{footer}</div> : null}
      </div>
    </div>
  );
};
