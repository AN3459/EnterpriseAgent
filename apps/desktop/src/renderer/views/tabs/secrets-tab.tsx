import React, { useState } from 'react';
import type { AgentProfile } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageAgentProfile } from '../../bot-config-navigation/index.js';
import { CardBox, FieldRow } from '../../components/index.js';

export const SecretsTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const canManage = canManageAgentProfile(agent, state.activePrincipalId);

  const [name, setName] = useState('');
  const [targetHost, setTargetHost] = useState('api.github.com');
  const [headerName, setHeaderName] = useState('Authorization');
  const [description, setDescription] = useState('');
  const [value, setValue] = useState('');

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!canManage || !name.trim() || !targetHost.trim() || !headerName.trim() || !value.trim()) {
      return;
    }
    try {
      await runtime.putSecret({
        agentId: agent.id,
        name: name.trim(),
        description: description.trim() || undefined,
        target_host: targetHost.trim(),
        header_name: headerName.trim(),
        value,
      });
      setName('');
      setDescription('');
      setValue('');
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}>
      <CardBox title="Host-Brokered Service Secrets">
        <p style={{ margin: '0 0 8px', fontSize: '12px', color: 'var(--text-dim)' }}>
          Credentials remain inside the host vault (`ea-daemon`) and are injected into approved HTTP
          requests matching the target host. Agents never read raw secret values.
        </p>

        {state.secrets.length === 0 ? (
          <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
            No service account secrets bound to @{agent.handle}.
          </div>
        ) : (
          state.secrets.map((sec) => (
            <div key={sec.id} className="card-row-item">
              <div
                style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}
              >
                <div>
                  <strong>{sec.name}</strong>
                  <div style={{ fontSize: '11px', color: 'var(--text-faint)' }}>
                    {sec.header_name} → {sec.target_host} · <code>{sec.redacted_preview}</code>
                  </div>
                </div>
                {canManage && (
                  <button
                    type="button"
                    className="btn-danger-sm"
                    onClick={() => void runtime.deleteSecret(agent.id, sec.name)}
                  >
                    Revoke
                  </button>
                )}
              </div>
              {sec.description && (
                <div style={{ fontSize: '12px', color: 'var(--text-dim)', marginTop: '4px' }}>
                  {sec.description}
                </div>
              )}
            </div>
          ))
        )}
      </CardBox>

      {canManage ? (
        <CardBox title="Bind Service Secret">
          <form
            onSubmit={(e) => void handleSave(e)}
            style={{ display: 'flex', flexDirection: 'column', gap: '8px' }}
          >
            <div className="row-2">
              <FieldRow label="Secret Name">
                <input
                  className="input"
                  placeholder="GITHUB_BOT_TOKEN"
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                />
              </FieldRow>
              <FieldRow label="Target Host">
                <input
                  className="input"
                  placeholder="api.github.com"
                  value={targetHost}
                  onChange={(e) => setTargetHost(e.target.value)}
                />
              </FieldRow>
            </div>
            <div className="row-2">
              <FieldRow label="HTTP Header">
                <input
                  className="input"
                  placeholder="Authorization"
                  value={headerName}
                  onChange={(e) => setHeaderName(e.target.value)}
                />
              </FieldRow>
              <FieldRow label="Secret Value">
                <input
                  className="input"
                  type="password"
                  placeholder="Bearer ghp_..."
                  value={value}
                  onChange={(e) => setValue(e.target.value)}
                />
              </FieldRow>
            </div>
            <FieldRow label="Purpose">
              <input
                className="input"
                placeholder="Open security remediation PRs without user tokens"
                value={description}
                onChange={(e) => setDescription(e.target.value)}
              />
            </FieldRow>
            <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
              <button type="submit" className="btn-primary-sm">
                Store in Host Vault
              </button>
            </div>
          </form>
        </CardBox>
      ) : (
        <div className="readonly-banner">
          Only the owner or managers can bind or revoke secrets.
        </div>
      )}
    </div>
  );
};
