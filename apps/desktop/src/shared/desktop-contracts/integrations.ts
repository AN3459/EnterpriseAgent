/** Global MCP Connectors, SKILL.md Playbooks, Hooks & Sentinel Audit RPC contracts. */
import { rpcMethod } from '../ipc/declaration.js';
import {
  rpcArray,
  rpcBoolean,
  rpcLiteral,
  rpcNullable,
  rpcNumber,
  rpcObject,
  rpcOptional,
  rpcRecord,
  rpcString,
  rpcUnion,
} from '../ipc/schema.js';
import type {
  AuditRecord,
  HookRuleRecord,
  McpDoctorReport,
  McpServerStatus,
  SkillDocument,
  SkillRecord,
} from '../ea-types.js';
import { nonBlankString } from './fields.js';

export const externalMcpSpecField = rpcUnion(
  rpcObject({
    transport: rpcLiteral('stdio'),
    command: nonBlankString,
    args: rpcArray(rpcString()),
    env: rpcRecord(rpcString()),
  }),
  rpcObject({
    transport: rpcLiteral('http'),
    url: nonBlankString,
    headers: rpcRecord(rpcString()),
  }),
);

export function createIntegrationMethods() {
  return {
    listMcpServers: rpcMethod<McpServerStatus[]>().noArgs,
    upsertMcpServer: rpcMethod<McpServerStatus>().args({
      id: rpcOptional(rpcNullable(rpcString())),
      name: nonBlankString,
      enabled: rpcBoolean(),
      spec: externalMcpSpecField,
    }),
    deleteMcpServer: rpcMethod<{ deleted: boolean }>().args({
      serverId: nonBlankString,
    }),
    refreshMcpServer: rpcMethod<McpServerStatus>().args({
      serverId: nonBlankString,
    }),
    doctorMcpServer: rpcMethod<McpDoctorReport>().args({
      serverId: nonBlankString,
    }),
    listSkillsCatalog: rpcMethod<SkillRecord[]>().args({
      workspace_cwd: rpcOptional(rpcString()),
    }),
    previewSkillDocument: rpcMethod<SkillDocument>().args({
      filename: nonBlankString,
      content: rpcString(),
    }),
    saveSkillDocument: rpcMethod<SkillRecord | { error: 'conflict' }>().args({
      name: nonBlankString,
      title: rpcOptional(rpcString()),
      description: rpcString(),
      instructions: nonBlankString,
      version: rpcOptional(rpcNullable(rpcString())),
      allowed_job_codes: rpcOptional(rpcArray(nonBlankString)),
      required_tools: rpcOptional(rpcArray(nonBlankString)),
      create_only: rpcOptional(rpcBoolean()),
    }),
    deleteSkillDocument: rpcMethod<{ deleted: boolean }>().args({
      name: nonBlankString,
    }),
    revokeSkillDocument: rpcMethod<{ revoked: boolean; name: string }>().args({
      name: nonBlankString,
    }),
    restoreSkillDocument: rpcMethod<{ restored: boolean; name: string }>().args({
      name: nonBlankString,
    }),
    listLifecycleHooks: rpcMethod<HookRuleRecord[]>().noArgs,
    createLifecycleHook: rpcMethod<HookRuleRecord>().args({
      name: nonBlankString,
      event: nonBlankString,
      tool_matcher: rpcOptional(rpcNullable(rpcString())),
      command: rpcOptional(rpcNullable(rpcString())),
      webhook_url: rpcOptional(rpcNullable(rpcString())),
      enabled: rpcBoolean(),
    }),
    deleteLifecycleHook: rpcMethod<{ deleted: boolean }>().args({
      hookId: nonBlankString,
    }),
    listSentinelAudit: rpcMethod<AuditRecord[]>().args({
      session_id: rpcOptional(rpcString()),
      limit: rpcOptional(rpcNumber()),
    }),
  };
}

export type IntegrationMethods = ReturnType<typeof createIntegrationMethods>;
