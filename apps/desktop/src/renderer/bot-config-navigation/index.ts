import type { AgentProfile, PrincipalRecord, SystemRole } from '../../shared/ea-types.js';
import type { BotConfigurationTab } from '../../shared/link-registry/index.js';
import { translate } from '../../shared/i18n/index.js';
import type { Locale, MessageKey } from '../../shared/i18n/index.js';
import { getActiveLocale } from '../i18n/index.js';

export type { BotConfigurationTab };

/**
 * Pure RBAC & navigation policy helpers matching Grok Bot's `team-bot-overview` & `bot-config-navigation`,
 * extended with 3-tier enterprise roles (`system_admin` > `team_bot_admin` > `member`).
 */
export function resolveSystemRole(
  principalOrRole?: Pick<PrincipalRecord, 'system_role'> | SystemRole | null,
): SystemRole {
  if (!principalOrRole) return 'member';
  if (typeof principalOrRole === 'string') return principalOrRole;
  return principalOrRole.system_role ?? 'member';
}

export function getSystemRoleLabel(
  principalOrRole?: Pick<PrincipalRecord, 'system_role'> | SystemRole | null,
  locale: Locale = getActiveLocale(),
): string {
  const role = resolveSystemRole(principalOrRole);
  return translate(locale, `roles.${role}` as const);
}

export function canConfigureSystem(
  principal?: Pick<PrincipalRecord, 'system_role'> | null,
): boolean {
  return resolveSystemRole(principal) === 'system_admin';
}

export function canCreateTeamBot(principal?: Pick<PrincipalRecord, 'system_role'> | null): boolean {
  const role = resolveSystemRole(principal);
  return role === 'system_admin' || role === 'team_bot_admin';
}

export function canManageTeamBot(
  agent: Pick<AgentProfile, 'kind' | 'owner_id' | 'managers'> | null | undefined,
  principal: Pick<PrincipalRecord, 'id' | 'system_role'> | null | undefined,
): boolean {
  if (!agent || !principal) return false;
  const role = resolveSystemRole(principal);
  if (role === 'system_admin') return true;
  if (agent.kind === 'team_bot') {
    return (
      role === 'team_bot_admin' ||
      agent.owner_id === principal.id ||
      agent.managers.includes(principal.id)
    );
  }
  if (agent.kind === 'group') {
    return (
      role === 'team_bot_admin' ||
      agent.owner_id === principal.id ||
      agent.managers.includes(principal.id)
    );
  }
  return agent.owner_id === principal.id;
}

export function canManageSkills(
  principal: Pick<PrincipalRecord, 'id' | 'system_role'> | null | undefined,
  agents: readonly Pick<AgentProfile, 'kind' | 'owner_id' | 'managers'>[] = [],
): boolean {
  if (!principal) return false;
  const role = resolveSystemRole(principal);
  if (role === 'system_admin' || role === 'team_bot_admin') return true;
  return agents.some(
    (a) =>
      a.kind === 'team_bot' && (a.owner_id === principal.id || a.managers.includes(principal.id)),
  );
}

export function canManageAgentProfile(
  agent: Pick<AgentProfile, 'owner_id' | 'managers'> | null | undefined,
  principalId: string,
): boolean {
  if (!agent) return false;
  return agent.owner_id === principalId || agent.managers.includes(principalId);
}

export function canApproveAgentAction(
  agent: Pick<AgentProfile, 'kind' | 'owner_id' | 'managers' | 'approver_ids'> | null | undefined,
  principalId: string,
): boolean {
  if (!agent) return true;
  if (agent.kind === 'personal') return agent.owner_id === principalId;
  if (agent.approver_ids.length === 0) return canManageAgentProfile(agent, principalId);
  return (
    agent.owner_id === principalId ||
    agent.managers.includes(principalId) ||
    agent.approver_ids.includes(principalId)
  );
}

export function canCreateAgentRoutine(
  agent:
    | Pick<AgentProfile, 'kind' | 'owner_id' | 'managers' | 'allow_collaborator_routines'>
    | null
    | undefined,
  principalId: string,
): boolean {
  if (!agent) return false;
  if (agent.kind === 'personal') return agent.owner_id === principalId;
  return agent.allow_collaborator_routines || canManageAgentProfile(agent, principalId);
}

export const BOT_CONFIG_TABS: readonly { id: BotConfigurationTab; labelKey: MessageKey }[] = [
  { id: 'overview', labelKey: 'botConfig.tabs.teamRuntime' },
  { id: 'tools', labelKey: 'botConfig.tabs.toolsAndPermissions' },
  { id: 'connectors', labelKey: 'botConfig.tabs.connectors' },
  { id: 'automations', labelKey: 'botConfig.tabs.automations' },
  { id: 'skills', labelKey: 'botConfig.tabs.skillsConfig' },
  { id: 'secrets', labelKey: 'botConfig.tabs.secrets' },
  { id: 'access', labelKey: 'botConfig.tabs.access' },
  { id: 'channels', labelKey: 'botConfig.tabs.channels' },
];
