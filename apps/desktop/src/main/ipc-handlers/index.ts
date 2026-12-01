import type { ServedHandler } from '../../shared/ipc/server.js';
import type { AppSenderFacts } from '../ipc/sender-trust.js';
import { createAccountHandlers } from './account.js';
import { createBotHandlers } from './bots.js';
import { createIntegrationHandlers } from './integrations.js';
import { createShellHandlers } from './shell.js';
import type { MainHandlerHost } from './types.js';

export function buildMainEdgeHandlers(
  host: MainHandlerHost,
): Record<string, ServedHandler<AppSenderFacts>> {
  const raw = {
    ...createShellHandlers(host),
    ...createBotHandlers(host),
    ...createAccountHandlers(host),
    ...createIntegrationHandlers(host),
  };

  const out: Record<string, ServedHandler<AppSenderFacts>> = {};
  for (const [method, fn] of Object.entries(raw)) {
    out[method] = {
      trust: 'appWindow',
      run: (args) => (fn as (arg: unknown) => unknown)(args),
    };
  }
  return out;
}
