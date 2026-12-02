import type { MainArguments } from '../../shared/desktop-contracts/edges.js';
import type {
  AuditRecord,
  HookRuleRecord,
  McpDoctorReport,
  McpServerStatus,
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

    saveSkillDocument: async (args: MainArguments<'saveSkillDocument'>) =>
      http.post<SkillRecord>('/api/skills', args),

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
