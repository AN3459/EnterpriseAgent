import type { MainArguments } from '../../shared/desktop-contracts/edges.js';
import type {
  AgentProfile,
  BotSecretView,
  MemoryRecord,
  SessionMeta,
} from '../../shared/ea-types.js';
import type { MainHandlerHost } from './types.js';

export function createBotHandlers(host: MainHandlerHost) {
  const { http } = host.coordinator;

  return {
    listGrokBotAgents: async () => http.get<AgentProfile[]>('/api/agents'),

    createGrokBotAgent: async (args: MainArguments<'createGrokBotAgent'>) =>
      http.post<AgentProfile>('/api/agents', args),

    updateGrokBotAgent: async ({ agentId, ...updates }: MainArguments<'updateGrokBotAgent'>) =>
      http.put<AgentProfile>(`/api/agents/${encodeURIComponent(agentId)}`, updates),

    deleteGrokBotAgent: async ({ agentId }: MainArguments<'deleteGrokBotAgent'>) =>
      http.delete<{ deleted: boolean }>(`/api/agents/${encodeURIComponent(agentId)}`),

    publishGrokBotAgent: async ({ agentId }: MainArguments<'publishGrokBotAgent'>) =>
      http.post<AgentProfile>(`/api/agents/${encodeURIComponent(agentId)}/publish`, {
        published: true,
      }),

    unpublishGrokBotAgent: async ({ agentId }: MainArguments<'unpublishGrokBotAgent'>) =>
      http.post<AgentProfile>(`/api/agents/${encodeURIComponent(agentId)}/publish`, {
        published: false,
      }),

    cloneGrokBotAgentToTeam: async ({ agentId }: MainArguments<'cloneGrokBotAgentToTeam'>) =>
      http.post<AgentProfile>(`/api/agents/${encodeURIComponent(agentId)}/publish`, {
        published: true,
        promote_to_team: true,
      }),

    listGrokBotAgentSessions: async ({ agentId }: MainArguments<'listGrokBotAgentSessions'>) => {
      const q = agentId ? `?agent_id=${encodeURIComponent(agentId)}` : '';
      return http.get<SessionMeta[]>(`/api/sessions${q}`);
    },

    listGrokBotSecrets: async ({ agentId }: MainArguments<'listGrokBotSecrets'>) =>
      http.get<BotSecretView[]>(`/api/agents/${encodeURIComponent(agentId)}/secrets`),

    putGrokBotSecret: async ({
      agentId,
      name,
      description,
      target_host,
      header_name,
      value,
    }: MainArguments<'putGrokBotSecret'>) =>
      http.post<BotSecretView>(`/api/agents/${encodeURIComponent(agentId)}/secrets`, {
        name,
        description: description ?? '',
        target_host,
        header_name,
        value,
      }),

    deleteGrokBotSecret: async ({ agentId, name }: MainArguments<'deleteGrokBotSecret'>) =>
      http.delete<{ deleted: boolean }>(
        `/api/agents/${encodeURIComponent(agentId)}/secrets/${encodeURIComponent(name)}`,
      ),

    listGrokBotMemories: async ({
      agentId,
      workspace_cwd,
      q,
    }: MainArguments<'listGrokBotMemories'>) => {
      const params = new URLSearchParams();
      if (agentId) params.set('agent_id', agentId);
      if (workspace_cwd) params.set('workspace_cwd', workspace_cwd);
      if (q) params.set('q', q);
      const qs = params.toString();
      return http.get<MemoryRecord[]>(`/api/memories${qs ? `?${qs}` : ''}`);
    },

    upsertGrokBotMemory: async (args: MainArguments<'upsertGrokBotMemory'>) =>
      http.post<MemoryRecord>('/api/memories', {
        scope: args.scope,
        workspace_cwd: args.workspace_cwd ?? null,
        agent_id: args.agent_id ?? null,
        key: args.key,
        content: args.content,
        tags: args.tags ?? [],
      }),

    deleteGrokBotMemory: async ({ memoryId }: MainArguments<'deleteGrokBotMemory'>) =>
      http.delete<{ deleted: boolean }>(`/api/memories/${encodeURIComponent(memoryId)}`),

    promoteGrokBotMemoriesToTeam: async ({
      memoryId,
      targetAgentId,
    }: MainArguments<'promoteGrokBotMemoriesToTeam'>) =>
      http.post<MemoryRecord>(`/api/memories/${encodeURIComponent(memoryId)}/promote`, {
        agent_id: targetAgentId,
      }),

    getHostPinnedAgents: async () => host.settings.get().pinnedAgentIds,

    setHostPinnedAgents: async ({ pinnedAgentIds }: MainArguments<'setHostPinnedAgents'>) => {
      const next = await host.settings.update({ pinnedAgentIds });
      return next.pinnedAgentIds;
    },

    getHostSidebarSections: async () => host.settings.get().sidebarSections,

    setHostSidebarSections: async ({ sections }: MainArguments<'setHostSidebarSections'>) => {
      const next = await host.settings.update({ sidebarSections: sections });
      return next.sidebarSections;
    },

    createGrokBotGroup: async (args: MainArguments<'createGrokBotGroup'>) =>
      http.post<AgentProfile>('/api/groups', args),

    updateGrokBotGroupMembers: async ({
      groupId,
      ...body
    }: MainArguments<'updateGrokBotGroupMembers'>) =>
      http.put<AgentProfile>(`/api/groups/${encodeURIComponent(groupId)}/members`, body),
  };
}
