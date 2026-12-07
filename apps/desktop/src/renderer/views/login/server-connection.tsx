import React, { useEffect, useId, useRef, useState } from 'react';
import { normalizeDaemonUrl } from '../../../shared/daemon-endpoint.js';
import type {
  DaemonEndpointProbe,
  DaemonEndpointSettings,
} from '../../../shared/daemon-endpoint.js';
import { Icon } from '../../components/icons.js';
import { useI18n } from '../../i18n/index.js';

export type EndpointInput = Pick<DaemonEndpointSettings, 'daemonUrl' | 'authToken'>;

export const ServerConnection: React.FC<{
  endpoint: DaemonEndpointSettings | null;
  disabled: boolean;
  onProbe: (input: EndpointInput) => Promise<DaemonEndpointProbe>;
  onSave: (input: EndpointInput) => Promise<unknown>;
  onReady: (ready: boolean) => void;
}> = ({ endpoint, disabled, onProbe, onSave, onReady }) => {
  const { t } = useI18n();
  const sectionId = useId();
  const panel = useRef<HTMLElement>(null);
  const probeGeneration = useRef(0);
  const savedUrl = endpoint?.daemonUrl ?? '';
  const savedToken = endpoint?.authToken ?? '';
  const [url, setUrl] = useState(savedUrl);
  const [token, setToken] = useState(savedToken);
  const [expanded, setExpanded] = useState(!savedUrl);
  const [probe, setProbe] = useState<DaemonEndpointProbe | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveFailed, setSaveFailed] = useState(false);

  useEffect(() => {
    if (!savedUrl) return;
    const generation = ++probeGeneration.current;
    let current = true;
    setUrl(savedUrl);
    setToken(savedToken);
    onReady(false);
    void onProbe({ daemonUrl: savedUrl, authToken: savedToken })
      .catch((): DaemonEndpointProbe => ({ reachable: false, latencyMs: 0, error: 'unreachable' }))
      .then((result) => {
        if (!current || generation !== probeGeneration.current) return;
        const ready = result.reachable && !result.error;
        setProbe(result);
        setExpanded(!ready);
        onReady(ready);
      });
    return () => {
      current = false;
    };
  }, [savedUrl, savedToken, onProbe, onReady]);

  useEffect(() => {
    if (expanded && probe?.error) panel.current?.scrollIntoView?.({ block: 'nearest' });
  }, [expanded, probe?.error]);

  const ready = probe?.reachable && !probe.error;
  const displayUrl = normalizeDaemonUrl(savedUrl);
  const server = endpoint?.serverLabel || (displayUrl ? new URL(displayUrl).host : '');
  const status = saving
    ? t('login.server.checking')
    : saveFailed
      ? t('login.server.saveFailed')
      : probe?.error === 'unauthorized'
        ? t('login.server.unauthorized')
        : probe?.error === 'invalid_url'
          ? t('login.server.invalidUrl')
          : ready
            ? t('login.server.connected', { server, latency: probe.latencyMs })
            : probe || !savedUrl
              ? t('login.server.offline')
              : t('login.server.checking');

  const testAndSave = async (event: React.FormEvent) => {
    event.preventDefault();
    if (disabled || saving) return;
    probeGeneration.current++;
    setSaving(true);
    setSaveFailed(false);
    onReady(false);
    const input = { daemonUrl: url.trim(), authToken: token.trim() };
    try {
      const result = await onProbe(input);
      setProbe(result);
      if (!result.reachable || result.error) return;
      try {
        await onSave(input);
      } catch {
        setSaveFailed(true);
        return;
      }
      setExpanded(false);
      onReady(true);
    } catch {
      setProbe({ reachable: false, latencyMs: 0, error: 'unreachable' });
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="boro-server-connection" aria-label={t('login.server.title')} ref={panel}>
      <div className="boro-server-summary">
        <span className="boro-server-status" role="status">
          <span
            className="boro-server-dot"
            data-tone={
              saving ? 'pending' : ready && !saveFailed ? 'connected' : probe ? 'failed' : 'pending'
            }
            aria-hidden="true"
          />
          <span title={displayUrl ?? undefined}>{status}</span>
        </span>
        <button
          type="button"
          className="boro-server-toggle"
          aria-expanded={expanded}
          aria-controls={sectionId}
          disabled={disabled || saving}
          onClick={() => setExpanded((open) => !open)}
        >
          {t(expanded ? 'login.server.collapse' : 'login.server.edit')}
          <Icon name="chevron-down" size="xs" />
        </button>
      </div>
      {expanded && (
        <form
          id={sectionId}
          className="boro-server-form"
          onSubmit={(event) => void testAndSave(event)}
        >
          <label htmlFor={sectionId + '-url'} className="boro-field-label">
            {t('login.server.url')}
          </label>
          <input
            id={sectionId + '-url'}
            className="boro-login-input"
            type="url"
            placeholder="http://mac-mini.local:9800"
            value={url}
            onChange={(event) => setUrl(event.target.value)}
            required
            disabled={disabled || saving}
          />
          <label htmlFor={sectionId + '-token'} className="boro-field-label">
            {t('login.server.token')}
          </label>
          <input
            id={sectionId + '-token'}
            className="boro-login-input"
            type="password"
            autoComplete="off"
            value={token}
            onChange={(event) => setToken(event.target.value)}
            disabled={disabled || saving}
          />
          {ready && probe.version && !saveFailed && (
            <p className="boro-server-version">
              {t('login.server.version', { version: probe.version })}
            </p>
          )}
          <button type="submit" className="boro-server-submit" disabled={disabled || saving}>
            {t(saving ? 'login.server.checking' : 'login.server.testSave')}
          </button>
        </form>
      )}
      {ready && probe.version && !expanded && !saveFailed && (
        <span className="boro-server-version boro-server-version--saved">
          {t('login.server.version', { version: probe.version })}
        </span>
      )}
    </section>
  );
};
