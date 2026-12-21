/**
 * Renderer-side Coordinator WireFrame v3 client (`hello` -> `ready`, `r-<seq>` requests,
 * AbortSignal -> `cancel` frames, and typed event subscriptions).
 * Modeled on `src/renderer/source-transport/session.ts`.
 */
import { translate } from '../../shared/i18n/index.js';
import { getActiveLocale } from '../i18n/index.js';
import type { BridgedMessagePort } from '../../preload/port-adapter.js';
import {
  COORDINATOR_PROTOCOL_VERSION,
  parseWireFrame,
} from '../../shared/coordinator-wire/frames.js';
import type { WireFailure, WireFrame, WireOutcome } from '../../shared/coordinator-wire/frames.js';
import type {
  AgentMode,
  AgentProfile,
  AttachmentPreviewPayload,
  OfficePreview,
  OfficeSlideImage,
  OfficeTemplate,
  OfficeTemplateUpload,
  AttachmentRef,
  CheckpointRecord,
  ContinuousSubmitReceipt,
  DecisionKind,
  DeliveryMode,
  Event,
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
  WorktreeApplyOutcome,
  WorktreeDiffPayload,
} from '../../shared/ea-types.js';

export type TransportState = 'connected' | 'down';

export class CoordinatorCallError extends Error {
  readonly method: string;
  readonly code: string;
  readonly httpStatus?: number;

  constructor(method: string, failure: WireFailure) {
    super(failure.message);
    this.name = 'CoordinatorCallError';
    this.method = method;
    this.code = failure.code;
    this.httpStatus = failure.httpStatus;
  }
}

export interface CallOptions {
  demand?: 'person' | 'background';
  signal?: AbortSignal;
}

export interface SourceEventListeners {
  'coordinator-transport-state'?: (payload: { state: TransportState }) => void;
  'transcript-event'?: (payload: { sessionId: string; event: Event }) => void;
}

export interface CoordinatorPortClient {
  call<Result>(
    method: string,
    args?: Record<string, unknown>,
    options?: CallOptions,
  ): Promise<Result>;
  subscribe(listeners: SourceEventListeners): () => void;
  ready(): Promise<void>;
  dispose(): void;
}

export interface CoordinatorSource {
  readonly port: CoordinatorPortClient;
  getServerAgentRoster(options?: CallOptions): Promise<{
    agents: AgentProfile[];
    sessions: SessionMeta[];
  }>;
  listAgentSessions(agentId?: string, options?: CallOptions): Promise<SessionMeta[]>;
  listServerWorkspaces(options?: CallOptions): Promise<ServerWorkspaceEntry[]>;
  createAgentSession(
    args: {
      agentId?: string | null;
      cwd?: string;
      title?: string | null;
      mode?: AgentMode;
      security?: SecurityPreset;
      provider?: ProviderConfig;
      useWorktree?: boolean;
      projectId?: string;
    },
    options?: CallOptions,
  ): Promise<SessionMeta>;
  renameSession(sessionId: string, title: string, options?: CallOptions): Promise<SessionMeta>;
  deleteSession(sessionId: string, options?: CallOptions): Promise<{ deleted: boolean }>;
  openAgentTail(sessionId: string, afterSeq?: number, options?: CallOptions): Promise<unknown>;
  closeAgentTail(sessionId: string, options?: CallOptions): Promise<unknown>;
  sendPrompt(
    sessionId: string,
    prompt: string,
    options?: CallOptions & {
      mentionedAgentIds?: string[];
      author?: MessageAuthor;
      attachments?: AttachmentRef[];
      pendingAttachments?: PendingAttachmentSpec[];
      clientMessageId?: string;
      clientStreamId?: string;
      clientSeq?: number;
      replyToSeq?: number;
      deliveryMode?: DeliveryMode;
      inReplyToMessageId?: string | null;
    },
  ): Promise<ContinuousSubmitReceipt>;
  markInputAttachmentReady?(
    args: {
      sessionId: string;
      clientMessageId: string;
      attachmentId: string;
      state: InputAttachmentState;
      attachment?: AttachmentRef;
      error?: string;
    },
    options?: CallOptions,
  ): Promise<{ ok: boolean; state: InputAttachmentState }>;
  getSessionInputStatus?(
    sessionId: string,
    clientMessageId: string,
    options?: CallOptions,
  ): Promise<ContinuousSubmitReceipt>;
  sendSideQuestion?(
    sessionId: string,
    question: string,
    options?: CallOptions & {
      author?: MessageAuthor;
      attachments?: AttachmentRef[];
    },
  ): Promise<unknown>;
  uploadSessionAttachment(
    args: { sessionId: string; filename: string; mimeType?: string; dataBase64: string },
    options?: CallOptions,
  ): Promise<AttachmentRef>;
  listSessionAttachments(sessionId: string, options?: CallOptions): Promise<AttachmentRef[]>;
  getOfficePreview(sessionId: string, attachmentId: string, page?: number): Promise<OfficePreview | OfficeSlideImage>;
  listOfficeTemplates(): Promise<OfficeTemplate[]>;
  uploadOfficeTemplate(args: OfficeTemplateUpload): Promise<OfficeTemplate>;
  deleteOfficeTemplate(id: string): Promise<{ deleted: boolean }>;
  getAttachmentPreview(
    sessionId: string,
    attachmentId: string,
    options?: CallOptions,
  ): Promise<AttachmentPreviewPayload>;
  deleteSessionAttachment(
    sessionId: string,
    attachmentId: string,
    options?: CallOptions,
  ): Promise<{ deleted: boolean }>;
  steerAgentRun(
    sessionId: string,
    message: string,
    options?: CallOptions & { attachments?: AttachmentRef[] },
  ): Promise<unknown>;
  interruptAgentRun(sessionId: string, options?: CallOptions): Promise<unknown>;
  configureSession(
    args: {
      sessionId: string;
      mode?: AgentMode | null;
      security?: SecurityPreset | null;
      provider?: ProviderConfig | null;
    },
    options?: CallOptions,
  ): Promise<unknown>;
  rollBackConversation(
    sessionId: string,
    checkpointId: string,
    options?: CallOptions,
  ): Promise<unknown>;
  compactConversation(sessionId: string, options?: CallOptions): Promise<unknown>;
  resolveLocalToolPermission(
    sessionId: string,
    approvalId: string,
    decision: DecisionKind,
    options?: CallOptions,
  ): Promise<unknown>;
  answerUserQuestion(
    sessionId: string,
    requestId: string,
    response: import('../../shared/ea-types.js').UserQuestionResponse,
    options?: CallOptions,
  ): Promise<unknown>;
  getSessionCheckpoints(sessionId: string, options?: CallOptions): Promise<CheckpointRecord[]>;
  getSessionWorktreeDiff(sessionId: string, options?: CallOptions): Promise<WorktreeDiffPayload>;
  getRepoActiveClaims(
    repoCwd: string,
    excludeSessionId?: string,
    options?: CallOptions,
  ): Promise<PeerTaskSummary[]>;
  applySessionWorktree(
    sessionId: string,
    dryRun?: boolean,
    options?: CallOptions,
  ): Promise<WorktreeApplyOutcome>;
  getAgentAutomations(agentId?: string, options?: CallOptions): Promise<RoutineRecord[]>;
  createAgentAutomation(
    args: {
      name: string;
      cwd: string;
      prompt: string;
      mode?: AgentMode;
      trigger: RoutineTrigger;
      enabled?: boolean;
      agentId?: string;
    },
    options?: CallOptions,
  ): Promise<RoutineRecord>;
  setAgentAutomationEnabled(
    routineId: string,
    enabled: boolean,
    options?: CallOptions,
  ): Promise<RoutineRecord>;
  deleteAgentAutomation(routineId: string, options?: CallOptions): Promise<{ deleted: boolean }>;
  runAgentAutomationNow(
    routineId: string,
    options?: CallOptions,
  ): Promise<{ routine_id: string; session_id: string }>;
  skillsCatalog(workspaceCwd?: string, options?: CallOptions): Promise<SkillRecord[]>;
  saveSkill(
    args: { name: string; description: string; instructions: string },
    options?: CallOptions,
  ): Promise<SkillRecord>;
}

interface PendingRequest {
  method: string;
  resolve(value: unknown): void;
  reject(error: unknown): void;
  detachAbort(): void;
}

export function createPortSession(port: BridgedMessagePort): CoordinatorPortClient {
  let phase: 'awaiting-ready' | 'serving' | 'settled' = 'awaiting-ready';
  let seq = 0;
  const pending = new Map<string, PendingRequest>();
  const listenersSet = new Set<SourceEventListeners>();

  let resolveReady!: () => void;
  let rejectReady!: (err: Error) => void;
  const readyPromise = new Promise<void>((res, rej) => {
    resolveReady = res;
    rejectReady = rej;
  });
  readyPromise.catch(() => {});

  const post = (frame: WireFrame) => {
    port.postMessage(frame);
  };

  const settle = (reason: string) => {
    if (phase === 'settled') return;
    phase = 'settled';
    rejectReady(new Error(reason));
    for (const req of pending.values()) {
      req.detachAbort();
      req.reject(
        new CoordinatorCallError(req.method, { code: 'coordinator/settled', message: reason }),
      );
    }
    pending.clear();
    try {
      port.close();
    } catch {
      // Ignore
    }
    for (const listeners of [...listenersSet]) {
      listeners['coordinator-transport-state']?.({ state: 'down' });
    }
  };

  const handleReply = (requestId: string, outcome: WireOutcome) => {
    const req = pending.get(requestId);
    if (!req) return;
    pending.delete(requestId);
    req.detachAbort();
    if (outcome.status === 'ok') {
      req.resolve(outcome.value);
    } else {
      req.reject(new CoordinatorCallError(req.method, outcome.failure));
    }
  };

  const handleEvent = (family: string, payload: unknown) => {
    for (const listeners of [...listenersSet]) {
      if (family === 'coordinator-transport-state') {
        listeners['coordinator-transport-state']?.(payload as { state: TransportState });
      } else if (family === 'transcript-event') {
        listeners['transcript-event']?.(payload as { sessionId: string; event: Event });
      }
    }
  };

  port.addEventListener('message', (msgEvent) => {
    const parsed = parseWireFrame(msgEvent.data);
    if (!parsed.accepted) {
      post({
        kind: 'lifecycle',
        phase: 'shutdown',
        reason: 'protocol-error',
        detail: parsed.rejection.detail,
      });
      settle(
        translate(getActiveLocale(), 'app.errors.protocolBreach', {
          detail: parsed.rejection.detail,
        }),
      );
      return;
    }
    const frame = parsed.frame;
    if (frame.kind === 'lifecycle') {
      if (frame.phase === 'ready') {
        if (frame.protocolVersion !== COORDINATOR_PROTOCOL_VERSION) {
          settle(
            translate(getActiveLocale(), 'app.errors.unsupportedProtocol', {
              version: frame.protocolVersion,
            }),
          );
          return;
        }
        phase = 'serving';
        resolveReady();
      } else if (frame.phase === 'shutdown') {
        settle(frame.detail ?? frame.reason);
      }
      return;
    }
    if (frame.kind === 'reply') {
      handleReply(frame.requestId, frame.outcome);
      return;
    }
    if (frame.kind === 'event') {
      handleEvent(frame.family, frame.payload);
    }
  });

  port.addEventListener('close', () => {
    settle(translate(getActiveLocale(), 'app.errors.coordinatorPortClosed'));
  });

  port.start();
  post({ kind: 'lifecycle', phase: 'hello', protocolVersion: COORDINATOR_PROTOCOL_VERSION });

  return {
    ready: () => readyPromise,
    call<Result>(
      method: string,
      args: Record<string, unknown> = {},
      options?: CallOptions,
    ): Promise<Result> {
      if (options?.signal?.aborted) {
        return Promise.reject(
          new CoordinatorCallError(method, {
            code: 'coordinator/cancelled',
            message: translate(getActiveLocale(), 'app.errors.requestAborted'),
          }),
        );
      }
      if (phase === 'settled') {
        return Promise.reject(
          new CoordinatorCallError(method, {
            code: 'coordinator/settled',
            message: translate(getActiveLocale(), 'app.errors.coordinatorPortClosed'),
          }),
        );
      }
      const requestId = `r-${++seq}`;
      return new Promise<Result>((resolve, reject) => {
        const signal = options?.signal;
        const onAbort = () => {
          if (phase !== 'settled' && pending.has(requestId)) {
            post({ kind: 'cancel', requestId });
          }
        };
        signal?.addEventListener('abort', onAbort, { once: true });
        pending.set(requestId, {
          method,
          resolve: (val) => resolve(val as Result),
          reject,
          detachAbort: () => signal?.removeEventListener('abort', onAbort),
        });
        post({
          kind: 'request',
          requestId,
          method,
          args,
          ...(options?.demand ? { demand: options.demand } : {}),
        });
      });
    },
    subscribe(listeners) {
      listenersSet.add(listeners);
      return () => {
        listenersSet.delete(listeners);
      };
    },
    dispose() {
      if (phase !== 'settled') {
        post({ kind: 'lifecycle', phase: 'shutdown', reason: 'requested', detail: null });
      }
      settle('disposed');
    },
  };
}

export function createCoordinatorSource(port: CoordinatorPortClient): CoordinatorSource {
  return {
    port,
    getServerAgentRoster: (opt) => port.call('getServerAgentRoster', {}, opt),
    listAgentSessions: (agentId, opt) =>
      port.call('listAgentSessions', agentId ? { agentId } : {}, opt),
    listServerWorkspaces: (opt) => port.call('listServerWorkspaces', {}, opt),
    createAgentSession: (args, opt) => port.call('createAgentSession', args, opt),
    renameSession: (sessionId, title, opt) => port.call('renameSession', { sessionId, title }, opt),
    deleteSession: (sessionId, opt) => port.call('deleteSession', { sessionId }, opt),
    openAgentTail: (sessionId, afterSeq = 0, opt) =>
      port.call('openAgentTail', { sessionId, afterSeq }, opt),
    closeAgentTail: (sessionId, opt) => port.call('closeAgentTail', { sessionId }, opt),
    sendPrompt: (sessionId, prompt, opt) =>
      port.call(
        'sendPrompt',
        {
          sessionId,
          prompt,
          ...(opt?.clientMessageId ? { clientMessageId: opt.clientMessageId } : {}),
          ...(opt?.clientStreamId ? { clientStreamId: opt.clientStreamId } : {}),
          ...(typeof opt?.clientSeq === 'number' ? { clientSeq: opt.clientSeq } : {}),
          ...(opt?.pendingAttachments && opt.pendingAttachments.length > 0
            ? { pendingAttachments: opt.pendingAttachments }
            : {}),
          ...(opt?.mentionedAgentIds && opt.mentionedAgentIds.length > 0
            ? { mentionedAgentIds: opt.mentionedAgentIds }
            : {}),
          ...(opt?.author ? { author: opt.author } : {}),
          ...(opt?.attachments && opt.attachments.length > 0
            ? { attachments: opt.attachments }
            : {}),
          ...(typeof opt?.replyToSeq === 'number' ? { replyToSeq: opt.replyToSeq } : {}),
          ...(opt?.deliveryMode ? { deliveryMode: opt.deliveryMode } : {}),
          ...(opt?.inReplyToMessageId ? { inReplyToMessageId: opt.inReplyToMessageId } : {}),
        },
        opt,
      ) as Promise<ContinuousSubmitReceipt>,
    markInputAttachmentReady: (args, opt) =>
      port.call('markInputAttachmentReady', args, opt),
    getSessionInputStatus: (sessionId, clientMessageId, opt) =>
      port.call('getSessionInputStatus', { sessionId, clientMessageId }, opt),
    sendSideQuestion: (sessionId, question, opt) =>
      port.call(
        'sendSideQuestion',
        {
          sessionId,
          question,
          ...(opt?.author ? { author: opt.author } : {}),
          ...(opt?.attachments && opt.attachments.length > 0
            ? { attachments: opt.attachments }
            : {}),
        },
        opt,
      ),
    uploadSessionAttachment: (args, opt) => port.call('uploadSessionAttachment', args, opt),
    listSessionAttachments: (sessionId, opt) =>
      port.call('listSessionAttachments', { sessionId }, opt),
    getOfficePreview: (sessionId, attachmentId, page) =>
      port.call('getOfficePreview', { sessionId, attachmentId, page }),
    listOfficeTemplates: () => port.call('listOfficeTemplates', {}),
    uploadOfficeTemplate: (args) => port.call('uploadOfficeTemplate', { ...args }),
    deleteOfficeTemplate: (id) => port.call('deleteOfficeTemplate', { id }),
    getAttachmentPreview: (sessionId, attachmentId, opt) =>
      port.call('getAttachmentPreview', { sessionId, attachmentId }, opt),
    deleteSessionAttachment: (sessionId, attachmentId, opt) =>
      port.call('deleteSessionAttachment', { sessionId, attachmentId }, opt),
    steerAgentRun: (sessionId, message, opt) =>
      port.call(
        'steerAgentRun',
        {
          sessionId,
          message,
          ...(opt?.attachments && opt.attachments.length > 0
            ? { attachments: opt.attachments }
            : {}),
        },
        opt,
      ),
    interruptAgentRun: (sessionId, opt) => port.call('interruptAgentRun', { sessionId }, opt),
    configureSession: (args, opt) => port.call('configureSession', args, opt),
    rollBackConversation: (sessionId, checkpointId, opt) =>
      port.call('rollBackConversation', { sessionId, checkpointId }, opt),
    compactConversation: (sessionId, opt) => port.call('compactConversation', { sessionId }, opt),
    resolveLocalToolPermission: (sessionId, approvalId, decision, opt) =>
      port.call('resolveLocalToolPermission', { sessionId, approvalId, decision }, opt),
    answerUserQuestion: (sessionId, requestId, response, opt) =>
      port.call('answerUserQuestion', { sessionId, requestId, response }, opt),
    getSessionCheckpoints: (sessionId, opt) =>
      port.call('getSessionCheckpoints', { sessionId }, opt),
    getSessionWorktreeDiff: (sessionId, opt) =>
      port.call('getSessionWorktreeDiff', { sessionId }, opt),
    getRepoActiveClaims: (repoCwd, excludeSessionId, opt) =>
      port.call(
        'getRepoActiveClaims',
        excludeSessionId ? { repoCwd, excludeSessionId } : { repoCwd },
        opt,
      ),
    applySessionWorktree: (sessionId, dryRun = false, opt) =>
      port.call('applySessionWorktree', { sessionId, dryRun }, opt),
    getAgentAutomations: (agentId, opt) =>
      port.call('getAgentAutomations', agentId ? { agentId } : {}, opt),
    createAgentAutomation: (args, opt) => port.call('createAgentAutomation', args, opt),
    setAgentAutomationEnabled: (routineId, enabled, opt) =>
      port.call('setAgentAutomationEnabled', { routineId, enabled }, opt),
    deleteAgentAutomation: (routineId, opt) =>
      port.call('deleteAgentAutomation', { routineId }, opt),
    runAgentAutomationNow: (routineId, opt) =>
      port.call('runAgentAutomationNow', { routineId }, opt),
    skillsCatalog: (workspaceCwd, opt) =>
      port.call('skillsCatalog', workspaceCwd ? { workspaceCwd } : {}, opt),
    saveSkill: (args, opt) => port.call('saveSkill', args, opt),
  };
}
