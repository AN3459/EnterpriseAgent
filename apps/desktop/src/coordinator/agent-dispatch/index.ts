/**
 * Coordinator Agent Dispatcher mapping source-transport RPC methods onto `ea-daemon` REST & WebSocket calls.
 */
import type {
  AgentMode,
  AgentProfile,
  AttachmentPreviewPayload,
  OfficePreview,
  OfficeSlideImage,
  OfficeTemplate,
  AttachmentRef,
  CheckpointRecord,
  ContinuousSubmitReceipt,
  DecisionKind,
  DeliveryMode,
  InputAttachmentState,
  MessageAuthor,
  PeerTaskSummary,
  PendingAttachmentSpec,
  ProviderConfig,
  RoutineRecord,
  RoutineTrigger,
  SecurityPreset,
  ServerWorkspaceEntry,
  SessionMeta,
  SkillRecord,
  UserQuestionResponse,
  WorktreeApplyOutcome,
  WorktreeDiffPayload,
} from '../../shared/ea-types.js';
import type { CoordinatorCommandHandler } from '../data-endpoint/index.js';
import type { GatewayHttpClient } from '../transport/gateway-http.js';
import type { GatewayWsManager } from '../transport/gateway-ws.js';

function reqStr(args: Record<string, unknown>, key: string): string {
  const val = args[key];
  if (typeof val !== 'string' || val.trim().length === 0) {
    throw new Error(`Missing or invalid string argument "${key}"`);
  }
  return val;
}

export function createCoordinatorHandlers(deps: {
  http: GatewayHttpClient;
  ws: GatewayWsManager;
  getPrincipalId(): string;
}): Record<string, CoordinatorCommandHandler> {
  const { http, ws } = deps;
  const defaultClientStreamId = `desktop_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 8)}`;
  let fallbackClientSeq = 0;

  return {
    getServerAgentRoster: async (_args, signal) => {
      const [agents, sessions] = await Promise.all([
        http.get<AgentProfile[]>('/api/agents', signal),
        http.get<SessionMeta[]>('/api/sessions', signal),
      ]);
      return { agents, sessions };
    },

    listAgents: async (_args, signal) => http.get<AgentProfile[]>('/api/agents', signal),

    listAgentSessions: async (args, signal) => {
      const agentId = typeof args.agentId === 'string' ? args.agentId : '';
      const q = agentId ? `?agent_id=${encodeURIComponent(agentId)}` : '';
      return http.get<SessionMeta[]>(`/api/sessions${q}`, signal);
    },

    listServerWorkspaces: async (_args, signal) =>
      http.get<ServerWorkspaceEntry[]>('/api/workspaces', signal),

    createAgentSession: async (args, signal) => {
      const cwd = typeof args.cwd === 'string' ? args.cwd : undefined;
      const agentId = typeof args.agentId === 'string' && args.agentId ? args.agentId : null;
      const body = {
        ...(cwd !== undefined ? { cwd } : {}),
        title: typeof args.title === 'string' ? args.title : null,
        mode: args.mode as AgentMode | undefined,
        security: args.security as SecurityPreset | undefined,
      provider: args.provider as ProviderConfig | undefined,
      use_worktree: typeof args.useWorktree === 'boolean' ? args.useWorktree : undefined,
      ...(typeof args.projectId === 'string' && args.projectId ? { project_id: args.projectId } : {}),
    };
      const meta = agentId
        ? await http.post<SessionMeta>(
            `/api/agents/${encodeURIComponent(agentId)}/sessions`,
            body,
            signal,
          )
        : await http.post<SessionMeta>('/api/sessions', body, signal);
      await ws.openSessionStream(meta.session_id, 0);
      return meta;
    },

    renameSession: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const title = reqStr(args, 'title');
      return http.patch<SessionMeta>(
        `/api/sessions/${encodeURIComponent(sessionId)}`,
        { title },
        signal,
      );
    },

    deleteSession: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      ws.closeSessionStream(sessionId);
      return http.delete<{ deleted: boolean }>(
        `/api/sessions/${encodeURIComponent(sessionId)}`,
        signal,
      );
    },

    openAgentTail: async (args) => {
      const sessionId = reqStr(args, 'sessionId');
      const afterSeq = typeof args.afterSeq === 'number' ? args.afterSeq : 0;
      await ws.openSessionStream(sessionId, afterSeq);
      return { subscribed: true, sessionId };
    },

    closeAgentTail: async (args) => {
      const sessionId = reqStr(args, 'sessionId');
      ws.closeSessionStream(sessionId);
      return { closed: true };
    },

    sendPrompt: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const prompt = typeof args.prompt === 'string' ? args.prompt : '';
      const attachments = Array.isArray(args.attachments)
        ? (args.attachments as AttachmentRef[])
        : [];
      const pendingAttachments = Array.isArray(args.pendingAttachments)
        ? (args.pendingAttachments as PendingAttachmentSpec[])
        : [];
      if (!prompt.trim() && attachments.length === 0 && pendingAttachments.length === 0) {
        throw new Error('Missing prompt and attachments for sendPrompt');
      }
      const mentionedAgentIds = Array.isArray(args.mentionedAgentIds)
        ? args.mentionedAgentIds.filter((v): v is string => typeof v === 'string' && v.length > 0)
        : undefined;
      const author =
        args.author && typeof args.author === 'object'
          ? (args.author as MessageAuthor)
          : undefined;
      const deliveryMode =
        typeof args.deliveryMode === 'string' && args.deliveryMode.length > 0
          ? (args.deliveryMode as DeliveryMode)
          : undefined;
      const clientMessageId =
        typeof args.clientMessageId === 'string' && args.clientMessageId.trim().length > 0
          ? args.clientMessageId.trim()
          : `sub_${Date.now()}_${Math.random().toString(36).slice(2, 10)}`;
      const isContinuous = !deliveryMode || deliveryMode === 'auto';
      const clientStreamId =
        typeof args.clientStreamId === 'string' && args.clientStreamId.trim().length > 0
          ? args.clientStreamId.trim()
          : isContinuous
            ? defaultClientStreamId
            : undefined;
      const clientSeq =
        typeof args.clientSeq === 'number' && Number.isFinite(args.clientSeq)
          ? args.clientSeq
          : isContinuous
            ? ++fallbackClientSeq
            : undefined;
      const submission = {
        id: clientMessageId,
        session_id: sessionId,
        op: {
          type: 'user_turn' as const,
          prompt,
          client_turn_id: clientMessageId,
          ...(clientStreamId ? { client_stream_id: clientStreamId } : {}),
          ...(clientSeq !== undefined ? { client_seq: clientSeq } : {}),
          ...(pendingAttachments.length > 0 ? { pending_attachments: pendingAttachments } : {}),
          ...(mentionedAgentIds && mentionedAgentIds.length > 0
            ? { mentioned_agent_ids: mentionedAgentIds }
            : {}),
          ...(author ? { author } : {}),
          ...(attachments.length > 0 ? { attachments } : {}),
          ...(typeof args.replyToSeq === 'number' && Number.isFinite(args.replyToSeq)
            ? { reply_to_seq: args.replyToSeq }
            : {}),
          ...(deliveryMode ? { delivery_mode: deliveryMode } : {}),
          ...(typeof args.inReplyToMessageId === 'string' && args.inReplyToMessageId.length > 0
            ? { in_reply_to_message_id: args.inReplyToMessageId }
            : {}),
        },
      };
      const receiptPromise =
        !deliveryMode || deliveryMode === 'auto'
          ? ws.waitForInputReceipt(sessionId, clientMessageId, 2500)
          : null;
      if (ws.sendSubmission(sessionId, submission)) {
        if (!receiptPromise) {
          return {
            accepted: true,
            client_turn_id: clientMessageId,
            session_id: sessionId,
          } satisfies ContinuousSubmitReceipt;
        }
        const ev = await receiptPromise;
        if (ev?.type === 'input_accepted') {
          return {
            accepted: true,
            client_turn_id: ev.client_turn_id,
            session_id: ev.session_id,
            server_seq: ev.server_seq,
            state: ev.state,
            run_id: ev.run_id ?? null,
            reason_code: ev.reason_code ?? null,
          } satisfies ContinuousSubmitReceipt;
        }
        if (ev?.type === 'input_rejected') {
          return {
            accepted: false,
            client_turn_id: ev.client_turn_id,
            session_id: ev.session_id,
            reason_code: ev.reason_code,
            error: ev.message,
          } satisfies ContinuousSubmitReceipt;
        }
      }
      return http.post<ContinuousSubmitReceipt>(
        `/api/sessions/${encodeURIComponent(sessionId)}/submit`,
        submission,
        signal,
      );
    },

    markInputAttachmentReady: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const clientMessageId = reqStr(args, 'clientMessageId');
      const attachmentId = reqStr(args, 'attachmentId');
      const state = reqStr(args, 'state') as InputAttachmentState;
      return http.post<{ ok: boolean; state: InputAttachmentState }>(
        `/api/sessions/${encodeURIComponent(sessionId)}/inputs/${encodeURIComponent(clientMessageId)}/attachments/${encodeURIComponent(attachmentId)}/ready`,
        {
          state,
          ...(args.attachment ? { attachment: args.attachment } : {}),
          ...(typeof args.error === 'string' ? { error: args.error } : {}),
        },
        signal,
      );
    },

    getSessionInputStatus: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const clientMessageId = reqStr(args, 'clientMessageId');
      return http.get<ContinuousSubmitReceipt>(
        `/api/sessions/${encodeURIComponent(sessionId)}/inputs/${encodeURIComponent(clientMessageId)}`,
        signal,
      );
    },

    uploadSessionAttachment: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const filename = reqStr(args, 'filename');
      const dataBase64 = reqStr(args, 'dataBase64');
      const mimeType = typeof args.mimeType === 'string' ? args.mimeType : undefined;
      return http.post<AttachmentRef>(
        `/api/sessions/${encodeURIComponent(sessionId)}/attachments`,
        {
          filename,
          ...(mimeType ? { mime_type: mimeType } : {}),
          data_base64: dataBase64,
        },
        signal,
      );
    },

    listSessionAttachments: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      return http.get<AttachmentRef[]>(
        `/api/sessions/${encodeURIComponent(sessionId)}/attachments`,
        signal,
      );
    },

    getAttachmentPreview: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const attachmentId = reqStr(args, 'attachmentId');
      return http.get<AttachmentPreviewPayload>(
        `/api/sessions/${encodeURIComponent(sessionId)}/attachments/${encodeURIComponent(attachmentId)}/preview`,
        signal,
      );
    },

    getOfficePreview: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const attachmentId = reqStr(args, 'attachmentId');
      const page = typeof args.page === 'number' ? `?page=${args.page}` : '';
      return http.get<OfficePreview | OfficeSlideImage>(
        `/api/sessions/${encodeURIComponent(sessionId)}/attachments/${encodeURIComponent(attachmentId)}/office-preview${page}`,
        signal,
      );
    },

    listOfficeTemplates: async (_args, signal) => http.get<OfficeTemplate[]>('/api/office/ppt-templates', signal),

    uploadOfficeTemplate: async (args, signal) => http.post<OfficeTemplate>('/api/office/ppt-templates', {
      name: reqStr(args, 'name'),
      description: typeof args.description === 'string' ? args.description : '',
      agent_id: typeof args.agent_id === 'string' ? args.agent_id : undefined,
      data_base64: reqStr(args, 'data_base64'),
    }, signal),

    deleteOfficeTemplate: async (args, signal) => http.delete<{ deleted: boolean }>(
      `/api/office/ppt-templates/${encodeURIComponent(reqStr(args, 'id'))}`,
      signal,
    ),

    deleteSessionAttachment: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const attachmentId = reqStr(args, 'attachmentId');
      return http.delete<{ deleted: boolean }>(
        `/api/sessions/${encodeURIComponent(sessionId)}/attachments/${encodeURIComponent(attachmentId)}`,
        signal,
      );
    },

    steerAgentRun: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const message = reqStr(args, 'message');
      const attachments = Array.isArray(args.attachments)
        ? (args.attachments as AttachmentRef[])
        : [];
      const submission = {
        id: `str_${Date.now()}`,
        session_id: sessionId,
        op: {
          type: 'steer' as const,
          message,
          ...(attachments.length > 0 ? { attachments } : {}),
        },
      };
      if (!ws.sendSubmission(sessionId, submission)) {
        await http.post(
          `/api/sessions/${encodeURIComponent(sessionId)}/submit`,
          submission,
          signal,
        );
      }
      return { accepted: true };
    },

    sendSideQuestion: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const question = reqStr(args, 'question');
      const attachments = Array.isArray(args.attachments)
        ? (args.attachments as AttachmentRef[])
        : [];
      const author =
        args.author && typeof args.author === 'object'
          ? (args.author as MessageAuthor)
          : undefined;
      const submissionId = `btw_${Date.now()}_${Math.random().toString(36).slice(2, 10)}`;
      const submission = {
        id: submissionId,
        session_id: sessionId,
        op: {
          type: 'side_question' as const,
          question,
          client_turn_id: submissionId,
          ...(attachments.length > 0 ? { attachments } : {}),
          ...(author ? { author } : {}),
        },
      };
      if (!ws.sendSubmission(sessionId, submission)) {
        await http.post(
          `/api/sessions/${encodeURIComponent(sessionId)}/submit`,
          submission,
          signal,
        );
      }
      return { accepted: true };
    },

    interruptAgentRun: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const submission = {
        id: `int_${Date.now()}`,
        session_id: sessionId,
        op: { type: 'interrupt' as const },
      };
      if (!ws.sendSubmission(sessionId, submission)) {
        await http.post(
          `/api/sessions/${encodeURIComponent(sessionId)}/submit`,
          submission,
          signal,
        );
      }
      return { interrupted: true };
    },

    configureSession: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const submission = {
        id: `cfg_${Date.now()}`,
        session_id: sessionId,
        op: {
          type: 'configure_session' as const,
          mode: (args.mode as AgentMode | null | undefined) ?? null,
          security: (args.security as SecurityPreset | null | undefined) ?? null,
          provider: (args.provider as ProviderConfig | null | undefined) ?? null,
        },
      };
      if (!ws.sendSubmission(sessionId, submission)) {
        await http.post(
          `/api/sessions/${encodeURIComponent(sessionId)}/submit`,
          submission,
          signal,
        );
      }
      return { configured: true };
    },

    rollBackConversation: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const checkpointId = reqStr(args, 'checkpointId');
      const submission = {
        id: `undo_${Date.now()}`,
        session_id: sessionId,
        op: { type: 'undo_to_checkpoint' as const, checkpoint_id: checkpointId },
      };
      if (!ws.sendSubmission(sessionId, submission)) {
        await http.post(
          `/api/sessions/${encodeURIComponent(sessionId)}/submit`,
          submission,
          signal,
        );
      }
      return { restored: true };
    },

    compactConversation: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const submission = {
        id: `cmp_${Date.now()}`,
        session_id: sessionId,
        op: { type: 'compact_now' as const },
      };
      if (!ws.sendSubmission(sessionId, submission)) {
        await http.post(
          `/api/sessions/${encodeURIComponent(sessionId)}/submit`,
          submission,
          signal,
        );
      }
      return { compacted: true };
    },

    resolveLocalToolPermission: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const approvalId = reqStr(args, 'approvalId');
      const decision = args.decision as DecisionKind;
      return http.post(
        `/api/sessions/${encodeURIComponent(sessionId)}/submit`,
        {
          id: `apr_${Date.now()}`,
          session_id: sessionId,
          op: { type: 'approval_decision', approval_id: approvalId, decision },
        },
        signal,
      );
    },

    answerUserQuestion: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const requestId = reqStr(args, 'requestId');
      const response = args.response as UserQuestionResponse;
      return http.post(
        `/api/sessions/${encodeURIComponent(sessionId)}/submit`,
        {
          id: `uq_${Date.now()}`,
          session_id: sessionId,
          op: { type: 'answer_user_question', request_id: requestId, response },
        },
        signal,
      );
    },

    getSessionCheckpoints: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      return http.get<CheckpointRecord[]>(
        `/api/sessions/${encodeURIComponent(sessionId)}/checkpoints`,
        signal,
      );
    },

    getSessionWorktreeDiff: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      return http.get<WorktreeDiffPayload>(
        `/api/sessions/${encodeURIComponent(sessionId)}/worktree-diff`,
        signal,
      );
    },

    getRepoActiveClaims: async (args, signal) => {
      const repoCwd = reqStr(args, 'repoCwd');
      const exclude =
        typeof args.excludeSessionId === 'string' && args.excludeSessionId.trim().length > 0
          ? `&exclude_session_id=${encodeURIComponent(args.excludeSessionId)}`
          : '';
      return http.get<PeerTaskSummary[]>(
        `/api/repos/active-claims?repo_cwd=${encodeURIComponent(repoCwd)}${exclude}`,
        signal,
      );
    },

    applySessionWorktree: async (args, signal) => {
      const sessionId = reqStr(args, 'sessionId');
      const dryRun = Boolean(args.dryRun);
      return http.post<WorktreeApplyOutcome>(
        `/api/sessions/${encodeURIComponent(sessionId)}/worktree-apply`,
        { dry_run: dryRun },
        signal,
      );
    },

    getAgentAutomations: async (args, signal) => {
      const agentId = typeof args.agentId === 'string' ? args.agentId : '';
      const q = agentId ? `?agent_id=${encodeURIComponent(agentId)}` : '';
      return http.get<RoutineRecord[]>(`/api/routines${q}`, signal);
    },

    createAgentAutomation: async (args, signal) =>
      http.post<RoutineRecord>(
        '/api/routines',
        {
          name: reqStr(args, 'name'),
          cwd: reqStr(args, 'cwd'),
          prompt: reqStr(args, 'prompt'),
          mode: (args.mode as AgentMode) ?? 'execute',
          trigger: args.trigger as RoutineTrigger,
          enabled: typeof args.enabled === 'boolean' ? args.enabled : true,
          agent_id: typeof args.agentId === 'string' ? args.agentId : null,
        },
        signal,
      ),

    setAgentAutomationEnabled: async (args, signal) => {
      const routineId = reqStr(args, 'routineId');
      const enabled = Boolean(args.enabled);
      return http.patch<RoutineRecord>(
        `/api/routines/${encodeURIComponent(routineId)}`,
        { enabled },
        signal,
      );
    },

    deleteAgentAutomation: async (args, signal) => {
      const routineId = reqStr(args, 'routineId');
      return http.delete<{ deleted: boolean }>(
        `/api/routines/${encodeURIComponent(routineId)}`,
        signal,
      );
    },

    runAgentAutomationNow: async (args, signal) => {
      const routineId = reqStr(args, 'routineId');
      const res = await http.post<{ routine_id: string; session_id: string }>(
        `/api/routines/${encodeURIComponent(routineId)}/run`,
        undefined,
        signal,
      );
      await ws.openSessionStream(res.session_id, 0);
      return res;
    },

    skillsCatalog: async (args, signal) => {
      const wsCwd = typeof args.workspaceCwd === 'string' ? args.workspaceCwd : '';
      const q = wsCwd ? `?workspace_cwd=${encodeURIComponent(wsCwd)}` : '';
      return http.get<SkillRecord[]>(`/api/skills${q}`, signal);
    },

    saveSkill: async (args, signal) =>
      http.post<SkillRecord>(
        '/api/skills',
        {
          name: reqStr(args, 'name'),
          description: typeof args.description === 'string' ? args.description : '',
          instructions: reqStr(args, 'instructions'),
        },
        signal,
      ),
  };
}
