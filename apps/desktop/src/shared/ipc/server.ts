/** Server-side IPC edge admission, StandardSchema validation, trust enforcement & dispatch. */
import { EdgeCallFailure, rpcEventChannel, rpcMethodChannel, rpcProbeChannel } from './client.js';
import type { EdgeFailure } from './client.js';
import type { RpcEdge } from './declaration.js';

export const RPC_FAILURE = {
  unknownMethod: 'edge/unknown-method',
  untrustedSender: 'edge/untrusted-sender',
  handlerFailed: 'edge/handler-failed',
  invalidArguments: 'edge/invalid-args',
  validatorFailed: 'edge/validator-failed',
} as const;

export type RpcEnvelope<Value = unknown> =
  { ok: true; value: Value } | { ok: false; failure: EdgeFailure };

export type RpcValidator = (value: unknown) => unknown | PromiseLike<unknown>;

export interface ServedMethod {
  method: string;
  validate: RpcValidator | null;
}

export interface TrustPolicy<Facts = unknown> {
  kind: 'require' | 'allow';
  test(sender: Facts): boolean;
  denial: string;
}

export interface HandlerContext {
  fail(code: unknown, detail: unknown): EdgeCallFailure;
}

export interface ServedHandler<Facts = unknown> {
  trust: string;
  run(args: unknown, sender: Facts, context: HandlerContext): unknown | PromiseLike<unknown>;
}

export interface RpcServerTransport<Facts = unknown> {
  handle(channel: string, listener: (sender: Facts, args: unknown) => Promise<RpcEnvelope>): void;
  removeHandler(channel: string): void;
  broadcast(channel: string, payload: unknown): void;
}

export interface RpcServerOptions<Facts = unknown> {
  handlers: Record<string, ServedHandler<Facts> | null | undefined>;
  trust: Record<string, TrustPolicy<Facts> | null | undefined>;
  transport: RpcServerTransport<Facts>;
}

export interface RpcServer {
  emit(event: string, payload: unknown): void;
  dispose(): void;
}

export class EdgeTrustPolicyMissingError extends Error {
  constructor(options: { edge: string; method: string; trust: string }) {
    super(
      `serveEdge(${options.edge}): "${options.method}" names undeclared trust policy "${options.trust}".`,
    );
    this.name = 'EdgeTrustPolicyMissingError';
  }
}

export function truncateRpcDetail(value: string, limit: number): string {
  return value.length <= limit ? value : `${value.slice(0, limit)}\u2026`;
}

export function formatValidationPath(path: unknown): string {
  if (!Array.isArray(path)) return 'args';
  let formatted = 'args';
  for (const entry of path) {
    const key =
      typeof entry === 'object' && entry !== null && 'key' in entry
        ? (entry as { key: unknown }).key
        : entry;
    formatted += typeof key === 'number' ? `[${key}]` : `.${String(key)}`;
    if (formatted.length > 120) break;
  }
  return truncateRpcDetail(formatted, 120);
}

export function describeValidationIssues(
  method: string,
  issues: readonly unknown[],
): string | null {
  const [first] = issues;
  if (typeof first !== 'object' || first === null) return null;
  const { message } = first as { message?: unknown };
  if (typeof message !== 'string') return null;
  const path = formatValidationPath((first as { path?: unknown }).path);
  return `${method}: ${path}: ${truncateRpcDetail(message, 200)}${issues.length > 1 ? ` (+${issues.length - 1} more)` : ''}`;
}

export function validatorFailure(method: string, reason: string): RpcEnvelope<never> {
  return {
    ok: false,
    failure: {
      code: RPC_FAILURE.validatorFailed,
      detail:
        reason === 'threw'
          ? `${method}: the args validator threw`
          : `${method}: the args validator returned a malformed result`,
    },
  };
}

export async function validateRpcArguments(
  method: string,
  validate: RpcValidator,
  argument: unknown,
): Promise<RpcEnvelope> {
  let result: unknown;
  try {
    result = await validate(argument);
  } catch {
    return validatorFailure(method, 'threw');
  }
  if (typeof result !== 'object' || result === null) {
    return validatorFailure(method, 'malformed');
  }
  const value = result as { issues?: unknown; value?: unknown };
  const issues = value.issues;
  if (issues == null) {
    return Object.hasOwn(value, 'value')
      ? { ok: true, value: value.value }
      : validatorFailure(method, 'malformed');
  }
  if (!Array.isArray(issues) || issues.length === 0) return validatorFailure(method, 'malformed');
  const detail = describeValidationIssues(method, issues);
  return detail === null
    ? validatorFailure(method, 'malformed')
    : { ok: false, failure: { code: RPC_FAILURE.invalidArguments, detail } };
}

export function probeRpcMethod(
  edge: string,
  methods: ReadonlySet<string>,
  argument: unknown,
): RpcEnvelope<boolean> {
  if (typeof argument !== 'string') {
    return {
      ok: false,
      failure: {
        code: RPC_FAILURE.invalidArguments,
        detail: 'probe: the payload must be a method name.',
      },
    };
  }
  return methods.has(argument)
    ? { ok: true, value: true }
    : {
        ok: false,
        failure: {
          code: RPC_FAILURE.unknownMethod,
          detail: `${truncateRpcDetail(argument, 200)}: the ${edge} edge does not serve this method.`,
        },
      };
}

export function serveEdge<Facts>(
  declaration: RpcEdge,
  options: RpcServerOptions<Facts>,
): RpcServer {
  const methods: ServedMethod[] = Object.entries(declaration.methods).map(([method, decl]) => ({
    method,
    validate: decl.schema ? (v) => decl.schema!['~standard'].validate(v) : null,
  }));

  const context: HandlerContext = {
    fail: (code, detail) => new EdgeCallFailure({ code, detail }),
  };
  const channels: string[] = [];
  const methodNames = new Set<string>();

  for (const { method, validate } of methods) {
    methodNames.add(method);
    const handler = options.handlers[method];
    if (handler == null) {
      throw new EdgeTrustPolicyMissingError({
        edge: declaration.edge,
        method,
        trust: '<missing handler>',
      });
    }
    const policy = options.trust[handler.trust];
    if (policy == null) {
      throw new EdgeTrustPolicyMissingError({
        edge: declaration.edge,
        method,
        trust: handler.trust,
      });
    }
    const channel = rpcMethodChannel(declaration.edge, method);
    channels.push(channel);
    options.transport.handle(channel, async (sender, argument) => {
      if (policy.kind === 'require' && !policy.test(sender)) {
        return { ok: false, failure: { code: RPC_FAILURE.untrustedSender, detail: policy.denial } };
      }
      let admitted = argument;
      if (validate !== null) {
        const checked = await validateRpcArguments(method, validate, argument);
        if (!checked.ok) return checked;
        admitted = checked.value;
      }
      try {
        return { ok: true, value: await handler.run(admitted, sender, context) };
      } catch (error) {
        if (error instanceof EdgeCallFailure) {
          return { ok: false, failure: { code: error.code, detail: error.detail } };
        }
        return {
          ok: false,
          failure: {
            code: RPC_FAILURE.handlerFailed,
            detail: error instanceof Error ? error.message : String(error),
          },
        };
      }
    });
  }

  const probeChannel = rpcProbeChannel(declaration.edge);
  channels.push(probeChannel);
  options.transport.handle(probeChannel, async (_sender, argument) =>
    probeRpcMethod(declaration.edge, methodNames, argument),
  );

  return {
    emit(event, payload) {
      options.transport.broadcast(rpcEventChannel(declaration.edge, event), payload);
    },
    dispose() {
      for (const ch of channels) {
        options.transport.removeHandler(ch);
      }
    },
  };
}
