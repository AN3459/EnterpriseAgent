/**
 * Coordinator server-side WireFrame v3 DataEndpoint (`awaiting-hello` -> `serving` -> `settled`)
 * and method dispatcher. Modeled on `coordinator/data-endpoint/`.
 */
import {
  COORDINATOR_PROTOCOL_VERSION,
  parseWireFrame,
} from '../../shared/coordinator-wire/frames.js';
import type { WireFailure, WireFrame, WireOutcome } from '../../shared/coordinator-wire/frames.js';

export interface DataPort {
  post(frame: WireFrame): void;
  close(): void;
}

export type DispatchRequestFn = (
  method: string,
  args: unknown,
  signal: AbortSignal,
  demand?: 'person' | 'background',
) => Promise<WireOutcome>;

export type Settlement =
  | { outcome: 'shutdown-requested' }
  | { outcome: 'port-closed' }
  | { outcome: 'protocol-breach'; detail: string };

export interface DataEndpoint {
  handleMessage(value: unknown): void;
  handlePortClosed(): void;
  postEvent(family: string, payload: unknown): void;
  isServing(): boolean;
  settled: Promise<Settlement>;
}

export interface DataEndpointOptions {
  dispatchRequest?: DispatchRequestFn;
  onServing?: () => void;
}

export function createDataEndpoint(
  port: DataPort,
  options: DataEndpointOptions = {},
): DataEndpoint {
  let state: 'awaiting-hello' | 'serving' | 'settled' = 'awaiting-hello';
  let resolveSettlement!: (settlement: Settlement) => void;
  const settled = new Promise<Settlement>((resolve) => {
    resolveSettlement = resolve;
  });
  const inflight = new Map<string, AbortController>();

  const settle = (result: Settlement): void => {
    if (state === 'settled') return;
    state = 'settled';
    for (const ctrl of inflight.values()) ctrl.abort();
    inflight.clear();
    port.close();
    resolveSettlement(result);
  };

  const breach = (detail: string): void => {
    if (state === 'settled') return;
    port.post({ kind: 'lifecycle', phase: 'shutdown', reason: 'protocol-error', detail });
    settle({ outcome: 'protocol-breach', detail });
  };

  const reply = (requestId: string, outcome: WireOutcome): void => {
    port.post({ kind: 'reply', requestId, outcome });
  };

  const dispatch = (
    requestId: string,
    method: string,
    args: unknown,
    demand: 'person' | 'background' | undefined,
  ): void => {
    const handler = options.dispatchRequest;
    if (handler == null) {
      reply(requestId, {
        status: 'failed',
        failure: { code: 'coordinator/unknown-method', message: 'no dispatcher attached' },
      });
      return;
    }
    const ctrl = new AbortController();
    inflight.set(requestId, ctrl);
    handler(method, args, ctrl.signal, demand).then(
      (outcome) => {
        if (state !== 'serving' || inflight.get(requestId) !== ctrl) return;
        inflight.delete(requestId);
        reply(requestId, outcome);
      },
      (error) => {
        breach(
          `request ${requestId} rejected instead of settling (${
            error instanceof Error ? error.message : String(error)
          })`,
        );
      },
    );
  };

  const handle = (frame: WireFrame): void => {
    if (frame.kind === 'lifecycle' && frame.phase === 'shutdown') {
      settle({ outcome: 'shutdown-requested' });
      return;
    }
    if (frame.kind === 'reply' || frame.kind === 'event') {
      breach(`client posted a server-direction ${frame.kind} frame`);
      return;
    }
    if (frame.kind === 'lifecycle' && frame.phase === 'ready') {
      breach('client posted a server-direction ready frame');
      return;
    }
    if (state === 'awaiting-hello') {
      if (frame.kind !== 'lifecycle') {
        breach(`${frame.kind} frame before hello`);
        return;
      }
      if (frame.protocolVersion !== COORDINATOR_PROTOCOL_VERSION) {
        breach(`hello.protocolVersion ${frame.protocolVersion} != ${COORDINATOR_PROTOCOL_VERSION}`);
        return;
      }
      state = 'serving';
      port.post({
        kind: 'lifecycle',
        phase: 'ready',
        protocolVersion: COORDINATOR_PROTOCOL_VERSION,
      });
      options.onServing?.();
      return;
    }
    if (frame.kind === 'lifecycle') {
      breach('hello repeated on a live session');
      return;
    }
    if (frame.kind === 'request') {
      if (inflight.has(frame.requestId)) {
        breach(`request.requestId ${frame.requestId} reused while in flight`);
        return;
      }
      dispatch(frame.requestId, frame.method, frame.args, frame.demand);
      return;
    }
    const req = inflight.get(frame.requestId);
    if (req != null) {
      inflight.delete(frame.requestId);
      req.abort();
      reply(frame.requestId, {
        status: 'failed',
        failure: { code: 'coordinator/cancelled', message: 'request cancelled' },
      });
    }
  };

  return {
    handleMessage(value) {
      if (state === 'settled') return;
      const parsed = parseWireFrame(value);
      if (!parsed.accepted) {
        breach(parsed.rejection.detail);
        return;
      }
      handle(parsed.frame);
    },
    handlePortClosed() {
      settle({ outcome: 'port-closed' });
    },
    postEvent(family, payload) {
      if (state === 'serving') port.post({ kind: 'event', family, payload });
    },
    isServing: () => state === 'serving',
    settled,
  };
}

export type CoordinatorCommandHandler = (
  args: Record<string, unknown>,
  signal: AbortSignal,
) => Promise<unknown>;

export function createCoordinatorDispatcher(
  handlers: Record<string, CoordinatorCommandHandler>,
): DispatchRequestFn {
  return async (method, args, signal) => {
    const fn = handlers[method];
    if (!fn) {
      return {
        status: 'failed',
        failure: {
          code: 'coordinator/unknown-method',
          message: `Unknown coordinator method: ${method}`,
        },
      };
    }
    try {
      const normalizedArgs =
        typeof args === 'object' && args !== null && !Array.isArray(args)
          ? (args as Record<string, unknown>)
          : {};
      const value = await fn(normalizedArgs, signal);
      return { status: 'ok', value };
    } catch (error) {
      const failure: WireFailure = {
        code: 'coordinator/handler-failed',
        message: error instanceof Error ? error.message : String(error),
      };
      if (typeof error === 'object' && error !== null && 'httpStatus' in error) {
        const s = (error as { httpStatus?: unknown }).httpStatus;
        if (typeof s === 'number') failure.httpStatus = s;
      }
      return { status: 'failed', failure };
    }
  };
}
