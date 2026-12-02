/** Shared field validators for `desktop-contracts`. */
import {
  rpcArray,
  rpcEnum,
  rpcNonBlankString,
  rpcNumber,
  rpcObject,
  rpcOptional,
  rpcString,
} from '../ipc/schema.js';

export const nonBlankString = rpcNonBlankString();
export const agentIdField = nonBlankString;
export const sessionIdField = nonBlankString;
export const agentKindField = rpcEnum('AgentKind', ['personal', 'team_bot', 'group'] as const);
export const agentModeField = rpcEnum('AgentMode', ['plan', 'execute'] as const);
export const securityPresetField = rpcEnum('SecurityPreset', [
  'auto_safe',
  'strict_ask',
  'full_auto',
] as const);
export const memoryScopeField = rpcEnum('MemoryScope', ['global', 'workspace', 'agent'] as const);
export const themePreferenceField = rpcEnum('ThemePreference', ['dark', 'light'] as const);
export const sidebarSectionField = rpcObject({
  id: rpcString(),
  name: rpcString(),
  agentIds: rpcArray(nonBlankString),
});
export const principalIdField = nonBlankString;
export const optionalNonBlank = rpcOptional(nonBlankString);
export const optionalNumber = rpcOptional(rpcNumber());
