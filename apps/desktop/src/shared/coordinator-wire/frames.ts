/**
 * Coordinator port `WireFrame` v3 admission parser & outcome serializer.
 * Modeled on `grok-bot-client-source/src/shared/coordinator-wire/frames.ts`.
 */

export const COORDINATOR_PROTOCOL_VERSION = 3;

export interface WireFailure {
  code: string;
  message: string;
  failureCode?: string;
  httpStatus?: number;
}

export type WireOutcome =
  { status: 'ok'; value: unknown } | { status: 'failed'; failure: WireFailure };

export type WireFrame =
  | { kind: 'lifecycle'; phase: 'hello' | 'ready'; protocolVersion: number }
  | {
      kind: 'lifecycle';
      phase: 'shutdown';
      reason: 'requested' | 'protocol-error';
      detail: string | null;
    }
  | {
      kind: 'request';
      requestId: string;
      method: string;
      args: unknown;
      demand?: 'person' | 'background';
    }
  | { kind: 'cancel'; requestId: string }
  | { kind: 'reply'; requestId: string; outcome: WireOutcome }
  | { kind: 'event'; family: string; payload: unknown };

export type AcceptedFrame<Value = WireFrame> = { accepted: true; frame: Value };
export type FrameResult =
  AcceptedFrame | { accepted: false; rejection: { code: 'malformed-frame'; detail: string } };

function isWireRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function rejectFrame(detail: string): FrameResult {
  return { accepted: false, rejection: { code: 'malformed-frame', detail } };
}

export function acceptFrame<Value>(frame: Value): AcceptedFrame<Value> {
  return { accepted: true, frame };
}

export function isNonemptyWireString(value: unknown): value is string {
  return typeof value === 'string' && value.length > 0;
}

export function parseWireLifecycle(value: Record<string, unknown>): FrameResult {
  switch (value.phase) {
    case 'hello':
    case 'ready':
      return typeof value.protocolVersion !== 'number'
        ? rejectFrame(`lifecycle.${value.phase}.protocolVersion must be a number`)
        : acceptFrame({
            kind: 'lifecycle',
            phase: value.phase,
            protocolVersion: value.protocolVersion,
          });
    case 'shutdown': {
      if (value.reason !== 'requested' && value.reason !== 'protocol-error') {
        return rejectFrame('lifecycle.shutdown.reason must be requested or protocol-error');
      }
      if (value.reason === 'protocol-error') {
        if (typeof value.detail !== 'string' || value.detail.length === 0) {
          return rejectFrame(
            'lifecycle.shutdown.detail must name the breach for a protocol-error shutdown',
          );
        }
      } else if (value.detail !== null) {
        return rejectFrame('lifecycle.shutdown.detail must be null for a requested shutdown');
      }
      return acceptFrame({
        kind: 'lifecycle',
        phase: 'shutdown',
        reason: value.reason,
        detail: value.detail as string | null,
      });
    }
    default:
      return rejectFrame('lifecycle.phase must be hello, ready, or shutdown');
  }
}

export function parseWireOutcome(value: unknown): WireOutcome | null {
  if (!isWireRecord(value)) return null;
  if (value.status === 'ok') {
    return 'value' in value ? { status: 'ok', value: value.value } : null;
  }
  if (value.status === 'failed') {
    if (!isWireRecord(value.failure)) return null;
    const { code, message, failureCode, httpStatus } = value.failure;
    if (!isNonemptyWireString(code) || typeof message !== 'string') return null;
    return {
      status: 'failed',
      failure: {
        code,
        message,
        ...(isNonemptyWireString(failureCode) ? { failureCode } : {}),
        ...(typeof httpStatus === 'number' ? { httpStatus } : {}),
      },
    };
  }
  return null;
}

export function parseWireFrame(value: unknown): FrameResult {
  if (!isWireRecord(value)) return rejectFrame('frame must be an object');
  switch (value.kind) {
    case 'lifecycle':
      return parseWireLifecycle(value);
    case 'request': {
      if (!isNonemptyWireString(value.requestId)) {
        return rejectFrame('request.requestId must be a non-empty string');
      }
      if (!isNonemptyWireString(value.method)) {
        return rejectFrame('request.method must be a non-empty string');
      }
      if (!('args' in value)) return rejectFrame('request.args is missing');
      const demand = value.demand;
      if (demand !== undefined && demand !== 'person' && demand !== 'background') {
        return rejectFrame('request.demand must be person or background when present');
      }
      return acceptFrame({
        kind: 'request',
        requestId: value.requestId,
        method: value.method,
        args: value.args,
        ...(demand === undefined ? {} : { demand }),
      });
    }
    case 'cancel':
      return isNonemptyWireString(value.requestId)
        ? acceptFrame({ kind: 'cancel', requestId: value.requestId })
        : rejectFrame('cancel.requestId must be a non-empty string');
    case 'reply': {
      if (!isNonemptyWireString(value.requestId)) {
        return rejectFrame('reply.requestId must be a non-empty string');
      }
      const outcome = parseWireOutcome(value.outcome);
      return outcome === null
        ? rejectFrame('reply.outcome is not a valid outcome')
        : acceptFrame({ kind: 'reply', requestId: value.requestId, outcome });
    }
    case 'event':
      if (!isNonemptyWireString(value.family)) {
        return rejectFrame('event.family must be a non-empty string');
      }
      return 'payload' in value
        ? acceptFrame({ kind: 'event', family: value.family, payload: value.payload })
        : rejectFrame('event.payload is missing');
    default:
      return rejectFrame('frame.kind must be lifecycle, request, cancel, reply, or event');
  }
}
