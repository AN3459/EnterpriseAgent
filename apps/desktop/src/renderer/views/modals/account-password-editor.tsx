import React, { useState } from 'react';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { CardItem, CardItems, PasswordField } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export function AccountPasswordEditor() {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const [current, setCurrent] = useState('');
  const [next, setNext] = useState('');
  const [confirm, setConfirm] = useState('');
  const [saving, setSaving] = useState(false);
  const [revoked, setRevoked] = useState<number | null>(null);
  const [error, setError] = useState<'incorrect' | 'length' | 'same' | 'managed' | 'failed' | null>(
    null,
  );
  const external = state.authSession?.source === 'external_directory';
  const tooShort =
    next.length > 0 && (!next.trim() || [...next].length < 6 || [...next].length > 128);
  const same = Boolean(next && current === next);
  const mismatch = Boolean(confirm && next !== confirm);
  const validation = tooShort ? 'length' : same ? 'same' : mismatch ? 'mismatch' : null;

  function edit(setValue: (value: string) => void) {
    return (value: string) => {
      setValue(value);
      setError(null);
      setRevoked(null);
    };
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (external || saving || validation || !current || !next || !confirm) return;
    setSaving(true);
    setError(null);
    setRevoked(null);
    try {
      const result = await runtime.mainRpc.changeMyPassword({
        current_password: current,
        new_password: next,
      });
      if (!result.ok) {
        setError('failed');
        return;
      }
      setCurrent('');
      setNext('');
      setConfirm('');
      setRevoked(result.revoked_other_sessions);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      if (message.includes('invalid_current_password')) {
        setCurrent('');
        setError('incorrect');
      } else if (message.includes('invalid_new_password_length')) setError('length');
      else if (message.includes('same_as_current_password')) setError('same');
      else if (message.includes('external enterprise directory')) setError('managed');
      else setError('failed');
    } finally {
      setSaving(false);
    }
  }

  const issue = validation ?? error;
  return (
    <CardItems title={t('accountPassword.title')}>
      {external ? (
        <CardItem title={t('accountPassword.change')} description={t('accountPassword.managed')} />
      ) : (
        <form
          data-testid="account-change-password-form"
          className="sand-card-inset sand-account-password"
          onSubmit={(event) => void submit(event)}
        >
          <PasswordField
            label={t('accountPassword.current')}
            value={current}
            disabled={saving}
            testId="account-current-password"
            autoComplete="current-password"
            onChange={edit(setCurrent)}
          />
          <PasswordField
            label={t('accountPassword.next')}
            value={next}
            disabled={saving}
            testId="account-new-password"
            autoComplete="new-password"
            onChange={edit(setNext)}
          />
          <PasswordField
            label={t('accountPassword.confirm')}
            value={confirm}
            disabled={saving}
            testId="account-confirm-password"
            autoComplete="new-password"
            onChange={edit(setConfirm)}
          />
          {issue && (
            <p className="sand-admin-error" role="alert">
              {t(`accountPassword.${issue}`)}
            </p>
          )}
          {revoked !== null && (
            <p className="sand-admin-saved" role="status">
              {revoked > 0
                ? t('accountPassword.updatedRevoked', { count: revoked })
                : t('accountPassword.updated')}
            </p>
          )}
          <div className="sand-card-actions">
            <button
              type="submit"
              className="sand-btn"
              data-variant="primary"
              data-testid="account-password-submit"
              disabled={saving || !current || !next || !confirm || Boolean(validation)}
            >
              {t(saving ? 'accountPassword.saving' : 'accountPassword.submit')}
            </button>
          </div>
        </form>
      )}
    </CardItems>
  );
}
