import { GatewayHttpError } from '../../coordinator/transport/gateway-http.js';
import type { MainArguments } from '../../shared/desktop-contracts/edges.js';
import type {
  AuditRecord,
  HookRuleRecord,
  McpDoctorReport,
  McpServerStatus,
  SkillDocument,
  SkillRecord,
} from '../../shared/ea-types.js';
import type { MainHandlerHost } from './types.js';

export function createIntegrationHandlers(host: MainHandlerHost) {
  const { http } = host.coordinator;

  return {
    listMcpServers: async () => http.get<McpServerStatus[]>('/api/mcp/servers'),

    upsertMcpServer: async (args: MainArguments<'upsertMcpServer'>) =>
      http.post<McpServerStatus>('/api/mcp/servers', args),

    deleteMcpServer: async ({ serverId }: MainArguments<'deleteMcpServer'>) =>
      http.delete<{ deleted: boolean }>(`/api/mcp/servers/${encodeURIComponent(serverId)}`),

    refreshMcpServer: async ({ serverId }: MainArguments<'refreshMcpServer'>) =>
      http.post<McpServerStatus>(`/api/mcp/servers/${encodeURIComponent(serverId)}/refresh`),

    doctorMcpServer: async ({ serverId }: MainArguments<'doctorMcpServer'>) =>
      http.post<McpDoctorReport>(`/api/mcp/servers/${encodeURIComponent(serverId)}/doctor`),

    listSkillsCatalog: async ({ workspace_cwd }: MainArguments<'listSkillsCatalog'>) => {
      const q = workspace_cwd ? `?workspace_cwd=${encodeURIComponent(workspace_cwd)}` : '';
      return http.get<SkillRecord[]>(`/api/skills${q}`);
    },

    previewSkillDocument: async (args: MainArguments<'previewSkillDocument'>) =>
      http.post<SkillDocument>('/api/skills/import/preview', args),

    saveSkillDocument: async (args: MainArguments<'saveSkillDocument'>) => {
      try {
        return await http.post<SkillRecord>('/api/skills', args);
      } catch (err) {
        if (err instanceof GatewayHttpError && err.httpStatus === 409) {
          return { error: 'conflict' as const };
        }
        throw err;
      }
    },

    deleteSkillDocument: async ({ name }: MainArguments<'deleteSkillDocument'>) =>
      http.delete<{ deleted: boolean }>(`/api/skills/${encodeURIComponent(name)}`),

    revokeSkillDocument: async ({ name }: MainArguments<'revokeSkillDocument'>) =>
      http.post<{ revoked: boolean; name: string }>(`/api/skills/${encodeURIComponent(name)}/revoke`, {}),

    restoreSkillDocument: async ({ name }: MainArguments<'restoreSkillDocument'>) =>
      http.post<{ restored: boolean; name: string }>(`/api/skills/${encodeURIComponent(name)}/restore`, {}),

    listLifecycleHooks: async () => http.get<HookRuleRecord[]>('/api/hooks'),

    createLifecycleHook: async (args: MainArguments<'createLifecycleHook'>) =>
      http.post<HookRuleRecord>('/api/hooks', args),

    deleteLifecycleHook: async ({ hookId }: MainArguments<'deleteLifecycleHook'>) =>
      http.delete<{ deleted: boolean }>(`/api/hooks/${encodeURIComponent(hookId)}`),

    listSentinelAudit: async ({ session_id, limit }: MainArguments<'listSentinelAudit'>) => {
      const params = new URLSearchParams();
      if (session_id) params.set('session_id', session_id);
      if (limit !== undefined) params.set('limit', String(limit));
      const qs = params.toString();
      return http.get<AuditRecord[]>(`/api/audit${qs ? `?${qs}` : ''}`);
    },
  };
}
