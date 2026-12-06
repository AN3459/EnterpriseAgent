/** Shared field validators for `desktop-contracts`. */
import {
  rpcArray,
  rpcEnum,
  rpcNonBlankString,
  rpcNumber,
  rpcObject,
  rpcOptional,
  rpcString,
  rpcUnion,
} from '../ipc/schema.js';
import { SUPPORTED_LOCALES } from '../i18n/index.js';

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
export const systemRoleField = rpcEnum('SystemRole', [
  'system_admin',
  'team_bot_admin',
  'member',
] as const);
export const mcpInheritanceField = rpcUnion(
  rpcObject({ mode: rpcEnum('McpModeAll', ['all'] as const) }),
  rpcObject({ mode: rpcEnum('McpModeNone', ['none'] as const) }),
  rpcObject({
    mode: rpcEnum('McpModeNamed', ['named'] as const),
    servers: rpcArray(rpcString()),
  }),
  rpcObject({
    mode: rpcEnum('McpModeExcept', ['except'] as const),
    servers: rpcArray(rpcString()),
  }),
);
export const memoryScopeField = rpcEnum('MemoryScope', ['global', 'workspace', 'agent', 'user'] as const);
export const memoryTierField = rpcEnum('MemoryTier', ['profile', 'log', 'journal'] as const);
export const themePreferenceField = rpcEnum('ThemePreference', ['dark', 'light'] as const);
export const localePreferenceField = rpcEnum('Locale', SUPPORTED_LOCALES);
export const sidebarSectionField = rpcObject({
  id: rpcString(),
  name: rpcString(),
  agentIds: rpcArray(nonBlankString),
});
export const principalIdField = nonBlankString;
export const optionalNonBlank = rpcOptional(nonBlankString);
export const optionalNumber = rpcOptional(rpcNumber());
