import type { AgentProfile } from '../../shared/ea-types.js';
import type { BotConfigurationTab } from '../../shared/link-registry/index.js';

export type { BotConfigurationTab };

/**
 * Pure RBAC & navigation policy helpers matching Grok Bot's `team-bot-overview` & `bot-config-navigation`.
 */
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

export const BOT_CONFIG_TABS: readonly { id: BotConfigurationTab; label: string }[] = [
  { id: 'overview', label: 'Overview' },
  { id: 'skills', label: 'Skills' },
  { id: 'memories', label: 'Memories' },
  { id: 'automations', label: 'Automations' },
  { id: 'secrets', label: 'Secrets' },
  { id: 'access', label: 'Access' },
  { id: 'checkpoints', label: 'Diff / Git' },
];
