/** Bot governance, secrets vault, memories & sidebar pin RPC contracts modeled on `bots.ts`. */
import { rpcMethod } from '../ipc/declaration.js';
import { rpcArray, rpcBoolean, rpcNullable, rpcOptional, rpcString } from '../ipc/schema.js';
import type {
  AgentProfile,
  BotSecretView,
  MemoryRecord,
  SessionMeta,
  SidebarSectionConfig,
} from '../ea-types.js';
import {
  agentIdField,
  agentKindField,
  agentModeField,
  mcpInheritanceField,
  memoryScopeField,
  nonBlankString,
  securityPresetField,
  sidebarSectionField,
} from './fields.js';

export function createBotMethods() {
  return {
    listGrokBotAgents: rpcMethod<AgentProfile[]>().noArgs,
    createGrokBotAgent: rpcMethod<AgentProfile>().args({
      kind: agentKindField,
      name: nonBlankString,
      handle: rpcOptional(rpcNullable(rpcString())),
      description: rpcOptional(rpcString()),
      instructions: rpcOptional(rpcString()),
      avatar_shape: rpcOptional(rpcString()),
      avatar_color: rpcOptional(rpcString()),
      default_mode: rpcOptional(agentModeField),
      default_security: rpcOptional(securityPresetField),
      isolate_worktree: rpcOptional(rpcBoolean()),
      service_account_label: rpcOptional(rpcNullable(rpcString())),
      skill_names: rpcOptional(rpcArray(nonBlankString)),
      mcp_server_ids: rpcOptional(rpcArray(nonBlankString)),
      mcp_inheritance: rpcOptional(mcpInheritanceField),
      allow_bot_collaboration: rpcOptional(rpcBoolean()),
      allow_collaborator_routines: rpcOptional(rpcBoolean()),
      approver_ids: rpcOptional(rpcArray(nonBlankString)),
      suggested_prompts: rpcOptional(rpcArray(rpcString())),
    }),
    updateGrokBotAgent: rpcMethod<AgentProfile>().args({
      agentId: agentIdField,
      name: rpcOptional(rpcString()),
      handle: rpcOptional(rpcString()),
      description: rpcOptional(rpcString()),
      instructions: rpcOptional(rpcString()),
      avatar_shape: rpcOptional(rpcString()),
      avatar_color: rpcOptional(rpcString()),
      managers: rpcOptional(rpcArray(nonBlankString)),
      published: rpcOptional(rpcBoolean()),
      default_mode: rpcOptional(agentModeField),
      default_security: rpcOptional(securityPresetField),
      isolate_worktree: rpcOptional(rpcBoolean()),
      service_account_label: rpcOptional(rpcString()),
      skill_names: rpcOptional(rpcArray(nonBlankString)),
      mcp_server_ids: rpcOptional(rpcArray(nonBlankString)),
      mcp_inheritance: rpcOptional(mcpInheritanceField),
      allow_bot_collaboration: rpcOptional(rpcBoolean()),
      allow_collaborator_routines: rpcOptional(rpcBoolean()),
      approver_ids: rpcOptional(rpcArray(nonBlankString)),
      suggested_prompts: rpcOptional(rpcArray(rpcString())),
    }),
    deleteGrokBotAgent: rpcMethod<{ deleted: boolean }>().args({
      agentId: agentIdField,
    }),
    publishGrokBotAgent: rpcMethod<AgentProfile>().args({
      agentId: agentIdField,
    }),
    unpublishGrokBotAgent: rpcMethod<AgentProfile>().args({
      agentId: agentIdField,
    }),
    cloneGrokBotAgentToTeam: rpcMethod<AgentProfile>().args({
      agentId: agentIdField,
    }),
    listGrokBotAgentSessions: rpcMethod<SessionMeta[]>().args({
      agentId: rpcOptional(agentIdField),
    }),
    listGrokBotSecrets: rpcMethod<BotSecretView[]>().args({
      agentId: agentIdField,
    }),
    putGrokBotSecret: rpcMethod<BotSecretView>().args({
      agentId: agentIdField,
      name: nonBlankString,
      description: rpcOptional(rpcString()),
      target_host: nonBlankString,
      header_name: nonBlankString,
      value: nonBlankString,
    }),
    deleteGrokBotSecret: rpcMethod<{ deleted: boolean }>().args({
      agentId: agentIdField,
      name: nonBlankString,
    }),
    listGrokBotMemories: rpcMethod<MemoryRecord[]>().args({
      agentId: rpcOptional(agentIdField),
      workspace_cwd: rpcOptional(rpcString()),
      q: rpcOptional(rpcString()),
    }),
    upsertGrokBotMemory: rpcMethod<MemoryRecord>().args({
      scope: memoryScopeField,
      workspace_cwd: rpcOptional(rpcNullable(rpcString())),
      agent_id: rpcOptional(rpcNullable(rpcString())),
      key: nonBlankString,
      content: nonBlankString,
      tags: rpcOptional(rpcArray(rpcString())),
    }),
    deleteGrokBotMemory: rpcMethod<{ deleted: boolean }>().args({
      memoryId: nonBlankString,
    }),
    promoteGrokBotMemoriesToTeam: rpcMethod<MemoryRecord>().args({
      memoryId: nonBlankString,
      targetAgentId: agentIdField,
    }),
    getHostPinnedAgents: rpcMethod<string[]>().noArgs,
    setHostPinnedAgents: rpcMethod<string[]>().args({
      pinnedAgentIds: rpcArray(agentIdField),
    }),
    getHostSidebarSections: rpcMethod<SidebarSectionConfig[]>().noArgs,
    setHostSidebarSections: rpcMethod<SidebarSectionConfig[]>().args({
      sections: rpcArray(sidebarSectionField),
    }),
    createGrokBotGroup: rpcMethod<AgentProfile>().args({
      name: nonBlankString,
      description: rpcOptional(rpcString()),
      member_agent_ids: rpcArray(agentIdField),
      primary_agent_id: rpcOptional(rpcNullable(agentIdField)),
      human_member_ids: rpcOptional(rpcArray(nonBlankString)),
      default_mode: rpcOptional(agentModeField),
      default_security: rpcOptional(securityPresetField),
      avatar_color: rpcOptional(rpcString()),
    }),
    updateGrokBotGroupMembers: rpcMethod<AgentProfile>().args({
      groupId: agentIdField,
      member_agent_ids: rpcArray(agentIdField),
      primary_agent_id: rpcOptional(rpcNullable(agentIdField)),
      human_member_ids: rpcOptional(rpcArray(nonBlankString)),
    }),
  };
}

export type BotMethods = ReturnType<typeof createBotMethods>;
