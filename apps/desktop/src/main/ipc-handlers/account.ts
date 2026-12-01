import type { MainArguments } from '../../shared/desktop-contracts/edges.js';
import type { DaemonConfig, PrincipalRecord } from '../../shared/ea-types.js';
import type { MainHandlerHost } from './types.js';

export function createAccountHandlers(host: MainHandlerHost) {
  const { http } = host.coordinator;

  return {
    getActivePrincipal: async () => host.settings.get().activePrincipalId,

    setActivePrincipal: async ({ principalId }: MainArguments<'setActivePrincipal'>) => {
      await host.settings.update({ activePrincipalId: principalId });
      host.coordinator.notifyEndpointChanged();
      host.emitMainEvent('principal-changed', { principalId });
      return principalId;
    },

    listEnterprisePrincipals: async () => http.get<PrincipalRecord[]>('/api/principals'),

    upsertEnterprisePrincipal: async (args: MainArguments<'upsertEnterprisePrincipal'>) =>
      http.post<PrincipalRecord>('/api/principals', args),

    deleteEnterprisePrincipal: async ({
      principalId,
    }: MainArguments<'deleteEnterprisePrincipal'>) =>
      http.delete<{ deleted: boolean }>(`/api/principals/${encodeURIComponent(principalId)}`),

    getEndpointSettings: async () => {
      const s = host.settings.get();
      return { daemonUrl: s.daemonUrl, authToken: s.authToken };
    },

    setEndpointSettings: async ({ daemonUrl, authToken }: MainArguments<'setEndpointSettings'>) => {
      await host.settings.update({ daemonUrl, authToken });
      host.supervisor.setEndpoint(daemonUrl, authToken);
      await host.supervisor.ensureStarted();
      host.coordinator.notifyEndpointChanged();
      return { daemonUrl, authToken };
    },

    getDaemonConfig: async () => http.get<DaemonConfig>('/api/config'),

    updateDaemonConfig: async (args: MainArguments<'updateDaemonConfig'>) =>
      http.put<DaemonConfig>('/api/config', args),
  };
}
