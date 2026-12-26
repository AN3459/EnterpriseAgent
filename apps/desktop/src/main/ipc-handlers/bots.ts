import { GatewayHttpError } from '../../coordinator/transport/gateway-http.js';
import type { MainArguments } from '../../shared/desktop-contracts/edges.js';
import type {
  DesktopEvent, DesktopOverview,
  AgentProfile,
  AgentConnectorsResponse,
  AgentConnectorsResult,
  DeviceCodeChallenge,
  DeviceCodePoll,
  McpPresetTemplate,
  McpRuntimeCheck,
  McpServerStatus,
  McpSnippetServer,
  AgentTaskView,
  AgentWorkSnapshot,
  BotSecretView,
  BotTemplateRecipe,
  BatchPromoteMemoriesResponse,
  BotMarkdownDocView,
  ImportedPersonalMemoryDoc,
  ImportMemoryResponse,
  MemoryCandidate,
  MemoryFolderView,
  TeamContextSummaryView,
  ChannelIdentityLink,
  ChannelInstallation,
  GroupSharedArtifact,
  GroupSharedArtifactContent,
  MemoryRecord,
  NotificationInbox,
  NotificationRecord,
  ProactiveMessageRecord,
  ProactivePreferences,
  ProactiveResponseResult,
  PersistedRunApproval,
  PersistedRunStep,
  PersistedRunSummary,
  SessionMeta,
  TeamReviewItem,
  ToolCatalogEntry,
  ToolProfilePreviewResponse,
  AgentToolBindingView,
  EffectiveTools,
  ToolEnvMigrationPreview,
  SaveDepartmentProfileResponse,
  SaveAgentToolBindingResponse,
  DepartmentToolProfilesView,
  BotWorkspaceConfig,
  WorkspaceDiagnosticReport,
  ProjectRootEntry,
  DepartmentProjectView,
  ProjectMemberView,
  ProjectChangeSetPreview,
  ProjectPublishResult,
  LegacyWorkspaceMigrationPreview,
  LegacyWorkspaceMigrationResult,
  GitRemoteApprovalView,
  BotConversationView,
  BotConversationDetailView,
  BotCollabPolicyView,
  SharedEntryView,
  SharedArtifactRef,
  SharedReadResponse,
  WorkflowDefinitionRecord,
  WorkflowRunRecord,
  MaintenanceItemRecord,
  RoutineBindingRecord,
  DepartmentDispatchPreview,
  KnowledgeEntryView,
  KnowledgeProposalReceipt,
  PinnedSharedSpecView,
  RdDepartmentStatusView,
  RdPipelineResult,
  RdPipelineRunView,
  RdWebhookConfigReceipt,
} from '../../shared/ea-types.js';
import type { MainHandlerHost } from './types.js';

// Electron IPC does not preserve GatewayHttpError fields. Only a valid
// status response may tell the renderer that initialization is available.
async function readPipelineResult(
  request: Promise<RdDepartmentStatusView>,
  fallback: 'unavailable' | 'initialization_failed',
): Promise<RdPipelineResult> {
  try {
    const result = await request;
    if (
      typeof result?.ready !== 'boolean' ||
      typeof result.workflow_registered !== 'boolean' ||
      !Array.isArray(result.active_jobs) ||
      !Array.isArray(result.pinned_specs) ||
      !Array.isArray(result.recent_runs)
    ) return { error: 'unavailable' };
    return result;
  } catch (error) {
    if (error instanceof GatewayHttpError) {
      if (error.httpStatus === 404 || error.httpStatus === 405) return { error: 'unsupported' };
      if (error.httpStatus === 401) return { error: 'sign_in' };
      if (error.httpStatus === 403) return { error: 'forbidden' };
    }
    return { error: fallback };
  }
}

export function createBotHandlers(host: MainHandlerHost) {
  const { http } = host.coordinator;
  const sessionQuery = (id?: string) => id ? `?session_id=${encodeURIComponent(id)}` : '';
  const connectorPath = (agentId: string) => `/api/agents/${encodeURIComponent(agentId)}/connectors`;

  return {
    listMcpPresets: async () => http.get<McpPresetTemplate[]>('/api/mcp/presets'),
    checkMcpRuntimes: async () => http.get<McpRuntimeCheck[]>('/api/mcp/runtimes'),
    parseMcpSnippet: async (args: MainArguments<'parseMcpSnippet'>) =>
      http.post<{ servers: McpSnippetServer[] }>('/api/mcp/parse-snippet', args),
    listAgentConnectors: async ({
      agentId,
    }: MainArguments<'listAgentConnectors'>): Promise<AgentConnectorsResult> => {
      try {
        return await http.get<AgentConnectorsResponse>(connectorPath(agentId));
      } catch (error) {
        if (error instanceof GatewayHttpError) {
          if (error.httpStatus === 404) return { error: 'not_found' };
          if (error.httpStatus === 401) return { error: 'sign_in' };
          if (error.httpStatus === 403) return { error: 'forbidden' };
        }
        return { error: 'unavailable' };
      }
    },
    upsertAgentConnector: async ({ agentId, ...args }: MainArguments<'upsertAgentConnector'>) =>
      http.post<McpServerStatus>(connectorPath(agentId), args),
    deleteAgentConnector: async ({ agentId, connectorId }: MainArguments<'deleteAgentConnector'>) =>
      http.delete<{ deleted: boolean }>(`${connectorPath(agentId)}/${encodeURIComponent(connectorId)}`),
    testAgentConnector: async ({ agentId, connectorId }: MainArguments<'testAgentConnector'>) =>
      http.post<{ status: McpServerStatus; latency_ms: number }>(`${connectorPath(agentId)}/${encodeURIComponent(connectorId)}/test`),
    startOutlookDeviceCode: async ({ agentId, ...args }: MainArguments<'startOutlookDeviceCode'>) =>
      http.post<DeviceCodeChallenge>(`${connectorPath(agentId)}/outlook/device-code`, args),
    pollOutlookDeviceCode: async ({ agentId, ...args }: MainArguments<'pollOutlookDeviceCode'>) =>
      http.post<DeviceCodePoll>(`${connectorPath(agentId)}/outlook/device-poll`, args),
    listGrokBotAgents: async () => http.get<AgentProfile[]>('/api/agents'),

    createGrokBotAgent: async (args: MainArguments<'createGrokBotAgent'>) =>
      http.post<AgentProfile>('/api/agents', args),

    updateGrokBotAgent: async ({ agentId, ...updates }: MainArguments<'updateGrokBotAgent'>) =>
      http.put<AgentProfile>(`/api/agents/${encodeURIComponent(agentId)}`, updates),

    deleteGrokBotAgent: async ({ agentId }: MainArguments<'deleteGrokBotAgent'>) =>
      http.delete<{ deleted: boolean }>(`/api/agents/${encodeURIComponent(agentId)}`),

    publishGrokBotAgent: async ({
      agentId,
    }: MainArguments<'publishGrokBotAgent'>) =>
      http.post<AgentProfile>(`/api/agents/${encodeURIComponent(agentId)}/publish`, {
        published: true,
      }),

    unpublishGrokBotAgent: async ({ agentId }: MainArguments<'unpublishGrokBotAgent'>) =>
      http.post<AgentProfile>(`/api/agents/${encodeURIComponent(agentId)}/publish`, {
        published: false,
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

    listUserNotifications: async ({
      unreadOnly,
      limit,
    }: MainArguments<'listUserNotifications'>) => {
      const params = new URLSearchParams();
      if (unreadOnly) params.set('unread_only', 'true');
      if (limit) params.set('limit', String(limit));
      const qs = params.toString();
      return http.get<NotificationInbox>(`/api/notifications${qs ? `?${qs}` : ''}`);
    },

    markNotificationRead: async ({
      notificationId,
    }: MainArguments<'markNotificationRead'>) =>
      http.post<{ unread_count: number }>(
        `/api/notifications/${encodeURIComponent(notificationId)}/read`,
        {},
      ),

    markAllNotificationsRead: async () =>
      http.post<{ unread_count: number }>('/api/notifications/read-all', {}),

    clearReadNotifications: async () =>
      http.delete<{ deleted: number }>('/api/notifications/read'),

    sendTestNotification: async () =>
      http.post<{ notification: NotificationRecord; unread_count: number }>(
        '/api/notifications/test',
        { locale: host.settings.get().locale },
      ),

    listGrokBotMemories: async ({
      exact,
      agentId,
      workspace_cwd,
      q,
    }: MainArguments<'listGrokBotMemories'>) => {
      const params = new URLSearchParams();
      if (agentId) params.set('agent_id', agentId);
      if (workspace_cwd) params.set('workspace_cwd', workspace_cwd);
      if (exact) params.set('exact', exact);
      else if (q) params.set('q', q);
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
        tier: args.tier ?? 'log',
        learned_at_ms: args.learned_at_ms ?? 0,
      }),

    deleteGrokBotMemory: async ({ memoryId, privateRevision }: MainArguments<'deleteGrokBotMemory'>) => {
      const query = privateRevision === undefined ? '' : `?private_revision=${encodeURIComponent(privateRevision)}`;
      return http.delete<{ deleted: boolean }>(`/api/memories/${encodeURIComponent(memoryId)}${query}`);
    },

    promoteGrokBotMemoriesToTeam: async ({
      memoryId,
      targetAgentId,
    }: MainArguments<'promoteGrokBotMemoriesToTeam'>) =>
      http.post<MemoryRecord>(`/api/memories/${encodeURIComponent(memoryId)}/promote`, {
        agent_id: targetAgentId,
      }),

    promoteGrokBotMemoriesBatch: async ({
      factIds,
      targetAgentId,
    }: MainArguments<'promoteGrokBotMemoriesBatch'>) =>
      http.post<BatchPromoteMemoriesResponse>('/api/memories/promote-batch', {
        fact_ids: factIds,
        target_agent_id: targetAgentId,
      }),

    manageMemoryIsolation: async ({agentId,...request}: MainArguments<'manageMemoryIsolation'>) =>
      http.post<MemoryCandidate[]>(`/api/agents/${encodeURIComponent(agentId)}/memory-isolation`,request),

    getGrokBotMemorySummary: async ({ agentId }: MainArguments<'getGrokBotMemorySummary'>) =>
      http.get<TeamContextSummaryView>(
        `/api/agents/${encodeURIComponent(agentId)}/memory-summary`,
      ),

    getGrokBotMemoryFolder: async ({ agentId }: MainArguments<'getGrokBotMemoryFolder'>) =>
      http.get<MemoryFolderView>(
        `/api/agents/${encodeURIComponent(agentId)}/memory-folder`,
      ),

    dreamGrokBotMemory: async ({ agentId }: MainArguments<'dreamGrokBotMemory'>) =>
      http.post<TeamContextSummaryView>(
        `/api/agents/${encodeURIComponent(agentId)}/dream`,
        { kind: 'manual' },
      ),

    importGrokBotMemory: async ({
      exportedText,
      targetAgentId,
    }: MainArguments<'importGrokBotMemory'>) =>
      http.post<ImportMemoryResponse>('/api/memories/import', {
        exported_text: exportedText,
        target_agent_id: targetAgentId ?? null,
      }),

    listBotTemplates: async () => http.get<BotTemplateRecipe[]>('/api/templates'),

    createBotFromTemplate: async ({
      templateId,
      targetKind,
      visibility,
      handle,
      name,
      role,
      tools,
      creatorContext,
      initiator,
      placement,
      tool_binding,
    }: MainArguments<'createBotFromTemplate'>) =>
      http.post<AgentProfile>('/api/agents/from-template', {
        template_id: templateId,
        target_kind: targetKind,
        visibility,
        handle,
        name: name ?? null,
        role: role ?? null,
        tools: tools ?? [],
        creator_context: creatorContext ?? null,
        initiator: initiator ?? 'template_import',
        placement: placement ?? null,
        ...(tool_binding !== undefined ? { tool_binding } : {}),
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

    duplicateGrokBotAgent: async ({ agentId, ...body }: MainArguments<'duplicateGrokBotAgent'>) =>
      http.post<{ agent: AgentProfile; clone_receipt_id: string }>(
        `/api/agents/${encodeURIComponent(agentId)}/clone`,
        body,
      ),

    listAgentTasks: async ({
      agentId,
      includeRecentlyDone,
    }: MainArguments<'listAgentTasks'>) => {
      const q = includeRecentlyDone ? '?include_recently_done=true' : '';
      return http.get<AgentTaskView[]>(
        `/api/agents/${encodeURIComponent(agentId)}/tasks${q}`,
      );
    },

    createAgentTask: async ({ agentId, ...body }: MainArguments<'createAgentTask'>) =>
      http.post<AgentTaskView>(`/api/agents/${encodeURIComponent(agentId)}/tasks`, body),

    patchAgentTask: async ({
      agentId,
      taskId,
      ...body
    }: MainArguments<'patchAgentTask'>) =>
      http.patch<AgentTaskView>(
        `/api/agents/${encodeURIComponent(agentId)}/tasks/${encodeURIComponent(taskId)}`,
        body,
      ),

    getAgentWork: async ({ agentId }: MainArguments<'getAgentWork'>) =>
      http.get<AgentWorkSnapshot>(`/api/agents/${encodeURIComponent(agentId)}/work`),

    cancelAgentQueuedTask: async ({ agentId, queueId }: MainArguments<'cancelAgentQueuedTask'>) =>
      http.delete<{ cancelled: boolean }>(`/api/agents/${encodeURIComponent(agentId)}/queue/${encodeURIComponent(queueId)}`),

    listAgentReviews: async ({ agentId, status }: MainArguments<'listAgentReviews'>) => {
      const q = status ? `?status=${encodeURIComponent(status)}` : '';
      return http.get<TeamReviewItem[]>(
        `/api/agents/${encodeURIComponent(agentId)}/reviews${q}`,
      );
    },

    resolveAgentReview: async ({
      agentId,
      reviewId,
      decision,
      note,
    }: MainArguments<'resolveAgentReview'>) =>
      http.post<TeamReviewItem>(
        `/api/agents/${encodeURIComponent(agentId)}/reviews/${encodeURIComponent(reviewId)}/resolve`,
        { decision, note },
      ),

    listAgentChannels: async ({ agentId }: MainArguments<'listAgentChannels'>) =>
      http.get<ChannelInstallation[]>(
        `/api/agents/${encodeURIComponent(agentId)}/channels`,
      ),

    connectAgentChannel: async ({
      agentId,
      provider,
      workspaceOrTenantId,
      workspaceName,
      botTokenSecretName,
      signingSecret,
    }: MainArguments<'connectAgentChannel'>) =>
      http.post<ChannelInstallation>(
        `/api/agents/${encodeURIComponent(agentId)}/channels/${encodeURIComponent(provider)}/connect`,
        {
          workspace_or_tenant_id: workspaceOrTenantId,
          workspace_name: workspaceName ?? '',
          bot_token_secret_name: botTokenSecretName,
          signing_secret: signingSecret,
        },
      ),

    approveAgentChannel: async ({
      agentId,
      provider,
      workspaceOrTenantId,
    }: MainArguments<'approveAgentChannel'>) =>
      http.post<ChannelInstallation>(
        `/api/agents/${encodeURIComponent(agentId)}/channels/${encodeURIComponent(provider)}/approve`,
        { workspace_or_tenant_id: workspaceOrTenantId },
      ),

    disconnectAgentChannel: async ({
      agentId,
      provider,
      workspaceId,
    }: MainArguments<'disconnectAgentChannel'>) =>
      http.delete<{ deleted: boolean }>(
        `/api/agents/${encodeURIComponent(agentId)}/channels/${encodeURIComponent(provider)}?workspace_id=${encodeURIComponent(workspaceId)}`,
      ),

    listSessionArtifacts: async ({ sessionId }: MainArguments<'listSessionArtifacts'>) =>
      http.get<GroupSharedArtifact[]>(
        `/api/sessions/${encodeURIComponent(sessionId)}/artifacts`,
      ),

    readSessionArtifact: async ({
      sessionId,
      path,
    }: MainArguments<'readSessionArtifact'>) =>
      http.get<GroupSharedArtifactContent>(
        `/api/sessions/${encodeURIComponent(sessionId)}/artifacts/content?path=${encodeURIComponent(path)}`,
      ),

    linkChannelIdentity: async ({
      provider,
      externalUserId,
      principalId,
    }: MainArguments<'linkChannelIdentity'>) =>
      http.post<ChannelIdentityLink>(`/api/channels/${encodeURIComponent(provider)}/identities`, {
        external_user_id: externalUserId,
        principal_id: principalId,
      }),

    getBotSoulDoc: async ({ agentId }: MainArguments<'getBotSoulDoc'>) =>
      http.get<BotMarkdownDocView>(`/api/agents/${encodeURIComponent(agentId)}/soul-doc`),
    putBotSoulDoc: async ({ agentId, markdown }: MainArguments<'putBotSoulDoc'>) =>
      http.put<BotMarkdownDocView>(`/api/agents/${encodeURIComponent(agentId)}/soul-doc`, {
        markdown,
      }),
    getBotMemoryDoc: async ({ agentId }: MainArguments<'getBotMemoryDoc'>) =>
      http.get<BotMarkdownDocView>(`/api/agents/${encodeURIComponent(agentId)}/memory-doc`),
    importPersonalMemoryDoc: async ({ agentId, exportedText }: MainArguments<'importPersonalMemoryDoc'>) =>
      http.post<ImportedPersonalMemoryDoc>(
        `/api/agents/${encodeURIComponent(agentId)}/docs/memory/import`,
        { exported_text: exportedText },
      ),
    putBotMemoryDoc: async ({ agentId, markdown, expectedVersion }: MainArguments<'putBotMemoryDoc'>) =>
      http.put<BotMarkdownDocView>(`/api/agents/${encodeURIComponent(agentId)}/memory-doc`, {
        markdown,
        expected_version: expectedVersion,
      }),
    cancelGroupMemberTurn: async ({
      sessionId,
      agentId,
      reason,
    }: MainArguments<'cancelGroupMemberTurn'>) =>
      http.post<{ delivered: boolean; agent_id: string; session_id: string }>(
        `/api/sessions/${encodeURIComponent(sessionId)}/group-turns/${encodeURIComponent(agentId)}/cancel`,
        { reason },
      ),

    listProactiveMessages: async ({
      limit,
      reply_state,
      department_id,
    }: MainArguments<'listProactiveMessages'>) => {
      const qs = new URLSearchParams();
      if (limit !== undefined) qs.set('limit', String(limit));
      if (reply_state) qs.set('reply_state', reply_state);
      if (department_id) qs.set('department_id', department_id);
      const q = qs.toString();
      return http.get<ProactiveMessageRecord[]>(
        q ? `/api/proactive-messages?${q}` : '/api/proactive-messages',
      );
    },

    respondProactiveMessage: async ({
      messageId,
      ...body
    }: MainArguments<'respondProactiveMessage'>) =>
      http.post<ProactiveResponseResult>(
        `/api/proactive-messages/${encodeURIComponent(messageId)}/responses`,
        body,
      ),

    getProactivePreferences: async () =>
      http.get<ProactivePreferences>('/api/proactive-messages/preferences'),

    updateProactivePreferences: async (body: MainArguments<'updateProactivePreferences'>) =>
      http.put<ProactivePreferences>('/api/proactive-messages/preferences', body),

    listSessionRuns: async ({ sessionId, before }: MainArguments<'listSessionRuns'>) =>
      http.get<PersistedRunSummary[]>(
        before
          ? `/api/sessions/${encodeURIComponent(sessionId)}/runs?before=${encodeURIComponent(before)}`
          : `/api/sessions/${encodeURIComponent(sessionId)}/runs`,
      ),

    getRunSteps: async ({ runId }: MainArguments<'getRunSteps'>) =>
      http.get<PersistedRunStep[]>(`/api/runs/${encodeURIComponent(runId)}/steps`),

    getRunApprovals: async ({ runId }: MainArguments<'getRunApprovals'>) =>
      http.get<PersistedRunApproval[]>(`/api/runs/${encodeURIComponent(runId)}/approvals`),

    cancelRun: async ({ runId, expectedRevision, requestKey }: MainArguments<'cancelRun'>) =>
      http.post<unknown>(`/api/runs/${encodeURIComponent(runId)}/cancel`, {
        expected_revision: expectedRevision,
        ...(requestKey ? { request_key: requestKey } : {}),
      }),

    resumeRun: async ({ runId, expectedRevision, requestKey }: MainArguments<'resumeRun'>) =>
      http.post<unknown>(`/api/runs/${encodeURIComponent(runId)}/resume`, {
        expected_revision: expectedRevision,
        request_key: requestKey,
      }),

    getToolCatalog: async () => http.get<ToolCatalogEntry[]>('/api/tool-catalog'),

    listDepartmentToolProfiles: async ({ departmentId }: MainArguments<'listDepartmentToolProfiles'>) =>
      http.get<DepartmentToolProfilesView>(
        `/api/departments/${encodeURIComponent(departmentId)}/tool-profiles`,
      ),

    saveDepartmentToolProfile: async ({
      departmentId,
      ...body
    }: MainArguments<'saveDepartmentToolProfile'>) =>
      http.post<SaveDepartmentProfileResponse>(
        `/api/departments/${encodeURIComponent(departmentId)}/tool-profiles`,
        body,
      ),

    previewToolProfile: async (body: MainArguments<'previewToolProfile'>) =>
      http.post<ToolProfilePreviewResponse>('/api/tool-profiles/preview', body),

    getAgentToolBinding: async ({ agentId }: MainArguments<'getAgentToolBinding'>) =>
      http.get<AgentToolBindingView>(`/api/agents/${encodeURIComponent(agentId)}/tool-binding`),

    saveAgentToolBinding: async ({
      agentId,
      ...body
    }: MainArguments<'saveAgentToolBinding'>) =>
      http.put<SaveAgentToolBindingResponse>(
        `/api/agents/${encodeURIComponent(agentId)}/tool-binding`,
        body,
      ),

    getSessionEffectiveTools: async ({ sessionId }: MainArguments<'getSessionEffectiveTools'>) =>
      http.get<EffectiveTools>(`/api/sessions/${encodeURIComponent(sessionId)}/effective-tools`),

    getToolEnvMigrationPreview: async () =>
      http.get<ToolEnvMigrationPreview>('/api/tool-profiles/env-migration-preview'),

    applyToolEnvMigration: async (body: MainArguments<'applyToolEnvMigration'>) =>
      http.post<ToolEnvMigrationPreview>('/api/tool-profiles/env-migration-apply', body),

    listProjectRoots: async () => http.get<ProjectRootEntry[]>('/api/project-roots'),

    listDepartmentProjects: async ({ departmentId }: MainArguments<'listDepartmentProjects'>) =>
      http.get<DepartmentProjectView[]>(
        `/api/departments/${encodeURIComponent(departmentId)}/projects`,
      ),

    createDepartmentProject: async ({
      departmentId,
      ...body
    }: MainArguments<'createDepartmentProject'>) =>
      http.post<{ project_id: string; name: string; write_policy: string }>(
        `/api/departments/${encodeURIComponent(departmentId)}/projects`,
        body,
      ),

    updateDepartmentProject: async ({
      projectId,
      ...body
    }: MainArguments<'updateDepartmentProject'>) =>
      http.patch<{ project_id: string; name: string; write_policy: string }>(
        `/api/projects/${encodeURIComponent(projectId)}`,
        body,
      ),

    upsertProjectMember: async ({
      projectId,
      ...body
    }: MainArguments<'upsertProjectMember'>) =>
      http.put<ProjectMemberView>(
        `/api/projects/${encodeURIComponent(projectId)}/members`,
        body,
      ),

    removeProjectMember: async ({ projectId, memberId }: MainArguments<'removeProjectMember'>) => {
      await http.delete<unknown>(
        `/api/projects/${encodeURIComponent(projectId)}/members/${encodeURIComponent(memberId)}`,
      );
      return { deleted: true };
    },

    getBotWorkspaceConfig: async ({ agentId }: MainArguments<'getBotWorkspaceConfig'>) =>
      http.get<BotWorkspaceConfig>(`/api/agents/${encodeURIComponent(agentId)}/workspace-config`),

    updateBotWorkspaceConfig: async ({
      agentId,
      ...body
    }: MainArguments<'updateBotWorkspaceConfig'>) =>
      http.put<BotWorkspaceConfig>(
        `/api/agents/${encodeURIComponent(agentId)}/workspace-config`,
        body,
      ),

    diagnoseWorkspace: async ({ agentId, sessionId, ...body }: MainArguments<'diagnoseWorkspace'>) => {
      if (sessionId) {
        return http.post<WorkspaceDiagnosticReport>(
          `/api/sessions/${encodeURIComponent(sessionId)}/workspace/diagnose`,
          body,
        );
      }
      if (agentId) {
        return http.post<WorkspaceDiagnosticReport>(
          `/api/agents/${encodeURIComponent(agentId)}/workspace/diagnose`,
          body,
        );
      }
      return http.post<WorkspaceDiagnosticReport>('/api/workspaces/diagnose', body);
    },

    getSessionProjectChanges: async ({ sessionId }: MainArguments<'getSessionProjectChanges'>) =>
      http.get<ProjectChangeSetPreview>(
        `/api/sessions/${encodeURIComponent(sessionId)}/project-changes`,
      ),

    publishSessionProjectChanges: async ({
      sessionId,
      ...body
    }: MainArguments<'publishSessionProjectChanges'>) =>
      http.post<ProjectPublishResult>(
        `/api/sessions/${encodeURIComponent(sessionId)}/project-changes/publish`,
        body,
      ),

    getLegacyWorkspaceMigrationPreview: async ({
      agentId,
    }: MainArguments<'getLegacyWorkspaceMigrationPreview'>) =>
      http.get<LegacyWorkspaceMigrationPreview>(
        `/api/agents/${encodeURIComponent(agentId)}/workspace/migration-preview`,
      ),

    migrateLegacyWorkspace: async ({
      agentId,
      ...body
    }: MainArguments<'migrateLegacyWorkspace'>) =>
      http.post<LegacyWorkspaceMigrationResult>(
        `/api/agents/${encodeURIComponent(agentId)}/workspace/migrate`,
        body,
      ),

    createGitRemoteApproval: async ({ sessionId, ...body }: MainArguments<'createGitRemoteApproval'>) =>
      http.post<GitRemoteApprovalView>(
        `/api/sessions/${encodeURIComponent(sessionId)}/git-remote-approvals`, body,
      ),

    desktopRules:async()=>http.get<Pick<DesktopOverview,'revision'|'rules'>>('/api/desktop/policy'),
    desktopReview:async({id,...body}:MainArguments<'desktopReview'>)=>http.post<{status:string}>(`/api/desktop/reviews/${encodeURIComponent(id)}`,body),
    desktopOverview:async()=>{
      const [hosts,policy,queue,reviews]=await Promise.all([
        http.get<Pick<DesktopOverview,'hosts'|'browser'|'desktop'>>('/api/desktop/hosts'),
        http.get<Pick<DesktopOverview,'revision'|'rules'>>('/api/desktop/policy'),
        http.get<DesktopOverview['queue']>('/api/desktop/queue'),
        http.get<DesktopOverview['reviews']>('/api/desktop/reviews')]);
      return {...hosts,...policy,queue,reviews};
    },
    desktopEvents:async({sessionId}:MainArguments<'desktopEvents'>)=>http.get<DesktopEvent[]>(`/api/sessions/${encodeURIComponent(sessionId)}/desktop-events`),
    desktopCommand:async({target,id,...body}:MainArguments<'desktopCommand'>)=>http.post<{ok:boolean}>(target==='hosts'?`/api/desktop/hosts/${encodeURIComponent(id)}/commands`:`/api/runs/${encodeURIComponent(id)}/desktop-commands`,body),
    desktopPublish:async(body:MainArguments<'desktopPublish'>)=>http.post<{revision:number}>('/api/desktop/policy',body),
    desktopPreview:async(body:MainArguments<'desktopPreview'>)=>http.post<{verdict:string;matched_rule_ids:string[]}>('/api/desktop/preview',body),
    listGitRemoteApprovals: async ({ sessionId }: MainArguments<'listGitRemoteApprovals'>) =>
      http.get<GitRemoteApprovalView[]>(
        `/api/sessions/${encodeURIComponent(sessionId)}/git-remote-approvals`,
      ),

    decideGitRemoteApproval: async ({
      sessionId,
      approvalId,
      ...body
    }: MainArguments<'decideGitRemoteApproval'>) =>
      http.post<GitRemoteApprovalView>(
        `/api/sessions/${encodeURIComponent(sessionId)}/git-remote-approvals/${encodeURIComponent(approvalId)}/decision`,
        body,
      ),

    listBotConversations: async ({ session_id,
      departmentId,
      agentId,
    }: MainArguments<'listBotConversations'>) => {
      const qs = new URLSearchParams();
      if (session_id) qs.set('session_id', session_id);
      if (departmentId) qs.set('department_id', departmentId);
      if (agentId) qs.set('agent_id', agentId);
      const q = qs.toString();
      return http.get<BotConversationView[]>(`/api/bot-conversations${q ? `?${q}` : ''}`);
    },

    getBotConversation: async ({ session_id, conversationId }: MainArguments<'getBotConversation'>) =>
      http.get<BotConversationDetailView>(
        `/api/bot-conversations/${encodeURIComponent(conversationId)}${sessionQuery(session_id)}`,
      ),

    closeBotConversation: async ({ session_id, conversationId }: MainArguments<'closeBotConversation'>) =>
      http.post<{ conversation_id: string; status: string }>(
        `/api/bot-conversations/${encodeURIComponent(conversationId)}/close${sessionQuery(session_id)}`,
        {},
      ),

    escalateBotConversation: async ({ session_id,
      conversationId,
    }: MainArguments<'escalateBotConversation'>) =>
      http.post<{ conversation_id: string; status: string }>(
        `/api/bot-conversations/${encodeURIComponent(conversationId)}/escalate${sessionQuery(session_id)}`,
        {},
      ),

    retryBotDelivery: async ({ session_id, deliveryId }: MainArguments<'retryBotDelivery'>) =>
      http.post<{ delivery_id: string; status: string }>(
        `/api/bot-deliveries/${encodeURIComponent(deliveryId)}/retry${sessionQuery(session_id)}`,
        {},
      ),

    listCollabPolicies: async ({ departmentId }: MainArguments<'listCollabPolicies'>) => {
      const features = await http.get<{ protocol_features?: string[] }>('/api/capabilities');
      const { body, headers } = await http.requestWithHeaders<BotCollabPolicyView[]>(
        `/api/departments/${encodeURIComponent(departmentId)}/collab-policies`,
        { method: 'GET' },
      );
      return {
        policies: body,
        etag: features.protocol_features?.includes('collab_policy_revision_v1') ? headers.get('etag') : null,
        mode: headers.get('x-ea-budget-mode'),
      };
    },

    updateCollabPolicies: async ({ departmentId, policies, etag }: MainArguments<'updateCollabPolicies'>) => {
      const { body, headers } = await http.requestWithHeaders<BotCollabPolicyView[]>(
        `/api/departments/${encodeURIComponent(departmentId)}/collab-policies`,
        { method: 'PUT', body: JSON.stringify({ policies }), headers: { 'If-Match': etag } },
      );
      return { policies: body, etag: headers.get('etag'), mode: headers.get('x-ea-budget-mode') };
    },

    publishSharedArtifact: async (body: MainArguments<'publishSharedArtifact'>) =>
      http.post<SharedArtifactRef>('/api/shared-artifacts/publish', body),

    listSharedArtifacts: async ({ session_id,
      prefix,
      conversationId,
      taskId,
    }: MainArguments<'listSharedArtifacts'>) => {
      const qs = new URLSearchParams();
      if (session_id) qs.set('session_id', session_id);
      if (prefix) qs.set('prefix', prefix);
      if (conversationId) qs.set('conversation_id', conversationId);
      if (taskId) qs.set('task_id', taskId);
      const q = qs.toString();
      return http.get<SharedEntryView[]>(`/api/shared-artifacts${q ? `?${q}` : ''}`);
    },

    readSharedArtifactVersion: async ({ session_id,
      entryId,
      version,
      conversationId,
    }: MainArguments<'readSharedArtifactVersion'>) => {
      const query = new URLSearchParams();
      if (session_id) query.set('session_id', session_id);
      if (conversationId) query.set('conversation_id', conversationId);
      const qs = query.size ? `?${query}` : '';
      return http.get<SharedReadResponse>(
        `/api/shared-artifacts/${encodeURIComponent(entryId)}/versions/${encodeURIComponent(String(version))}${qs}`,
      );
    },

    revokeSharedArtifact: async ({
      entryId,
      ...body
    }: MainArguments<'revokeSharedArtifact'>) =>
      http.post<{ entry_id: string; version?: number | null; revoked: boolean }>(
        `/api/shared-artifacts/${encodeURIComponent(entryId)}/revoke`,
        body,
      ),

    listDepartmentWorkflows: async ({
      departmentId,
    }: MainArguments<'listDepartmentWorkflows'>) =>
      http.get<WorkflowDefinitionRecord[]>(
        `/api/departments/${encodeURIComponent(departmentId)}/workflows`,
      ),

    registerDepartmentWorkflow: async ({
      departmentId,
      ...body
    }: MainArguments<'registerDepartmentWorkflow'>) =>
      http.post<WorkflowDefinitionRecord>(
        `/api/departments/${encodeURIComponent(departmentId)}/workflows`,
        body,
      ),

    listDepartmentWorkflowRuns: async ({
      departmentId,
    }: MainArguments<'listDepartmentWorkflowRuns'>) =>
      http.get<WorkflowRunRecord[]>(
        `/api/departments/${encodeURIComponent(departmentId)}/workflow-runs`,
      ),

    startDepartmentWorkflowRun: async ({
      departmentId,
      definitionId,
      ...body
    }: MainArguments<'startDepartmentWorkflowRun'>) =>
      http.post<WorkflowRunRecord>(
        `/api/departments/${encodeURIComponent(departmentId)}/workflows/${encodeURIComponent(definitionId)}/runs`,
        body,
      ),

    getWorkflowRun: async ({ runId }: MainArguments<'getWorkflowRun'>) =>
      http.get<WorkflowRunRecord>(`/api/workflow-runs/${encodeURIComponent(runId)}`),

    cancelWorkflowRun: async ({ runId }: MainArguments<'cancelWorkflowRun'>) => {
      await http.post<unknown>(`/api/workflow-runs/${encodeURIComponent(runId)}/cancel`, {});
      return { cancelled: true };
    },

    resumeWorkflowRun: async ({ runId }: MainArguments<'resumeWorkflowRun'>) =>
      http.post<WorkflowRunRecord>(`/api/workflow-runs/${encodeURIComponent(runId)}/resume`, {}),

    listDepartmentMaintenanceItems: async ({
      departmentId,
    }: MainArguments<'listDepartmentMaintenanceItems'>) =>
      http.get<MaintenanceItemRecord[]>(
        `/api/departments/${encodeURIComponent(departmentId)}/maintenance-items`,
      ),

    bindRoutineWorkflow: async ({
      routineId,
      ...body
    }: MainArguments<'bindRoutineWorkflow'>) =>
      http.post<RoutineBindingRecord>(
        `/api/routines/${encodeURIComponent(routineId)}/bind-workflow`,
        body,
      ),

    dispatchDepartmentPreview: async ({
      departmentId,
      prompt,
    }: MainArguments<'dispatchDepartmentPreview'>) =>
      http.post<DepartmentDispatchPreview>(
        `/api/departments/${encodeURIComponent(departmentId)}/dispatch`,
        { prompt },
      ),

    searchSessionKnowledge: async ({
      sessionId,
      q,
    }: MainArguments<'searchSessionKnowledge'>) => {
      const qs = q?.trim() ? `?q=${encodeURIComponent(q.trim())}` : '';
      return http.get<KnowledgeEntryView[]>(
        `/api/sessions/${encodeURIComponent(sessionId)}/knowledge${qs}`,
      );
    },

    proposeSessionKnowledge: async ({
      sessionId,
      ...body
    }: MainArguments<'proposeSessionKnowledge'>) =>
      http.post<KnowledgeProposalReceipt>(
        `/api/sessions/${encodeURIComponent(sessionId)}/knowledge`,
        body,
      ),

    listSessionKnowledgeReviews: async ({
      sessionId,
    }: MainArguments<'listSessionKnowledgeReviews'>) =>
      http.get<KnowledgeEntryView[]>(
        `/api/sessions/${encodeURIComponent(sessionId)}/knowledge/reviews`,
      ),

    decideSessionKnowledge: async ({
      sessionId,
      entryId,
      action,
      digest,
    }: MainArguments<'decideSessionKnowledge'>) => {
      await http.put<unknown>(
        `/api/sessions/${encodeURIComponent(sessionId)}/knowledge/${encodeURIComponent(entryId)}`,
        { action, digest },
      );
      return { ok: true };
    },

    getRdPipelineStatus: async ({
      departmentId,
      sessionId,
    }: MainArguments<'getRdPipelineStatus'>) => {
      const qs = new URLSearchParams();
      if (departmentId?.trim()) qs.set('department_id', departmentId.trim());
      if (sessionId?.trim()) qs.set('session_id', sessionId.trim());
      const suffix = qs.size > 0 ? `?${qs.toString()}` : '';
      return readPipelineResult(
        http.get<RdDepartmentStatusView>(`/api/rd-pipeline/status${suffix}`),
        'unavailable',
      );
    },

    bootstrapRdPipeline: async ({
      departmentId,
    }: MainArguments<'bootstrapRdPipeline'>) =>
      readPipelineResult(
        http.post<RdDepartmentStatusView>('/api/rd-pipeline/bootstrap', {
          department_id: departmentId,
        }),
        'initialization_failed',
      ),

    publishSessionRdSpec: async ({
      sessionId,
      ...body
    }: MainArguments<'publishSessionRdSpec'>) =>
      http.post<PinnedSharedSpecView>(
        `/api/sessions/${encodeURIComponent(sessionId)}/rd-specs/publish`,
        body,
      ),

    configureRdWebhook: async ({
      departmentId,
      ...body
    }: MainArguments<'configureRdWebhook'>) =>
      http.put<RdWebhookConfigReceipt>(
        `/api/departments/${encodeURIComponent(departmentId)}/rd-pipeline/webhook-config`,
        body,
      ),

    startRdPipelineRun: async ({
      departmentId,
      ...body
    }: MainArguments<'startRdPipelineRun'>) =>
      http.post<RdPipelineRunView>(
        `/api/departments/${encodeURIComponent(departmentId)}/rd-pipeline/runs`,
        body,
      ),
  };
}
