/**Renderer/preload RPC client over `dune-rpc:<edge>:*` channels. */
import type { RpcEdge, RpcMethodDeclaration, RpcMethods } from './declaration.js';

export const UNKNOWN_METHOD = 'edge/unknown-method';
export const TRANSPORT_FAILED = 'edge/transport-failed';
export const HANDLER_FAILED = 'edge/handler-failed';

export interface EdgeFailure {
  code: unknown;
  detail: unknown;
}

export class EdgeCallFailure extends Error {
  readonly code: unknown;
  readonly detail: unknown;

  constructor(failure: EdgeFailure) {
    super(`${String(failure.code)}: ${String(failure.detail)}`);
    this.name = 'EdgeCallFailure';
    this.code = failure.code;
    this.detail = failure.detail;
  }
}

export interface RpcTransport {
  invoke(channel: string, argument: unknown): Promise<unknown>;
  on(channel: string, listener: (...args: unknown[]) => void): () => void;
}

export function isRpcEnvelope(
  value: unknown,
): value is { ok: boolean; value?: unknown; failure?: EdgeFailure } {
  return typeof value === 'object' && value !== null && 'ok' in value
    ? typeof (value as { ok: unknown }).ok === 'boolean'
    : false;
}

export function rpcMethodChannel(edge: string, method: string): string {
  return `dune-rpc:${edge}:m:${method}`;
}

export function rpcEventChannel(edge: string, event: string): string {
  return `dune-rpc:${edge}:e:${event}`;
}

export function rpcProbeChannel(edge: string): string {
  return `dune-rpc:${edge}:probe`;
}

export type MethodArguments<Method extends RpcMethodDeclaration<unknown, unknown>> =
  Method extends RpcMethodDeclaration<infer Args, unknown>
    ? Args extends null
      ? []
      : [argument: Args]
    : [];

export type MethodReturn<Method extends RpcMethodDeclaration<unknown, unknown>> =
  Method extends RpcMethodDeclaration<unknown, infer Result> ? Result : unknown;

export type RpcClient<Methods extends RpcMethods> = {
  [Method in keyof Methods]: (
    ...arguments_: MethodArguments<Methods[Method]>
  ) => Promise<MethodReturn<Methods[Method]>>;
} & { subscribe?: (listeners: Record<string, (payload: unknown) => void>) => () => void };

export function createRpcClient<Methods extends RpcMethods>(
  declaration: RpcEdge<Methods>,
  transport: RpcTransport,
): RpcClient<Methods> {
  const client: Record<string, unknown> = {};

  const probeFailure = async (method: string, cause: unknown): Promise<EdgeCallFailure> => {
    const detail = cause instanceof Error ? cause.message : String(cause);
    let response: unknown;
    try {
      response = await transport.invoke(rpcProbeChannel(declaration.edge), method);
    } catch {
      return new EdgeCallFailure({ code: TRANSPORT_FAILED, detail });
    }
    return isRpcEnvelope(response) && !response.ok && response.failure?.code === UNKNOWN_METHOD
      ? new EdgeCallFailure(response.failure)
      : new EdgeCallFailure({ code: TRANSPORT_FAILED, detail });
  };

  const invoke = async (method: string, argument: unknown): Promise<unknown> => {
    let response: unknown;
    try {
      response = await transport.invoke(rpcMethodChannel(declaration.edge, method), argument);
    } catch (error) {
      throw await probeFailure(method, error);
    }
    if (!isRpcEnvelope(response)) {
      throw new EdgeCallFailure({
        code: HANDLER_FAILED,
        detail: 'The edge replied outside its envelope.',
      });
    }
    if (response.ok) return response.value;
    throw new EdgeCallFailure(
      response.failure ?? { code: HANDLER_FAILED, detail: 'Unknown handler failure' },
    );
  };

  for (const [method, { schema }] of Object.entries(declaration.methods)) {
    client[method] =
      schema === null ? () => invoke(method, {}) : (argument: unknown) => invoke(method, argument);
  }

  if (declaration.hasEvents) {
    client.subscribe = (listeners: Record<string, (payload: unknown) => void>): (() => void) => {
      const disposers: (() => void)[] = [];
      for (const [event, listener] of Object.entries(listeners)) {
        if (listener != null) {
          disposers.push(transport.on(rpcEventChannel(declaration.edge, event), listener));
        }
      }
      return () => {
        for (const dispose of disposers) dispose();
      };
    };
  }

  return client as RpcClient<Methods>;
}
