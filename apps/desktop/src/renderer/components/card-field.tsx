import React from 'react';

export const CardBox: React.FC<{
  title?: string;
  action?: React.ReactNode;
  children: React.ReactNode;
}> = ({ title, action, children }) => (
  <section className="card-box">
    {(title || action) && (
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: '8px',
        }}
      >
        {title && <h4>{title}</h4>}
        {action}
      </div>
    )}
    {children}
  </section>
);

export const FieldRow: React.FC<{
  label: string;
  hint?: string;
  children: React.ReactNode;
}> = ({ label, hint, children }) => (
  <div className="field-group">
    <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'baseline' }}>
      <span className="field-label">{label}</span>
      {hint && <span style={{ fontSize: '11px', color: 'var(--text-faint)' }}>{hint}</span>}
    </div>
    <div className="field-control">{children}</div>
  </div>
);
