import { isLoopbackDaemonUrl, normalizeDaemonUrl } from '../../shared/daemon-endpoint.js';
import type { MainArguments } from '../../shared/desktop-contracts/edges.js';
import type {
  AdminSystemOverview,
  AuthSessionInfo,
  BulkImportUsersResult,
  DaemonConfig,
  DaemonDrainResult,
  DaemonReadiness,
  DepartmentConnectorBinding,
  DepartmentConnectorGrant,
  DepartmentConnectorTestResult,
  DepartmentDelegationRule,
  DepartmentMigrationPreview,
  DepartmentServiceIdentity,
  DepartmentView,
  PrincipalRecord,
  ServerCapabilities,
} from '../../shared/ea-types.js';
import { translate } from '../../shared/i18n/index.js';
import { probeDaemonEndpoint } from '../settings/daemon-probe.js';
import type { MainHandlerHost } from './types.js';

export function createAccountHandlers(host: MainHandlerHost) {
  const { http } = host.coordinator;

  const negotiate = async (session: AuthSessionInfo) => {
    try {
      const server = await http.request<ServerCapabilities>('/api/capabilities', {
        headers: { 'X-EA-Session-Token': session.session_token, 'X-EA-Protocol-Version': '2' },
      });
      if (server.minimum_client_version > 2 || server.negotiated_version !== 2) {
        throw new Error(translate(host.settings.get().locale, 'dialogs.upgradeClient'));
      }
      session.server = server;
      session.capabilities = server.capabilities;
    } catch (error) {
      const status = (error as { httpStatus?: number }).httpStatus;
      if (status === 404) return; // Legacy daemon.
      if (status === 426) throw new Error(translate(host.settings.get().locale, 'dialogs.upgradeClient'));
      throw error;
    }
  };

  const requireSystemAdmin = () => {
    const role = host.getCachedRole();
    if (role && role !== 'system_admin') {
      throw new Error(translate(host.settings.get().locale, 'dialogs.adminConfigOnly'));
    }
  };

  const requireImportAdmin = () => {
    if (host.getCachedRole() !== 'system_admin' || !host.getSessionToken()) {
      throw new Error(translate(host.settings.get().locale, 'dialogs.adminConfigOnly'));
    }
  };

  const endpointSettings = () => {
    const { daemonUrl, authToken, serverLabel } = host.settings.get();
    return {
      daemonUrl,
      authToken,
      serverLabel,
      allowDemoAccounts: !host.isPackaged && isLoopbackDaemonUrl(daemonUrl),
    };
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
      await negotiate(session);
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
      let info: AuthSessionInfo;
      try {
        info = await http.get<AuthSessionInfo>('/api/auth/me');
      } catch {
        host.coordinator.resetSessionStreams();
        await host.setSessionToken('', true);
        host.setCachedRole(null);
        return null;
      }
      await negotiate(info);
      host.setCachedRole(info.principal.system_role ?? 'member');
      await host.settings.update({ activePrincipalId: info.principal.id });
      return info;
    },

    updateMyProfile: async (body: MainArguments<'updateMyProfile'>) =>
      http.patch<PrincipalRecord>('/api/auth/me/profile', body),

    changeMyPassword: async (body: MainArguments<'changeMyPassword'>) =>
      http.post<{ ok: boolean; revoked_other_sessions: number }>('/api/auth/me/password', body),

    bulkImportEnterprisePrincipals: async (body: MainArguments<'bulkImportEnterprisePrincipals'>) => {
      requireImportAdmin();
      return http.post<BulkImportUsersResult>('/api/admin/users/bulk-import', body);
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

    getAdminSystemOverview: async () => http.get<AdminSystemOverview>('/api/admin/overview'),

    getAdminOpsOverview: async () =>
      http.get<import('../../shared/ea-types.js').AdminOpsOverview>('/api/admin/ops/overview'),

    listDepartments: async () =>
      http.get<import('../../shared/ea-types.js').DepartmentView[]>('/api/departments'),

    createDepartment: async (args: MainArguments<'createDepartment'>) =>
      http.post<import('../../shared/ea-types.js').DepartmentView>('/api/departments', args),

    patchDepartment: async ({ departmentId, ...body }: MainArguments<'patchDepartment'>) =>
      http.patch<import('../../shared/ea-types.js').DepartmentView>(
        `/api/departments/${encodeURIComponent(departmentId)}`,
        body,
      ),

    setDepartmentLeader: async ({ departmentId, ...body }: MainArguments<'setDepartmentLeader'>) =>
      http.put<import('../../shared/ea-types.js').DepartmentView>(
        `/api/departments/${encodeURIComponent(departmentId)}/leader`,
        body,
      ),

    putDepartmentMember: async ({
      departmentId,
      principalId,
      ...body
    }: MainArguments<'putDepartmentMember'>) =>
      http.put<import('../../shared/ea-types.js').DepartmentView>(
        `/api/departments/${encodeURIComponent(departmentId)}/members/${encodeURIComponent(principalId)}`,
        body,
      ),

    bindDepartmentBot: async ({
      departmentId,
      agentId,
      ...body
    }: MainArguments<'bindDepartmentBot'>) =>
      http.put<import('../../shared/ea-types.js').DepartmentView>(
        `/api/departments/${encodeURIComponent(departmentId)}/bots/${encodeURIComponent(agentId)}`,
        body,
      ),

    getDepartment: async ({ departmentId }: MainArguments<'getDepartment'>) =>
      http.get<DepartmentView>(`/api/departments/${encodeURIComponent(departmentId)}`),

    getDepartmentMigrationPreview: async () =>
      http.get<DepartmentMigrationPreview>('/api/departments/migration-preview'),

    retireAgent: async ({ agentId, ...body }: MainArguments<'retireAgent'>) =>
      http.post<DepartmentView>(`/api/agents/${encodeURIComponent(agentId)}/retire`, body),

    listDepartmentIdentities: async ({ departmentId }: MainArguments<'listDepartmentIdentities'>) =>
      http.get<DepartmentServiceIdentity[]>(
        `/api/departments/${encodeURIComponent(departmentId)}/identities`,
      ),

    createDepartmentIdentity: async ({
      departmentId,
      ...body
    }: MainArguments<'createDepartmentIdentity'>) =>
      http.post<{ identity_id: string }>(
        `/api/departments/${encodeURIComponent(departmentId)}/identities`,
        body,
      ),

    disableDepartmentIdentity: async ({
      departmentId,
      identityId,
    }: MainArguments<'disableDepartmentIdentity'>) => {
      await http.delete<unknown>(
        `/api/departments/${encodeURIComponent(departmentId)}/identities/${encodeURIComponent(identityId)}`,
      );
      return { disabled: true };
    },

    listDepartmentConnectors: async ({ departmentId }: MainArguments<'listDepartmentConnectors'>) =>
      http.get<DepartmentConnectorBinding[]>(
        `/api/departments/${encodeURIComponent(departmentId)}/connectors`,
      ),

    bindDepartmentConnector: async ({
      departmentId,
      ...body
    }: MainArguments<'bindDepartmentConnector'>) =>
      http.post<{ connector_id: string }>(
        `/api/departments/${encodeURIComponent(departmentId)}/connectors`,
        body,
      ),

    testDepartmentConnector: async ({
      departmentId,
      connectorId,
    }: MainArguments<'testDepartmentConnector'>) =>
      http.post<DepartmentConnectorTestResult>(
        `/api/departments/${encodeURIComponent(departmentId)}/connectors/${encodeURIComponent(connectorId)}/test`,
        {},
      ),

    listConnectorGrants: async ({
      departmentId,
      connectorId,
    }: MainArguments<'listConnectorGrants'>) =>
      http.get<DepartmentConnectorGrant[]>(
        `/api/departments/${encodeURIComponent(departmentId)}/connectors/${encodeURIComponent(connectorId)}/grants`,
      ),

    createConnectorGrant: async ({
      departmentId,
      connectorId,
      ...body
    }: MainArguments<'createConnectorGrant'>) =>
      http.post<{ grant_id: string }>(
        `/api/departments/${encodeURIComponent(departmentId)}/connectors/${encodeURIComponent(connectorId)}/grants`,
        body,
      ),

    revokeConnectorGrant: async ({
      departmentId,
      connectorId,
      grantId,
    }: MainArguments<'revokeConnectorGrant'>) => {
      await http.delete<unknown>(
        `/api/departments/${encodeURIComponent(departmentId)}/connectors/${encodeURIComponent(connectorId)}/grants/${encodeURIComponent(grantId)}`,
      );
      return { revoked: true };
    },

    listDepartmentDelegations: async ({ departmentId }: MainArguments<'listDepartmentDelegations'>) =>
      http.get<DepartmentDelegationRule[]>(
        `/api/departments/${encodeURIComponent(departmentId)}/delegations`,
      ),

    createDepartmentDelegation: async ({
      departmentId,
      ...body
    }: MainArguments<'createDepartmentDelegation'>) =>
      http.post<{ delegation_id: string }>(
        `/api/departments/${encodeURIComponent(departmentId)}/delegations`,
        body,
      ),

    revokeDepartmentDelegation: async ({
      departmentId,
      delegationId,
    }: MainArguments<'revokeDepartmentDelegation'>) => {
      await http.delete<unknown>(
        `/api/departments/${encodeURIComponent(departmentId)}/delegations/${encodeURIComponent(delegationId)}`,
      );
      return { revoked: true };
    },

    getDaemonReadiness: async () => http.get<DaemonReadiness>('/api/readiness'),

    setDaemonDrain: async ({ draining }: MainArguments<'setDaemonDrain'>) =>
      http.post<DaemonDrainResult>('/api/admin/drain', { draining }),

    patchUserRoleAndProfile: async ({
      userId,
      ...body
    }: MainArguments<'patchUserRoleAndProfile'>) =>
      http.patch<PrincipalRecord>(`/api/admin/users/${encodeURIComponent(userId)}/role`, body),

    putUserAssignments: async ({ userId, ...body }: MainArguments<'putUserAssignments'>) =>
      http.put<AdminSystemOverview>(
        `/api/admin/users/${encodeURIComponent(userId)}/assignments`,
        body,
      ),

    transferAgentOwner: async ({ agentId, ...body }: MainArguments<'transferAgentOwner'>) =>
      http.post(`/api/agents/${encodeURIComponent(agentId)}/owner`, body),

    getEndpointSettings: async () => endpointSettings(),

    testDaemonEndpoint: ({ daemonUrl, authToken }: MainArguments<'testDaemonEndpoint'>) =>
      probeDaemonEndpoint(daemonUrl, authToken),

    setEndpointSettings: async ({ daemonUrl, authToken }: MainArguments<'setEndpointSettings'>) => {
      const normalized = normalizeDaemonUrl(daemonUrl);
      if (!normalized)
        throw new Error(translate(host.settings.get().locale, 'login.server.invalidUrl'));
      const previous = host.settings.get();
      const serverChanged = normalizeDaemonUrl(previous.daemonUrl) !== normalized;
      if (serverChanged) {
        host.coordinator.resetSessionStreams();
        await host.setSessionToken('', true, 'usr_alice');
        host.setCachedRole(null);
      }
      await host.settings.update({
        daemonUrl: normalized,
        authToken: authToken.trim(),
        serverLabel: serverChanged ? undefined : previous.serverLabel,
      });
      host.supervisor.setEndpoint(normalized, authToken.trim());
      await host.supervisor.ensureStarted();
      host.coordinator.notifyEndpointChanged();
      return { ...endpointSettings(), serverChanged };
    },

    getDaemonConfig: async () => http.get<DaemonConfig>('/api/config'),

    updateDaemonConfig: async (args: MainArguments<'updateDaemonConfig'>) => {
      if (host.getCachedRole() !== 'system_admin') {
        throw new Error(translate(host.settings.get().locale, 'dialogs.adminConfigOnly'));
      }
      return http.put<DaemonConfig>('/api/config', args);
    },
  };
}
