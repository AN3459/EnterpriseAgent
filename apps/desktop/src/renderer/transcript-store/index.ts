/**
 * Deterministic per-session transcript state & reducer (`seq` monotonic deduplication,
 * reasoning traces, tool call output streams, unified diffs, approval lifecycle & settled turn receipts).
 */
import type {
  AgentMode,
  ApprovalCategory,
  CheckpointRecord,
  DecisionKind,
  Event,
  TurnUsage,
} from '../../shared/ea-types.js';
import { createNamedStore } from '../reactive-store/index.js';
import type { MutableStore } from '../reactive-store/index.js';

export interface ToolCallEntry {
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
  category: ApprovalCategory;
  title: string;
  detail: string;
  commandOrOrigin: string;
  resolvedDecision: DecisionKind | null;
}

export type TranscriptItem =
  | { id: string; kind: 'user'; prompt: string; mode: AgentMode }
  | {
      id: string;
      kind: 'assistant-turn';
      turnId: string;
      reasoning: string;
      text: string;
      tools: ToolCallEntry[];
      diffs: FileDiffEntry[];
      status: 'running' | 'completed' | 'interrupted' | 'failed';
      error?: string;
      usage?: TurnUsage;
    }
  | { id: string; kind: 'approval'; approval: ApprovalEntry }
  | { id: string; kind: 'steer'; message: string }
  | { id: string; kind: 'compacted'; beforeTokens: number; afterTokens: number; summary: string }
  | { id: string; kind: 'error'; message: string };

export interface SessionTranscriptState {
  sessionId: string;
  maxSeq: number;
  turnActive: boolean;
  silentCompactionCount: number;
  items: TranscriptItem[];
  latestUsage: TurnUsage | null;
  checkpoints: CheckpointRecord[];
}

export function createEmptyTranscriptState(sessionId: string): SessionTranscriptState {
  return {
    sessionId,
    maxSeq: 0,
    turnActive: false,
    silentCompactionCount: 0,
    items: [],
    latestUsage: null,
    checkpoints: [],
  };
}

function withLastAssistantTurn(
  items: TranscriptItem[],
  transform: (
    turn: Extract<TranscriptItem, { kind: 'assistant-turn' }>,
  ) => Extract<TranscriptItem, { kind: 'assistant-turn' }>,
): TranscriptItem[] {
  const next = [...items];
  for (let i = next.length - 1; i >= 0; i -= 1) {
    const entry = next[i];
    if (entry.kind === 'assistant-turn') {
      next[i] = transform(entry);
      return next;
    }
  }
  const synthetic: Extract<TranscriptItem, { kind: 'assistant-turn' }> = {
    id: `turn-synth-${next.length}`,
    kind: 'assistant-turn',
    turnId: 'synthetic',
    reasoning: '',
    text: '',
    tools: [],
    diffs: [],
    status: 'running',
  };
  next.push(transform(synthetic));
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

  switch (msg.type) {
    case 'session_configured':
      return { ...prev, maxSeq };

    case 'turn_started':
      return {
        ...prev,
        maxSeq,
        turnActive: true,
        items: [
          ...prev.items,
          {
            id: `u-${ev.seq}-${msg.turn_id}`,
            kind: 'user',
            prompt: msg.user_prompt,
            mode: msg.mode,
          },
          {
            id: `a-${ev.seq}-${msg.turn_id}`,
            kind: 'assistant-turn',
            turnId: msg.turn_id,
            reasoning: '',
            text: '',
            tools: [],
            diffs: [],
            status: 'running',
          },
        ],
      };

    case 'reasoning_delta':
      return {
        ...prev,
        maxSeq,
        items: withLastAssistantTurn(prev.items, (t) => ({
          ...t,
          reasoning: t.reasoning + msg.delta,
        })),
      };

    case 'text_delta':
      return {
        ...prev,
        maxSeq,
        items: withLastAssistantTurn(prev.items, (t) => ({
          ...t,
          text: t.text + msg.delta,
        })),
      };

    case 'tool_call_started':
      return {
        ...prev,
        maxSeq,
        items: withLastAssistantTurn(prev.items, (t) => ({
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
        items: withLastAssistantTurn(prev.items, (t) => ({
          ...t,
          tools: t.tools.map((tool) =>
            tool.callId === msg.call_id
              ? msg.stream === 'stderr'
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
        items: withLastAssistantTurn(prev.items, (t) => ({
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
              category: msg.category,
              title: msg.title,
              detail: msg.detail,
              commandOrOrigin: msg.command_or_origin,
              resolvedDecision: null,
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
          { id: `u-steer-${ev.seq}`, kind: 'user', prompt: msg.message, mode: 'execute' },
        ],
      };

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
        turnActive: false,
        latestUsage: msg.usage,
        items: withLastAssistantTurn(prev.items, (t) => ({
          ...t,
          status: msg.status,
          error: msg.error,
          usage: msg.usage,
        })),
      };

    case 'error':
      return {
        ...prev,
        maxSeq,
        items: [
          ...prev.items,
          { id: `err-${ev.seq}-${Date.now()}`, kind: 'error', message: msg.message },
        ],
      };

    case 'subagent_update':
      return { ...prev, maxSeq };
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

  delete(sessionId: string): void {
    this.#stores.delete(sessionId);
  }
}
