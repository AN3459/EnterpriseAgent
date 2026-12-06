/** Per-Bot Slack / Microsoft Teams installation state machine. */
import React, { useEffect, useState } from 'react';
import type { AgentProfile, ChannelInstallation } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canConfigureSystem, canManageTeamBot } from '../../bot-config-navigation/index.js';
import { CardField, CardItem, CardItems } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export const ChannelsTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const principal = state.authSession?.principal ?? null;
  const isSysAdmin = canConfigureSystem(principal);
  const canManage = canManageTeamBot(agent, principal);
  const [provider, setProvider] = useState<'slack' | 'teams'>('slack');
  const [workspaceId, setWorkspaceId] = useState('');
  const [workspaceName, setWorkspaceName] = useState('');
  const [tokenSecret, setTokenSecret] = useState('');
  const [externalUserId, setExternalUserId] = useState('');
  const [principalId, setPrincipalId] = useState(state.authSession?.principal.id ?? '');
  const [installations, setInstallations] = useState<ChannelInstallation[]>([]);
  const [busy, setBusy] = useState(false);
  const daemonUrl = state.endpointSettings?.daemonUrl ?? 'http://127.0.0.1:9800';

  const refresh = async () => {
    try {
      setInstallations(await runtime.mainRpc.listAgentChannels({ agentId: agent.id }));
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    }
  };

  useEffect(() => {
    void refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agent.id]);

  const handleConnect = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!workspaceId.trim() || busy) return;
    setBusy(true);
    try {
      await runtime.mainRpc.connectAgentChannel({
        agentId: agent.id,
        provider,
        workspaceOrTenantId: workspaceId.trim(),
        workspaceName: workspaceName.trim(),
        botTokenSecretName: tokenSecret.trim() || undefined,
      });
      setWorkspaceId('');
      setWorkspaceName('');
      setTokenSecret('');
      await refresh();
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const statusLabel = (status: ChannelInstallation['status']) =>
    t(`tabs.channels.status.${status}` as Parameters<typeof t>[0]);

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      <div className="sand-readonly-note">{t('tabs.channels.desc')}</div>
      <CardItems title={t('tabs.channels.installations')}>
        {installations.length === 0 ? (
          <CardItem title={t('tabs.channels.empty')} description={t('tabs.channels.emptyDesc')} />
        ) : (
          installations.map((row) => (
            <CardItem
              key={row.id}
              title={`${row.provider === 'slack' ? 'Slack' : 'Microsoft Teams'} · ${row.workspace_name || row.workspace_or_tenant_id}`}
              description={`${row.workspace_or_tenant_id} · ${statusLabel(row.status)}`}
              trailing={
                <div style={{ display: 'flex', alignItems: 'center', gap: '6px' }}>
                  {isSysAdmin && row.status === 'pending_admin_approval' && (
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      onClick={() => {
                        void runtime.mainRpc
                          .approveAgentChannel({
                            agentId: agent.id,
                            provider: row.provider,
                            workspaceOrTenantId: row.workspace_or_tenant_id,
                          })
                          .then(refresh);
                      }}
                    >
                      {t('tabs.channels.approve')}
                    </button>
                  )}
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() => {
                      void runtime.mainRpc
                        .disconnectAgentChannel({
                          agentId: agent.id,
                          provider: row.provider,
                          workspaceId: row.workspace_or_tenant_id,
                        })
                        .then(refresh);
                    }}
                  >
                    {t('tabs.channels.disconnect')}
                  </button>
                </div>
              }
            />
          ))
        )}
      </CardItems>

      {canManage ? (
        <form
          onSubmit={(e) => void handleConnect(e)}
          style={{ display: 'flex', flexDirection: 'column', gap: '10px' }}
        >
          <div className="sand-row-2">
            <CardField label={t('tabs.channels.provider')}>
              <select
                value={provider}
                onChange={(e) => setProvider(e.target.value as 'slack' | 'teams')}
              >
                <option value="slack">Slack</option>
                <option value="teams">Microsoft Teams</option>
              </select>
            </CardField>
            <CardField label={t('tabs.channels.workspaceId')}>
              <input
                value={workspaceId}
                placeholder={t('tabs.channels.workspaceIdPlaceholder')}
                onChange={(e) => setWorkspaceId(e.target.value)}
              />
            </CardField>
          </div>
          <div className="sand-row-2">
            <CardField label={t('tabs.channels.workspaceName')}>
              <input value={workspaceName} onChange={(e) => setWorkspaceName(e.target.value)} />
            </CardField>
            <CardField label={t('tabs.channels.tokenSecret')}>
              <input value={tokenSecret} onChange={(e) => setTokenSecret(e.target.value)} />
            </CardField>
          </div>
          <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
            <button type="submit" className="sand-btn" data-variant="primary" data-size="sm">
              {t('tabs.channels.connect')}
            </button>
          </div>
        </form>
      ) : (
        <div className="sand-readonly-note">{t('tabs.channels.readonly')}</div>
      )}

      <CardItems title={t('tabs.channels.identityLinks')}>
        <div className="sand-card-inset">
          <div className="sand-row-2">
            <CardField label={t('tabs.channels.externalUser')}>
              <input
                value={externalUserId}
                placeholder="U01234567"
                onChange={(e) => setExternalUserId(e.target.value)}
              />
            </CardField>
            <CardField label={t('tabs.channels.principal')}>
              <select value={principalId} onChange={(e) => setPrincipalId(e.target.value)}>
                {state.principals.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.display_name} ({p.id})
                  </option>
                ))}
              </select>
            </CardField>
          </div>
          <div className="sand-card-actions">
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              disabled={!externalUserId.trim() || !principalId}
              onClick={() =>
                void runtime.mainRpc
                  .linkChannelIdentity({
                    provider,
                    externalUserId: externalUserId.trim(),
                    principalId,
                  })
                  .then(() => setExternalUserId(''))
                  .catch((err) =>
                    runtime.setError(err instanceof Error ? err.message : String(err)),
                  )
              }
            >
              {t('tabs.channels.linkIdentity')}
            </button>
          </div>
        </div>
      </CardItems>

      <CardItems title={t('tabs.channels.webhook')}>
        <CardItem
          title={t('tabs.channels.webhookTitle')}
          description={`${daemonUrl}/api/channels/${provider}/${agent.id}/events`}
        />
      </CardItems>
    </div>
  );
};
