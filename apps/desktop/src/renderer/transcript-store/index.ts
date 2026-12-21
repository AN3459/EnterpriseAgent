/**
 * Deterministic per-session transcript state & reducer (`seq` monotonic deduplication,
 * reasoning traces, tool call output streams, unified diffs, approval lifecycle & settled turn receipts).
 */
import type {
  AgentMode,
  ApprovalCategory,
  AttachmentRef,
  CheckpointRecord,
  DecisionKind,
  Event,
  GroupMemberActivity,
  InputAttachmentState,
  MessageAuthor,
  MemoryScope,
  PendingAttachmentSpec,
  ProactiveMessageMeta,
  RepoPeerActivityState,
  SessionInputState,
  TeamBotDuplicateTask,
  TurnUsage,
  UserQuestionItem,
  UserQuestionResponse,
} from '../../shared/ea-types.js';
import { translate } from '../../shared/i18n/index.js';
import { formatTeamBotDuplicateReply } from '../../shared/i18n/notification-copy.js';
import { formatConnectorApproval } from '../../shared/i18n/connector-approval.js';
import type { Locale, TranslateFn } from '../../shared/i18n/index.js';
import { getActiveLocale } from '../i18n/index.js';
import { createNamedStore } from '../reactive-store/index.js';
import type { MutableStore } from '../reactive-store/index.js';

export type MemoryReceipt = { automatic?: boolean } & (
  | { status: 'saved' | 'updated' | 'unchanged' | 'deleted'; id: string; scope: MemoryScope }
  | { status: 'denied' | 'review' | 'error' | 'skipped' }
);

function parseMemoryReceipt(chunk: string): MemoryReceipt | undefined {
  try {
    const { status, id, scope, automatic } = JSON.parse(chunk);
    const origin = automatic === true ? { automatic: true } : {};
    if (['denied', 'review', 'error', 'skipped'].includes(status)) return { status, ...origin };
    if (['saved', 'updated', 'unchanged', 'deleted'].includes(status) && typeof id === 'string' && id.trim()
      && ['agent', 'workspace', 'user', 'global'].includes(scope)) return { status, id, scope, ...origin };
  } catch { /* Missing or malformed receipts never imply success. */ }
  return undefined;
}

export function isMemoryChange(tool: ToolCallEntry): boolean {
  return tool.toolName === 'memory_save' || tool.toolName === 'memory_delete';
}

export interface ToolCallEntry {
  memoryReceipt?: MemoryReceipt;
  callId: string;
  toolName: string;
  argsSummary: string;
  isMutating: boolean;
  output: string;
  stderr: string;
}

export interface FileDiffEntry {
  callId: string;
  path: string;
  unifiedDiff: string;
}

export interface ApprovalEntry {
  approvalId: string;
  turnId?: string | null;
  category: ApprovalCategory;
  title: string;
  detail: string;
  commandOrOrigin: string;
  resolvedDecision: DecisionKind | null;
  speaker?: MessageAuthor;
  standingGrantDisabledReason?: string | null;
}

export interface UserQuestionEntry {
  requestId: string;
  callId: string;
  turnId?: string | null;
  questions: UserQuestionItem[];
  resolvedResponse: UserQuestionResponse | null;
  speaker?: MessageAuthor;
  requestedBy?: string | null;
  answeredBy?: MessageAuthor;
}

export function localizeApproval(approval: ApprovalEntry, t: TranslateFn): { title: string; detail: string } {
  if(approval.category==='computer_action') return {title:t('machine.approve'),detail:t('machine.once',{target:approval.commandOrOrigin??'',action:approval.title})};
  return approval.category === 'connector_write'
    ? formatConnectorApproval(approval.detail, approval.commandOrOrigin, t)
    : { title: approval.title, detail: approval.detail };
}

export type AssistantTurnEntry = Extract<TranscriptItem, { kind: 'assistant-turn' }>;

export type UserDeliveryState =
  | 'sending'
  | 'uploading'
  | 'accepted'
  | 'waiting'
  | 'consumed'
  | 'failed';

export function deliveryFromReceipt(
  state: SessionInputState | undefined,
  reason: string | null | undefined,
  uploading: boolean,
): UserDeliveryState {
  if (state === 'consumed' || state === 'completed') return 'consumed';
  if (state === 'rejected' || state === 'cancelled') return 'failed';
  if (reason) return 'waiting';
  return uploading ? 'uploading' : 'accepted';
}

export interface PendingUserAttachmentView {
  attachmentId: string;
  filename: string;
  mimeType: string;
  byteSize: number;
  state: InputAttachmentState;
  error?: string;
}

export type TranscriptItem =
  | {
      id: string;
      kind: 'user';
      prompt: string;
      mode: AgentMode;
      author?: MessageAuthor;
      mentionedAgentIds?: string[];
      attachments?: AttachmentRef[];
      pendingAttachments?: PendingUserAttachmentView[];
      clientMessageId?: string;
      serverSeq?: number;
      deliveryState?: UserDeliveryState;
      deliveryReasonCode?: string | null;
      deliveryError?: string | null;
      queue?: { id: string; position: number; cancelled?: boolean };
      timestampMs?: number;
    }
  | {
      id: string;
      kind: 'assistant-turn';
      turnId: string;
      proactiveRoutine?: boolean;
      duplicateTask?: TeamBotDuplicateTask;
      speaker?: MessageAuthor;
      reasoning: string;
      text: string;
      deliveredAttachments?: AttachmentRef[];
      deliveryLabels?: Record<string, string>;
      tools: ToolCallEntry[];
      diffs: FileDiffEntry[];
      status: 'running' | 'completed' | 'interrupted' | 'failed';
      error?: string;
      usage?: TurnUsage;
      timestampMs?: number;
    }
  | { id: string; kind: 'approval'; approval: ApprovalEntry }
  | {
      id: string;
      kind: 'user-question';
      questionRequest: UserQuestionEntry;
      timestampMs?: number;
    }
  | { id: string; kind: 'steer'; message: string }
  | {
      id: string;
      kind: 'proactive';
      title: string;
      reportSessionId?: string;
      proactiveMeta?: ProactiveMessageMeta;
      timestampMs?: number;
    }
  | {
      id: string;
      kind: 'side-question';
      questionId: string;
      question: string;
      answer?: string;
      author?: MessageAuthor;
      status: 'running' | 'completed';
      elapsedMs?: number;
      timestampMs?: number;
    }
  | { id: string; kind: 'compacted'; beforeTokens: number; afterTokens: number; summary: string }
  | { id: string; kind: 'error'; message: string; turnId?: string };

export interface SessionTranscriptState {
  sessionId: string;
  maxSeq: number;
  turnActive: boolean;
  activeTurnId: string | null;
  organizingSince?: number;
  segment?: number;
  taskPhase?: 'continuing' | 'finishing';
  silentCompactionCount: number;
  items: TranscriptItem[];
  latestUsage: TurnUsage | null;
  checkpoints: CheckpointRecord[];
  groupActiveMembers: GroupMemberActivity[];
  peerActivity: RepoPeerActivityState | null;
}

export function createEmptyTranscriptState(sessionId: string): SessionTranscriptState {
  return {
    sessionId,
    maxSeq: 0,
    turnActive: false,
    activeTurnId: null,
    silentCompactionCount: 0,
    items: [],
    latestUsage: null,
    checkpoints: [],
    groupActiveMembers: [],
    peerActivity: null,
  };
}

function speakerKeyOf(speaker?: MessageAuthor): string | null {
  if (!speaker) return null;
  return speaker.kind === 'agent' ? `agent:${speaker.agent_id}` : `human:${speaker.principal_id}`;
}

/**
 * Updates or creates an `assistant-turn` bubble scoped by `(activeTurnId, speaker.agent_id)` so
 * multi-bot group conversations split cleanly into per-speaker bubbles while keeping single-bot UX identical.
 */
function withSpeakerAssistantTurn(
  state: SessionTranscriptState,
  seq: number,
  rawSpeaker: MessageAuthor | null | undefined,
  transform: (turn: AssistantTurnEntry) => AssistantTurnEntry,
): TranscriptItem[] {
  const speaker = rawSpeaker ?? undefined;
  const next = [...state.items];
  const turnId = state.activeTurnId ?? 'synthetic';
  const targetKey = speakerKeyOf(speaker);

  // Stop searching at the most recent consumed (or settled legacy) user message boundary
  // or user-question clarification card so post-clarification assistant replies appear chronologically below the card.
  let lowerBound = 0;
  for (let i = next.length - 1; i >= 0; i -= 1) {
    const cur = next[i];
    if (
      (cur.kind === 'user' &&
        (cur.deliveryState === undefined || cur.deliveryState === 'consumed')) ||
      cur.kind === 'user-question'
    ) {
      lowerBound = i + 1;
      break;
    }
  }

  for (let i = next.length - 1; i >= lowerBound; i -= 1) {
    const entry = next[i];
    if (entry.kind !== 'assistant-turn' || entry.turnId !== turnId) continue;
    const entryKey = speakerKeyOf(entry.speaker);

    if (targetKey) {
      if (entryKey === targetKey) {
        next[i] = transform(entry);
        return next;
      }
      // Claim an untouched placeholder emitted on turn_started once the first speaker arrives
      if (
        !entryKey &&
        entry.text === '' &&
        entry.reasoning === '' &&
        !entry.deliveredAttachments?.length &&
        entry.tools.length === 0 &&
        entry.diffs.length === 0
      ) {
        next[i] = transform({ ...entry, speaker });
        return next;
      }
    } else {
      next[i] = transform(entry);
      return next;
    }
  }

  const created: AssistantTurnEntry = {
    id: `a-${seq}-${turnId}-${targetKey ?? 'default'}`,
    kind: 'assistant-turn',
    turnId,
    speaker,
    reasoning: '',
    text: '',
    tools: [],
    diffs: [],
    status: 'running',
    timestampMs: Date.now(),
  };
  let insertAt = next.length;
  while (
    insertAt > 0 &&
    next[insertAt - 1].kind === 'user' &&
    (next[insertAt - 1] as Extract<TranscriptItem, { kind: 'user' }>).deliveryState !== undefined &&
    (next[insertAt - 1] as Extract<TranscriptItem, { kind: 'user' }>).deliveryState !== 'consumed'
  ) {
    insertAt -= 1;
  }
  next.splice(insertAt, 0, transform(created));
  return next;
}

function finalizeTurnItems(
  items: TranscriptItem[],
  turnId: string,
  status: 'completed' | 'interrupted' | 'failed',
  error: string | undefined,
  usage: TurnUsage,
): TranscriptItem[] {
  // Older daemons emitted Error and TurnCompleted for the same failure.
  // Intervening checkpoints, other speakers and unrelated warnings are valid.
  const next = items.filter((item) =>
    !(item.kind === 'error' && item.turnId === turnId && item.message === error),
  );
  let settled = false;
  for (let i = next.length - 1; i >= 0; i -= 1) {
    const entry = next[i];
    if (entry.kind !== 'assistant-turn' || entry.turnId !== turnId) continue;
    next[i] = {
      ...entry,
      status,
      error: settled ? undefined : error,
      usage: settled ? undefined : usage,
    };
    settled = true;
  }
  if (!settled && error) {
    next.push({ id: `err-turn-${turnId}`, kind: 'error', turnId, message: error });
  }
  return next;
}

export function reduceSessionEvent(
  prev: SessionTranscriptState,
  ev: Event,
): SessionTranscriptState {
  if (ev.seq > 0 && ev.seq <= prev.maxSeq) {
    return prev;
  }
  const maxSeq = Math.max(prev.maxSeq, ev.seq);
  const msg = ev.msg;
  const scopedDuplicate = ev.turn_id && prev.items.some((item) =>
    item.kind === 'assistant-turn' && item.turnId === ev.turn_id && item.duplicateTask && item.status === 'running',
  );

  // A delayed frame from an older turn must never land on the current bubble.
  if (ev.turn_id && ev.turn_id !== prev.activeTurnId &&
      ['reasoning_delta', 'text_delta', 'assistant_attachment_delivered', 'tool_call_started',
        'tool_output_delta', 'file_diff_applied'].includes(msg.type) &&
      !(scopedDuplicate && msg.type === 'text_delta') &&
      prev.items.some((item) => item.kind === 'assistant-turn' && item.turnId === ev.turn_id)) {
    return { ...prev, maxSeq };
  }

  switch (msg.type) {
    case 'session_configured':
      return { ...prev, maxSeq };

    case 'agent_state_changed':
      return { ...prev, maxSeq };

    case 'input_accepted': {
      const targetState = deliveryFromReceipt(
        msg.state, msg.reason_code, Boolean(msg.pending_attachments?.length),
      );
      const idx = prev.items.findIndex(
        (item) => item.kind === 'user' && item.clientMessageId === msg.client_turn_id,
      );
      if (idx !== -1) {
        const next = [...prev.items];
        const existing = next[idx] as Extract<TranscriptItem, { kind: 'user' }>;
        next[idx] = {
          ...existing,
          serverSeq: msg.server_seq || existing.serverSeq,
          deliveryState: existing.deliveryState === 'consumed' ? 'consumed' : targetState,
          deliveryReasonCode: msg.reason_code ?? null,
          deliveryError: null,
          ...(msg.attachments && msg.attachments.length > 0
            ? { attachments: msg.attachments }
            : {}),
        };
        return { ...prev, maxSeq, items: next };
      }
      const pendingViews: PendingUserAttachmentView[] | undefined =
        msg.pending_attachments && msg.pending_attachments.length > 0
          ? msg.pending_attachments.map((p: PendingAttachmentSpec) => ({
              attachmentId: p.attachment_id,
              filename: p.filename,
              mimeType: p.mime_type,
              byteSize: p.byte_size,
              state: 'uploading',
            }))
          : undefined;
      return {
        ...prev,
        maxSeq,
        items: [
          ...prev.items,
          {
            id: `u-in-${msg.client_turn_id}`,
            kind: 'user',
            prompt: msg.prompt ?? '',
            mode: 'execute',
            clientMessageId: msg.client_turn_id,
            serverSeq: msg.server_seq,
            deliveryState: targetState,
            deliveryReasonCode: msg.reason_code ?? null,
            author: msg.author ?? undefined,
            attachments: msg.attachments,
            pendingAttachments: pendingViews,
            timestampMs: ev.timestamp_ms,
          },
        ],
      };
    }

    case 'input_rejected': {
      const idx = prev.items.findIndex(
        (item) => item.kind === 'user' && item.clientMessageId === msg.client_turn_id,
      );
      if (idx === -1) return { ...prev, maxSeq };
      const next = [...prev.items];
      const existing = next[idx] as Extract<TranscriptItem, { kind: 'user' }>;
      if (existing.deliveryState === 'consumed') return { ...prev, maxSeq };
      next[idx] = {
        ...existing,
        deliveryState: 'failed',
        deliveryReasonCode: msg.reason_code,
        deliveryError: msg.message,
      };
      return { ...prev, maxSeq, items: next };
    }

    case 'input_consumed': {
      const idx = prev.items.findIndex(
        (item) => item.kind === 'user' && item.clientMessageId === msg.client_turn_id,
      );
      if (idx === -1) return { ...prev, maxSeq };
      const next = [...prev.items];
      const existing = next[idx] as Extract<TranscriptItem, { kind: 'user' }>;
      next[idx] = {
        ...existing,
        serverSeq: msg.server_seq || existing.serverSeq,
        deliveryState: 'consumed',
        deliveryReasonCode: null,
        deliveryError: null,
      };
      return { ...prev, maxSeq, items: next };
    }

    case 'input_attachment_updated': {
      const idx = prev.items.findIndex(
        (item) => item.kind === 'user' && item.clientMessageId === msg.client_turn_id,
      );
      if (idx === -1) return { ...prev, maxSeq };
      const next = [...prev.items];
      const existing = next[idx] as Extract<TranscriptItem, { kind: 'user' }>;
      const updatedPending = (existing.pendingAttachments ?? []).map((att) =>
        att.attachmentId === msg.attachment_id
          ? { ...att, state: msg.state, error: msg.error ?? undefined }
          : att,
      );
      const readyAtt = msg.state === 'ready' && msg.attachment ? msg.attachment : null;
      const mergedAtts = readyAtt
        ? [
            ...(existing.attachments ?? []).filter(
              (a) => a.attachment_id !== readyAtt.attachment_id,
            ),
            readyAtt,
          ]
        : existing.attachments;
      const hasStillUploading = updatedPending.some((a) => a.state === 'uploading');
      const nextDeliveryState: UserDeliveryState | undefined =
        existing.deliveryState === 'uploading' && !hasStillUploading
          ? 'accepted'
          : existing.deliveryState;
      next[idx] = {
        ...existing,
        attachments: mergedAtts,
        pendingAttachments: updatedPending,
        deliveryState: nextDeliveryState,
      };
      return { ...prev, maxSeq, items: next };
    }

    case 'turn_queued': {
      const items = prev.items.map((item) => item.kind === 'user' && item.queue?.id === msg.queue_id
        ? { ...item, queue: { id: msg.queue_id, position: msg.position } }
        : item);
      if (msg.user_prompt != null && !items.some((item) => item.kind === 'user' && item.queue?.id === msg.queue_id)) {
        items.push({
          id: `pending-${msg.queue_id}`,
          kind: 'user',
          prompt: msg.user_prompt,
          mode: 'execute',
          queue: { id: msg.queue_id, position: msg.position },
          attachments: msg.attachments,
          author: msg.author ?? undefined,
          timestampMs: ev.timestamp_ms,
        });
      }
      return { ...prev, maxSeq, items };
    }

    case 'turn_dequeued':
      return {
        ...prev,
        maxSeq,
        items: prev.items.flatMap((item) => {
          if (item.kind !== 'user' || item.queue?.id !== msg.queue_id) return [item];
          return msg.reason === 'cancelled' ? [{ ...item, queue: { ...item.queue, cancelled: true } }] : [];
        }),
      };

    case 'turn_started': {
      if (prev.items.some((item) => item.kind === 'assistant-turn' && item.turnId === msg.turn_id)) {
        return { ...prev, maxSeq };
      }
      const isProactive = msg.initiator === 'proactive_routine' || Boolean(msg.proactive_meta);
      const clientId = msg.client_turn_id ?? undefined;
      const hasMatchedUser = Boolean(
        !isProactive &&
        clientId &&
        prev.items.some(
          (item) => item.kind === 'user' && item.clientMessageId === clientId,
        ),
      );
      const updatedItems: TranscriptItem[] = hasMatchedUser
        ? prev.items.map((item) =>
            item.kind === 'user' && item.clientMessageId === clientId
              ? {
                  ...item,
                  ...(item.attachments?.length ? {} : { attachments: msg.attachments }),
                  deliveryState:
                    item.deliveryState === 'consumed'
                      ? ('consumed' as const)
                      : item.deliveryState,
                }
              : item,
          )
        : [
            ...prev.items,
            ...(isProactive
              ? [
                  {
                    id: `p-${ev.seq}-${msg.turn_id}`,
                    kind: 'proactive' as const,
                    title: (msg.display_text ?? '').replace(/^Scheduled update:\s*/, ''),
                    ...(msg.proactive_meta ? { proactiveMeta: msg.proactive_meta } : {}),
                    timestampMs: ev.timestamp_ms,
                  },
                ]
              : [
                  {
                    id: `u-${ev.seq}-${msg.turn_id}`,
                    kind: 'user' as const,
                    prompt: msg.display_text?.trim() || msg.user_prompt,
                    mode: msg.mode,
                    ...(clientId ? { clientMessageId: clientId } : {}),
                    author: msg.author ?? undefined,
                    mentionedAgentIds: msg.mentioned_agent_ids,
                    attachments: msg.attachments,
                    timestampMs: ev.timestamp_ms,
                  },
                ]),
          ];
      return {
        ...prev,
        maxSeq,
        ...(!msg.duplicate_task && { turnActive: true, activeTurnId: msg.turn_id, segment: 1, organizingSince: undefined, taskPhase: undefined }),
        items: [
          ...updatedItems,
          {
            id: `a-${ev.seq}-${msg.turn_id}`,
            kind: 'assistant-turn',
            turnId: msg.turn_id,
            ...(msg.initiator === 'proactive_routine' && { proactiveRoutine: true }),
            ...(msg.duplicate_task && { duplicateTask: msg.duplicate_task }),
            speaker: msg.speaker ?? undefined,
            reasoning: '',
            text: '',
            tools: [],
            diffs: [],
            status: 'running',
            timestampMs: ev.timestamp_ms,
          },
        ],
      };
    }

    case 'reasoning_delta':
      return {
        ...prev,
        maxSeq,
        items: withSpeakerAssistantTurn(prev, ev.seq, msg.speaker, (t) => ({
          ...t,
          reasoning: t.reasoning + msg.delta,
        })),
      };

    case 'text_delta':
      return {
        ...prev,
        maxSeq,
        items: scopedDuplicate
          ? prev.items.map((item) => item.kind === 'assistant-turn' && item.turnId === ev.turn_id
            ? { ...item, text: item.text + msg.delta }
            : item)
          : withSpeakerAssistantTurn(prev, ev.seq, msg.speaker, (t) => ({
          ...t,
          text: t.text + msg.delta,
        })),
      };

    case 'assistant_attachment_delivered':
      return {
        ...prev,
        maxSeq,
        items: withSpeakerAssistantTurn(prev, ev.seq, msg.speaker, (turn) => {
          if (turn.deliveredAttachments?.some((file) => file.attachment_id === msg.attachment.attachment_id)) return turn;
          return {
            ...turn,
            deliveredAttachments: [...(turn.deliveredAttachments ?? []), msg.attachment],
            deliveryLabels: msg.label
              ? { ...turn.deliveryLabels, [msg.attachment.attachment_id]: msg.label }
              : turn.deliveryLabels,
          };
        }),
      };

    case 'tool_call_started':
      return {
        ...prev,
        maxSeq,
        items: withSpeakerAssistantTurn(prev, ev.seq, msg.speaker, (t) => ({
          ...t,
          tools: [
            ...t.tools,
            {
              callId: msg.call_id,
              toolName: msg.tool_name,
              argsSummary: msg.args_summary,
              isMutating: msg.is_mutating,
              output: '',
              stderr: '',
            },
          ],
        })),
      };

    case 'tool_output_delta':
      return {
        ...prev,
        maxSeq,
        items: withSpeakerAssistantTurn(prev, ev.seq, msg.speaker, (t) => ({
          ...t,
          tools: t.tools.map((tool) =>
            tool.callId === msg.call_id
              ? msg.stream === 'memory_receipt' && isMemoryChange(tool)
                ? { ...tool, memoryReceipt: parseMemoryReceipt(msg.chunk) }
                : msg.stream === 'stderr'
                ? { ...tool, stderr: tool.stderr + msg.chunk }
                : { ...tool, output: tool.output + msg.chunk }
              : tool,
          ),
        })),
      };

    case 'file_diff_applied':
      return {
        ...prev,
        maxSeq,
        items: withSpeakerAssistantTurn(prev, ev.seq, msg.speaker, (t) => ({
          ...t,
          diffs: [
            ...t.diffs,
            { callId: msg.call_id, path: msg.path, unifiedDiff: msg.unified_diff },
          ],
        })),
      };

    case 'approval_required':
      return {
        ...prev,
        maxSeq,
        items: [
          ...prev.items,
          {
            id: `apr-${msg.approval_id}`,
            kind: 'approval',
            approval: {
              approvalId: msg.approval_id,
              turnId: ev.turn_id ?? prev.activeTurnId,
              category: msg.category,
              title: msg.title,
              detail: msg.detail,
              commandOrOrigin: msg.command_or_origin,
              resolvedDecision: null,
              speaker: msg.speaker ?? undefined,
              standingGrantDisabledReason: msg.standing_grant_disabled_reason ?? null,
            },
          },
        ],
      };

    case 'approval_resolved':
      return {
        ...prev,
        maxSeq,
        items: prev.items.map((item) =>
          item.kind === 'approval' && item.approval.approvalId === msg.approval_id
            ? {
                ...item,
                approval: { ...item.approval, resolvedDecision: msg.decision },
              }
            : item,
        ),
      };

    case 'user_question_required': {
      const existingIdx = prev.items.findIndex(
        (item) =>
          item.kind === 'user-question' && item.questionRequest.requestId === msg.request_id,
      );
      if (existingIdx !== -1) {
        const next = [...prev.items];
        const cur = next[existingIdx] as Extract<TranscriptItem, { kind: 'user-question' }>;
        next[existingIdx] = {
          ...cur,
          questionRequest: {
            ...cur.questionRequest,
            questions: msg.questions,
            speaker: msg.speaker ?? cur.questionRequest.speaker,
            requestedBy: msg.requested_by ?? cur.questionRequest.requestedBy,
          },
        };
        return { ...prev, maxSeq, items: next };
      }
      return {
        ...prev,
        maxSeq,
        items: [
          ...prev.items,
          {
            id: `uq-${msg.request_id}`,
            kind: 'user-question',
            questionRequest: {
              requestId: msg.request_id,
              callId: msg.call_id,
              turnId: ev.turn_id ?? prev.activeTurnId,
              questions: msg.questions,
              resolvedResponse: null,
              speaker: msg.speaker ?? undefined,
              requestedBy: msg.requested_by ?? null,
            },
            timestampMs: ev.timestamp_ms,
          },
        ],
      };
    }

    case 'user_question_resolved':
      return {
        ...prev,
        maxSeq,
        items: prev.items.map((item) =>
          item.kind === 'user-question' && item.questionRequest.requestId === msg.request_id
            ? {
                ...item,
                questionRequest: {
                  ...item.questionRequest,
                  resolvedResponse: msg.response,
                  answeredBy: msg.answered_by ?? item.questionRequest.answeredBy,
                },
              }
            : item,
        ),
      };

    case 'checkpoint_created': {
      const exists = prev.checkpoints.some((c) => c.checkpoint_id === msg.checkpoint_id);
      if (exists) return { ...prev, maxSeq };
      return {
        ...prev,
        maxSeq,
        checkpoints: [
          ...prev.checkpoints,
          {
            checkpoint_id: msg.checkpoint_id,
            session_id: prev.sessionId,
            label: msg.label,
            files_changed: msg.files_changed,
            created_at_ms: msg.created_at_ms,
          },
        ],
      };
    }

    case 'checkpoint_restored':
      // Silent restoration; no internal SHA chatter shown inside natural chat
      return {
        ...prev,
        maxSeq,
      };

    case 'steer_applied':
      // Mid-turn follow-ups render naturally as user messages in the conversation flow
      return {
        ...prev,
        maxSeq,
        items: [
          ...prev.items,
          {
            id: `u-steer-${ev.seq}`,
            kind: 'user',
            prompt: msg.message,
            mode: 'execute',
            timestampMs: ev.timestamp_ms,
          },
        ],
      };

    case 'side_question_started':
      return {
        ...prev,
        maxSeq,
        items: [
          ...prev.items,
          {
            id: `btw-${msg.question_id}`,
            kind: 'side-question',
            questionId: msg.question_id,
            question: msg.question,
            author: msg.author ?? undefined,
            status: 'running',
            timestampMs: ev.timestamp_ms,
          },
        ],
      };

    case 'side_question_answered': {
      const hasExisting = prev.items.some(
        (item) => item.kind === 'side-question' && item.questionId === msg.question_id,
      );
      return {
        ...prev,
        maxSeq,
        items: hasExisting
          ? prev.items.map((item) =>
              item.kind === 'side-question' && item.questionId === msg.question_id
                ? {
                    ...item,
                    answer: msg.answer,
                    status: 'completed' as const,
                    elapsedMs: msg.elapsed_ms,
                  }
                : item,
            )
          : [
              ...prev.items,
              {
                id: `btw-${msg.question_id}`,
                kind: 'side-question',
                questionId: msg.question_id,
                question: msg.question,
                answer: msg.answer,
                status: 'completed' as const,
                elapsedMs: msg.elapsed_ms,
                timestampMs: ev.timestamp_ms,
              },
            ],
      };
    }

    case 'context_compacted':
      // Silent background compaction: advance count & seq without interrupting the chat stream
      return {
        ...prev,
        maxSeq,
        silentCompactionCount: prev.silentCompactionCount + 1,
      };

    case 'turn_completed':
      return {
        ...prev,
        maxSeq,
        ...(prev.activeTurnId === msg.turn_id && {
          organizingSince: undefined,
          taskPhase: undefined,
          turnActive: false,
          activeTurnId: null,
          groupActiveMembers: [],
          latestUsage: msg.usage,
        }),
        items: finalizeTurnItems(prev.items, msg.turn_id, msg.status, msg.error, msg.usage),
      };

    case 'group_turn_state_changed':
      return {
        ...prev,
        maxSeq,
        groupActiveMembers: msg.active_members,
      };

    case 'group_member_settlement':
      return {
        ...prev,
        maxSeq,
        groupActiveMembers: prev.groupActiveMembers.filter(
          (member) => member.agent_id !== msg.agent_id,
        ),
      };

    case 'error': {
      const turnId = ev.turn_id ?? prev.activeTurnId ?? undefined;
      if (turnId && prev.items.some((item) =>
        (item.kind === 'assistant-turn' && item.turnId === turnId && item.error === msg.message) ||
        (item.kind === 'error' && item.turnId === turnId && item.message === msg.message),
      )) return { ...prev, maxSeq };
      return {
        ...prev,
        maxSeq,
        items: [
          ...prev.items,
          { id: `err-${ev.seq}-${Date.now()}`, kind: 'error', turnId, message: msg.message },
        ],
      };
    }

    case 'subagent_update':
      if(prev.turnActive && prev.activeTurnId===msg.subagent_id){
        if(msg.role==='context_planner')return {...prev,maxSeq,organizingSince:msg.status==='running'?ev.timestamp_ms:undefined};
        if (msg.role === 'task_progress') {
          return { ...prev, maxSeq, taskPhase:
            msg.status === 'continuing' || msg.status === 'finishing' ? msg.status : undefined };
        }
        if(msg.role==='task_segment' && /^[1-4]$/.test(msg.status))return {...prev,maxSeq,segment:Number(msg.status),taskPhase:undefined};
      }
      return { ...prev, maxSeq };

    case 'repo_peer_activity':
      return {
        ...prev,
        maxSeq,
        peerActivity:
          msg.peers.length === 0
            ? null
            : {
                repoCwd: msg.repo_cwd,
                peers: msg.peers,
                overlapHint: msg.overlap_hint ?? null,
              },
      };
  }
}

export class TranscriptStoreRegistry {
  readonly #stores = new Map<string, MutableStore<SessionTranscriptState>>();

  getOrCreate(sessionId: string): MutableStore<SessionTranscriptState> {
    let store = this.#stores.get(sessionId);
    if (!store) {
      store = createNamedStore(createEmptyTranscriptState(sessionId), `transcript:${sessionId}`);
      this.#stores.set(sessionId, store);
    }
    return store;
  }

  applyEvent(sessionId: string, ev: Event): void {
    const store = this.getOrCreate(sessionId);
    store.update((prev) => reduceSessionEvent(prev, ev));
  }

  addOptimisticUserMessage(
    sessionId: string,
    item: Extract<TranscriptItem, { kind: 'user' }>,
  ): void {
    const store = this.getOrCreate(sessionId);
    store.update((prev) => {
      if (
        item.clientMessageId &&
        prev.items.some(
          (existing) =>
            existing.kind === 'user' && existing.clientMessageId === item.clientMessageId,
        )
      ) {
        return prev;
      }
      return {
        ...prev,
        items: [...prev.items, item],
      };
    });
  }

  updateOptimisticUserMessage(
    sessionId: string,
    clientMessageId: string,
    patch: Partial<Extract<TranscriptItem, { kind: 'user' }>>,
  ): void {
    const store = this.getOrCreate(sessionId);
    store.update((prev) => ({
      ...prev,
      items: prev.items.map((item) =>
        item.kind === 'user' && item.clientMessageId === clientMessageId
          ? { ...item, ...patch }
          : item,
      ),
    }));
  }

  delete(sessionId: string): void {
    this.#stores.delete(sessionId);
  }

  /** Drops every in-memory transcript snapshot (used on logout / account switch). */
  clear(): void {
    this.#stores.clear();
  }
}

// Some earlier gateways streamed tagged thought blocks as text. Route those blocks
// to the same disclosure as reasoning_delta while keeping literal Markdown code intact.
function assistantForDisplay(item: AssistantTurnEntry): AssistantTurnEntry {
  if (!item.text.includes('<think>')) return item;

  const tokens = /`+|^[ 	]{0,3}~{3,}|<\/?think>/gm;
  let code: string | null = null;
  let thinking = false;
  let cursor = 0;
  let text = '';
  const thoughts: string[] = [];
  for (const match of item.text.matchAll(tokens)) {
    const [token] = match;
    const at = match.index;
    if (thinking && token === '</think>') {
      thoughts.push(item.text.slice(cursor, at).trim());
      cursor = at + token.length;
      thinking = false;
    } else if (!thinking && (token.startsWith('`') || token.trimStart().startsWith('~'))) {
      const marker = token.trimStart();
      if (!code) code = marker;
      else if (marker[0] === code[0] && (
        marker.length === code.length || (code.length >= 3 && marker.length > code.length)
      )) code = null;
    } else if (!thinking && !code && token === '<think>' && item.text[at - 1] !== '\\') {
      text += item.text.slice(cursor, at);
      cursor = at + token.length;
      thinking = true;
    }
  }
  if (thinking) thoughts.push(item.text.slice(cursor).trim());
  else text += item.text.slice(cursor);
  if (text === item.text) return item;
  return { ...item, text: text.trim(), reasoning: [item.reasoning, ...thoughts].filter(Boolean).join('\n\n') };
}

/**
 * Filters raw transcript items for human-like Grok Bot chat display:
 * - Removes internal compaction and steer markers
 * - Removes resolved approval cards so permission grants never leave clutter in conversation history
 * - Hides empty settled assistant placeholders
 */
export function getVisibleTranscriptItems(items: readonly TranscriptItem[]): TranscriptItem[] {
  return items.map((item) => item.kind === 'assistant-turn' ? assistantForDisplay(item) : item).filter((item) => {
    if (item.kind === 'compacted' || item.kind === 'steer') return false;
    if (item.kind === 'approval' && item.approval.resolvedDecision !== null) return false;
    if (
      item.kind === 'assistant-turn' &&
      item.status !== 'running' &&
      item.text.trim().length === 0 &&
      !item.reasoning.trim() &&
      !item.deliveredAttachments?.length &&
      !item.tools.some(isMemoryChange) &&
      !item.error
    ) {
      return false;
    }
    return true;
  });
}

/**
 * Extracts a concise sidebar preview snippet and timestamp from a transcript snapshot,
 * matching Grok Bot's conversation row preview behavior.
 */
export function getConversationPreview(
  state: SessionTranscriptState | null | undefined,
  locale: Locale = getActiveLocale(),
): {
  preview: string;
  timestampMs: number | null;
} {
  if (!state || state.items.length === 0) {
    return { preview: '', timestampMs: null };
  }
  for (let i = state.items.length - 1; i >= 0; i -= 1) {
    const item = state.items[i];
    if (item.kind === 'user-question' && item.questionRequest.resolvedResponse === null) {
      return {
        preview: translate(locale, 'chat.userQuestion.previewWaiting'),
        timestampMs: item.timestampMs ?? null,
      };
    }
    if (item.kind === 'assistant-turn') {
      const text = (item.duplicateTask
        ? formatTeamBotDuplicateReply(item.duplicateTask, (key, values) => translate(locale, key, values))
        : assistantForDisplay(item).text).replace(/\s+/g, ' ').trim();
      if (text) {
        return { preview: text, timestampMs: item.timestampMs ?? null };
      }
      if (item.status === 'running') {
        return {
          preview: translate(locale, 'transcriptPreview.replying'),
          timestampMs: item.timestampMs ?? null,
        };
      }
    }
    if (item.kind === 'user') {
      const text = item.prompt.replace(/\s+/g, ' ').trim();
      if (text) {
        return { preview: text, timestampMs: item.timestampMs ?? null };
      }
      if (item.attachments && item.attachments.length > 0) {
        const label =
          item.attachments.length === 1
            ? translate(locale, 'transcriptPreview.file', {
                name: item.attachments[0].filename,
              })
            : translate(locale, 'transcriptPreview.files', {
                count: item.attachments.length,
              });
        return { preview: label, timestampMs: item.timestampMs ?? null };
      }
    }
  }
  return { preview: '', timestampMs: null };
}
