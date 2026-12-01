import React, { useEffect, useState } from 'react';
import type { ProviderKind, SecurityPreset } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { CardBox, FieldRow } from '../../components/index.js';

export const SettingsModal: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();

  const [daemonUrl, setDaemonUrl] = useState(
    state.endpointSettings?.daemonUrl ?? 'http://127.0.0.1:9800',
  );
  const [authToken, setAuthToken] = useState(state.endpointSettings?.authToken ?? '');

  const cfg = state.daemonConfig;
  const [providerKind, setProviderKind] = useState<ProviderKind>(cfg?.provider.kind ?? 'deep_seek');
  const [baseUrl, setBaseUrl] = useState(cfg?.provider.base_url ?? 'https://api.deepseek.com/v1');
  const [model, setModel] = useState(cfg?.provider.model ?? 'deepseek-chat');
  const [apiKey, setApiKey] = useState(cfg?.provider.api_key ?? '');
  const [security, setSecurity] = useState<SecurityPreset>(cfg?.security ?? 'auto_safe');
  const [allowedHosts, setAllowedHosts] = useState((cfg?.allowed_egress_hosts ?? []).join(', '));
  const [allowPrivateIps, setAllowPrivateIps] = useState(cfg?.allow_private_egress_ips ?? false);
  const [webhookUrl, setWebhookUrl] = useState(cfg?.notification_webhook_url ?? '');
  const [logs, setLogs] = useState<string[]>(state.daemonStatus?.logs ?? []);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    void runtime.mainRpc
      .getHostDaemonLogs()
      .then(setLogs)
      .catch(() => {});
  }, [runtime]);

  const applyPreset = (preset: 'deepseek' | 'macstudio' | 'mock') => {
    if (preset === 'deepseek') {
      setProviderKind('deep_seek');
      setBaseUrl('https://api.deepseek.com/v1');
      setModel('deepseek-chat');
    } else if (preset === 'macstudio') {
      setProviderKind('open_ai_compat');
      setBaseUrl('http://192.168.1.50:8000/v1');
      setModel('qwen-3.8-next');
      setAllowPrivateIps(true);
    } else {
      setProviderKind('mock');
      setBaseUrl('http://localhost:0');
      setModel('mock-local');
    }
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    if (saving) return;
    setSaving(true);
    try {
      await runtime.mainRpc.setEndpointSettings({
        daemonUrl: daemonUrl.trim(),
        authToken: authToken.trim(),
      });
      await runtime.mainRpc.updateDaemonConfig({
        provider: {
          kind: providerKind,
          base_url: baseUrl.trim(),
          api_key: apiKey.trim() || null,
          model: model.trim(),
          context_window: cfg?.provider.context_window ?? 128000,
          max_output_tokens: cfg?.provider.max_output_tokens ?? 8192,
          temperature: cfg?.provider.temperature ?? 0.2,
        },
        security,
        allowed_egress_hosts: allowedHosts
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean),
        allow_private_egress_ips: allowPrivateIps,
        notification_webhook_url: webhookUrl.trim() || null,
      });
      await runtime.refreshGlobalIntegrations();
      runtime.openModal(null);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleRestartDaemon = async () => {
    try {
      const next = await runtime.mainRpc.restartHostDaemon();
      runtime.appStore.update((prev) => ({ ...prev, daemonStatus: next }));
      setLogs(next.logs);
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div className="modal-backdrop" onClick={() => runtime.openModal(null)}>
      <div className="modal-card modal-wide" onClick={(e) => e.stopPropagation()}>
        <h3 style={{ margin: '0 0 12px' }}>Daemon Connection, LLM & Sentinel Settings</h3>

        <form
          onSubmit={(e) => void handleSave(e)}
          style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}
        >
          <CardBox title="Daemon Endpoint & Supervisor">
            <div className="row-2">
              <FieldRow label="Daemon URL (MacBook Dev or Mac mini)">
                <input
                  className="input"
                  value={daemonUrl}
                  onChange={(e) => setDaemonUrl(e.target.value)}
                />
              </FieldRow>
              <FieldRow label="Bearer Auth Token (optional)">
                <input
                  className="input"
                  type="password"
                  value={authToken}
                  onChange={(e) => setAuthToken(e.target.value)}
                />
              </FieldRow>
            </div>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
              <span style={{ fontSize: '12px', color: 'var(--text-dim)' }}>
                {state.daemonStatus?.reachable
                  ? `Connected · PID ${state.daemonStatus.pid ?? 'external'} · v${state.daemonStatus.health?.version ?? '?'}`
                  : `Unreachable: ${state.daemonStatus?.lastError ?? 'offline'}`}
              </span>
              <button
                type="button"
                className="btn-outline-sm"
                onClick={() => void handleRestartDaemon()}
              >
                Restart Local Daemon
              </button>
            </div>
          </CardBox>

          <CardBox
            title="Model Inference Provider"
            action={
              <div style={{ display: 'flex', gap: '6px' }}>
                <button
                  type="button"
                  className="btn-outline-sm"
                  onClick={() => applyPreset('deepseek')}
                >
                  DeepSeek Preset
                </button>
                <button
                  type="button"
                  className="btn-outline-sm"
                  onClick={() => applyPreset('macstudio')}
                >
                  Mac Studio Qwen
                </button>
                <button
                  type="button"
                  className="btn-outline-sm"
                  onClick={() => applyPreset('mock')}
                >
                  Mock
                </button>
              </div>
            }
          >
            <div className="row-3">
              <FieldRow label="Provider Kind">
                <select
                  className="input"
                  value={providerKind}
                  onChange={(e) => setProviderKind(e.target.value as ProviderKind)}
                >
                  <option value="deep_seek">DeepSeek</option>
                  <option value="open_ai_compat">OpenAI-Compatible (Local Qwen)</option>
                  <option value="mock">Mock Deterministic</option>
                </select>
              </FieldRow>
              <FieldRow label="Base URL">
                <input
                  className="input"
                  value={baseUrl}
                  onChange={(e) => setBaseUrl(e.target.value)}
                />
              </FieldRow>
              <FieldRow label="Model ID">
                <input className="input" value={model} onChange={(e) => setModel(e.target.value)} />
              </FieldRow>
            </div>

            <div className="row-2">
              <FieldRow label="Provider API Key (leave empty to use daemon env)">
                <input
                  className="input"
                  type="password"
                  placeholder="sk-..."
                  value={apiKey}
                  onChange={(e) => setApiKey(e.target.value)}
                />
              </FieldRow>
              <FieldRow label="Default Security Preset">
                <select
                  className="input"
                  value={security}
                  onChange={(e) => setSecurity(e.target.value as SecurityPreset)}
                >
                  <option value="auto_safe">Auto Safe</option>
                  <option value="strict_ask">Strict Ask</option>
                  <option value="full_auto">Full Auto</option>
                </select>
              </FieldRow>
            </div>

            <div className="row-2">
              <FieldRow label="Allowed Egress Hosts (comma separated)">
                <input
                  className="input"
                  value={allowedHosts}
                  onChange={(e) => setAllowedHosts(e.target.value)}
                />
              </FieldRow>
              <FieldRow label="Notification Webhook URL">
                <input
                  className="input"
                  placeholder="https://hooks.slack.com/services/..."
                  value={webhookUrl}
                  onChange={(e) => setWebhookUrl(e.target.value)}
                />
              </FieldRow>
            </div>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={allowPrivateIps}
                onChange={(e) => setAllowPrivateIps(e.target.checked)}
              />
              <span>Allow private/LAN IPs for Mac Studio cluster egress</span>
            </label>
          </CardBox>

          <CardBox title="Recent Local Daemon Logs">
            <pre
              style={{
                margin: 0,
                maxHeight: '140px',
                overflow: 'auto',
                padding: '8px',
                borderRadius: '6px',
                background: 'var(--bg-elevated)',
                fontSize: '11px',
                fontFamily: 'var(--font-mono)',
              }}
            >
              {logs.length > 0 ? logs.slice(-40).join('\n') : 'No local daemon logs buffered.'}
            </pre>
          </CardBox>

          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: '8px' }}>
            <button
              type="button"
              className="btn-outline-sm"
              onClick={() => runtime.openModal(null)}
            >
              Close
            </button>
            <button type="submit" className="btn-primary-sm" disabled={saving}>
              {saving ? 'Saving…' : 'Save & Apply'}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
