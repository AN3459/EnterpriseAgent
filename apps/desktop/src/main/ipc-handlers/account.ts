import type { MainArguments } from '../../shared/desktop-contracts/edges.js';
import type {
  AdminSystemOverview,
  AuthSessionInfo,
  DaemonConfig,
  PrincipalRecord,
} from '../../shared/ea-types.js';
import { translate } from '../../shared/i18n/index.js';
import type { MainHandlerHost } from './types.js';

export function createAccountHandlers(host: MainHandlerHost) {
  const { http } = host.coordinator;

  const requireSystemAdmin = () => {
    const role = host.getCachedRole();
    if (role && role !== 'system_admin') {
      throw new Error(translate(host.settings.get().locale, 'dialogs.adminConfigOnly'));
    }
  };

  return {
    loginWithEmployeeId: async ({
      employee_id,
      password,
      remember_me,
    }: MainArguments<'loginWithEmployeeId'>) => {
      const remember = remember_me ?? true;
      const session = await http.post<AuthSessionInfo>('/api/auth/login', {
        employee_id,
        password,
        remember_me: remember,
      });
      // Never leave old employee WebSocket subscriptions connected under the new token.
      host.coordinator.resetSessionStreams();
      await host.setSessionToken(session.session_token, remember, session.principal.id);
      host.setCachedRole(session.principal.system_role ?? 'member');
      host.coordinator.notifyEndpointChanged();
      host.emitMainEvent('principal-changed', { principalId: session.principal.id });
      return session;
    },

    getCurrentAuthSession: async (): Promise<AuthSessionInfo | null> => {
      if (!host.getSessionToken()) {
        return null;
      }
      try {
        const info = await http.get<AuthSessionInfo>('/api/auth/me');
        host.setCachedRole(info.principal.system_role ?? 'member');
        await host.settings.update({ activePrincipalId: info.principal.id });
        return info;
      } catch {
        host.coordinator.resetSessionStreams();
        await host.setSessionToken('', true);
        host.setCachedRole(null);
        return null;
      }
    },

    logoutAuthSession: async () => {
      try {
        if (host.getSessionToken()) {
          await http.post<{ ok: boolean }>('/api/auth/logout');
        }
      } catch {
        // Ignore network errors while logging out
      }
      // Close before clearing the token so no reconnect can fall back to the default principal.
      host.coordinator.resetSessionStreams();
      await host.setSessionToken('', true, 'usr_alice');
      host.setCachedRole(null);
      return { ok: true };
    },

    getActivePrincipal: async () => host.settings.get().activePrincipalId,

    setActivePrincipal: async ({ principalId }: MainArguments<'setActivePrincipal'>) => {
      requireSystemAdmin();
      const previous = host.settings.get().activePrincipalId;
      if (previous !== principalId) {
        // The old session token belongs to the old employee. Clearing it keeps the single source
        // of truth aligned with the new active principal instead of sending a mismatched pair.
        host.coordinator.resetSessionStreams();
        await host.setSessionToken('', true, principalId);
      }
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

    getAdminSystemOverview: async () =>
      http.get<AdminSystemOverview>('/api/admin/overview'),

    patchUserRoleAndProfile: async ({
      userId,
      ...body
    }: MainArguments<'patchUserRoleAndProfile'>) =>
      http.patch<PrincipalRecord>(`/api/admin/users/${encodeURIComponent(userId)}/role`, body),

    putUserAssignments: async ({
      userId,
      ...body
    }: MainArguments<'putUserAssignments'>) =>
      http.put<AdminSystemOverview>(
        `/api/admin/users/${encodeURIComponent(userId)}/assignments`,
        body,
      ),

    transferAgentOwner: async ({
      agentId,
      ...body
    }: MainArguments<'transferAgentOwner'>) =>
      http.post(`/api/agents/${encodeURIComponent(agentId)}/owner`, body),

    getEndpointSettings: async () => {
      const s = host.settings.get();
      return { daemonUrl: s.daemonUrl, authToken: s.authToken };
    },

    setEndpointSettings: async ({ daemonUrl, authToken }: MainArguments<'setEndpointSettings'>) => {
      requireSystemAdmin();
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
