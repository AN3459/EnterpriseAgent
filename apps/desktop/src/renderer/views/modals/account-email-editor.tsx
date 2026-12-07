import React, { useState } from 'react';
import { useAppRuntime } from '../../app-runtime/index.js';
import { CardField } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';
import { profileSaveError } from './profile-save-error.js';

export function AccountEmailEditor({ email }: { email: string }) {
  const runtime = useAppRuntime();
  const { t } = useI18n();
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const value = draft ?? email;
  const placeholderEmail =
    !email.trim() || email.trim().toLowerCase().endsWith('@enterprise.local');

  const save = async (event: React.FormEvent) => {
    event.preventDefault();
    if (saving || value.trim() === email) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.updateMyProfile({ email: value.trim() });
      await runtime.refreshAuthAndCatalog();
      setDraft(null);
      setSaved(true);
    } catch (err) {
      setError(profileSaveError(err, t));
    } finally {
      setSaving(false);
    }
  };

  return (
    <form className="sand-card-inset" onSubmit={(event) => void save(event)}>
      <div className="sand-field-with-action">
        <CardField label={t('settings.account.email')}>
          <input
            type="email"
            data-testid="account-email-input"
            value={value}
            disabled={saving}
            onChange={(event) => {
              setDraft(event.target.value);
              setSaved(false);
              setError(null);
            }}
          />
        </CardField>
        <button
          type="submit"
          className="sand-btn"
          data-testid="account-email-save"
          disabled={saving || value.trim() === email}
        >
          {t(saving ? 'adminConsole.adminSaving' : 'settings.account.saveEmail')}
        </button>
      </div>
      {placeholderEmail && (
        <p className="sand-profile-hint">{t('settings.account.outlookEmailHint')}</p>
      )}
      {saved && (
        <div className="sand-admin-saved" role="status">
          {t('settings.account.emailSaved')}
        </div>
      )}
      {error && (
        <div className="sand-admin-error" role="alert">
          {error}
        </div>
      )}
    </form>
  );
}
