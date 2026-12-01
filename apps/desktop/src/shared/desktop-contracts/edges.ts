/** Declares the canonical `main` RPC edge served by Electron Main to the Renderer. */
import { declareRpcEdge } from '../ipc/declaration.js';
import type { RpcClient } from '../ipc/client.js';
import { createAccountMethods } from './account.js';
import { createBotMethods } from './bots.js';
import { createIntegrationMethods } from './integrations.js';
import { createShellMethods } from './shell.js';

export function createMainDeclaration() {
  return declareRpcEdge('main', {
    methods: {
      ...createShellMethods(),
      ...createBotMethods(),
      ...createAccountMethods(),
      ...createIntegrationMethods(),
    },
    hasEvents: true,
  });
}

export const mainEdgeDeclaration = createMainDeclaration();
export type MainDeclaration = typeof mainEdgeDeclaration;
export type MainMethods = MainDeclaration['methods'];
export type MainRpcClient = RpcClient<MainMethods>;

export type MainArguments<Method extends keyof MainMethods> =
  MainMethods[Method] extends import('../ipc/declaration.js').RpcMethodDeclaration<
    infer Args,
    unknown
  >
    ? Args
    : never;

export type MainReturn<Method extends keyof MainMethods> =
  MainMethods[Method] extends import('../ipc/declaration.js').RpcMethodDeclaration<
    unknown,
    infer Result
  >
    ? Result
    : never;
