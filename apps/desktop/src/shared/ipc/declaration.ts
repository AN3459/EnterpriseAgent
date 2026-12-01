/** Edge declaration DSL modeled on `grok-bot-client-source/src/shared/ipc/declaration.ts`. */
import { isStandardSchema, rpcObject } from './schema.js';
import type { FieldsValue, RpcFields, StandardSchema } from './schema.js';

export interface RpcMethodDeclaration<Args = unknown, Result = unknown> {
  schema: StandardSchema<Args> | null;
  /** Phantom type brand for compile-time return inference across main/renderer RPC edges. */
  readonly _resultType?: Result;
}

export type RpcMethods = Record<string, RpcMethodDeclaration<unknown, unknown>>;

export interface RpcEdge<Methods extends RpcMethods = RpcMethods> {
  kind: 'rpc-edge';
  edge: string;
  methods: Methods;
  hasEvents: boolean;
}

export class RpcMethodDeclarationError extends Error {
  constructor(field: string) {
    super(
      `rpcMethod().args: field "${field}" is not an rpc field validator; pass rpc* combinators or a Standard Schema v1 value.`,
    );
    this.name = 'RpcMethodDeclarationError';
  }
}

export interface RpcMethodBuilder<Result = unknown> {
  noArgs: RpcMethodDeclaration<null, Result>;
  args<Fields extends RpcFields>(fields: Fields): RpcMethodDeclaration<FieldsValue<Fields>, Result>;
  args<Value>(schema: StandardSchema<Value>): RpcMethodDeclaration<Value, Result>;
}

export function rpcMethod<Result = unknown>(): RpcMethodBuilder<Result> {
  return {
    noArgs: { schema: null },
    args: (input: StandardSchema<unknown> | RpcFields): RpcMethodDeclaration<unknown, Result> => {
      if (isStandardSchema(input)) return { schema: input };
      for (const [name, field] of Object.entries(input)) {
        if (typeof field?.check !== 'function') throw new RpcMethodDeclarationError(name);
      }
      return { schema: rpcObject(input) };
    },
  } as RpcMethodBuilder<Result>;
}

export function declareRpcEdge<Methods extends RpcMethods>(
  edge: string,
  declaration: { methods: Methods; hasEvents?: boolean },
): RpcEdge<Methods> {
  return Object.freeze({
    kind: 'rpc-edge',
    edge,
    methods: declaration.methods,
    hasEvents: declaration.hasEvents === true,
  });
}
