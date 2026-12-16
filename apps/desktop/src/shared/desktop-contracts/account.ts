/** Enterprise Principal directory & Daemon provider configuration contracts. */
import type { DaemonEndpointProbe, DaemonEndpointSettings } from '../daemon-endpoint.js';
import { rpcMethod } from '../ipc/declaration.js';
import {
  rpcArray,
  rpcBoolean,
  rpcEnum,
  rpcNullable,
  rpcNumber,
  rpcObject,
  rpcOptional,
  rpcString,
} from '../ipc/schema.js';
import type {
  AdminOpsOverview,
  AdminSystemOverview,
  AgentProfile,
  AuthSessionInfo,
  BulkImportUsersResult,
  DaemonDrainResult,
  DaemonReadiness,
  DepartmentConnectorBinding,
  DepartmentConnectorGrant,
  DepartmentConnectorTestResult,
  DepartmentDelegationRule,
  DepartmentMigrationPreview,
  DepartmentServiceIdentity,
  DepartmentView,
  EmployeeSheetResult,
  DaemonConfig,
  PrincipalRecord,
} from '../ea-types.js';
import { agentIdField, nonBlankString, securityPresetField, systemRoleField } from './fields.js';

const providerConfigField = rpcObject({
  kind: rpcEnum('ProviderKind', ['deep_seek', 'open_ai_compat', 'mock'] as const),
  base_url: rpcString(),
  api_key: rpcOptional(rpcNullable(rpcString())),
  model: nonBlankString,
  context_window: rpcNumber(),
  max_output_tokens: rpcNumber(),
  temperature: rpcOptional(rpcNullable(rpcNumber())),
});

export function createAccountMethods() {
  return {
    loginWithEmployeeId: rpcMethod<AuthSessionInfo>().args({
      employee_id: nonBlankString,
      password: nonBlankString,
      remember_me: rpcOptional(rpcBoolean()),
    }),
    getCurrentAuthSession: rpcMethod<AuthSessionInfo | null>().noArgs,
    updateMyProfile: rpcMethod<PrincipalRecord>().args({
      email: rpcOptional(rpcString()),
      display_name: rpcOptional(rpcString()),
      location: rpcOptional(rpcString()),
    }),
    changeMyPassword: rpcMethod<{ ok: boolean; revoked_other_sessions: number }>().args({
      current_password: nonBlankString,
      new_password: nonBlankString,
    }),
    pickAndParseEmployeeSheet: rpcMethod<EmployeeSheetResult | null>().noArgs,
    parseDroppedEmployeeSheet: rpcMethod<EmployeeSheetResult>().args({
      filename: nonBlankString,
      base64: nonBlankString,
    }),
    saveEmployeeImportTemplate: rpcMethod<{ saved: boolean }>().noArgs,
    bulkImportEnterprisePrincipals: rpcMethod<BulkImportUsersResult>().args({
      rows: rpcArray(rpcObject({
        row_number: rpcNumber(),
        id: rpcOptional(rpcString()),
        employee_id: nonBlankString,
        display_name: nonBlankString,
        email: rpcOptional(rpcString()),
        department: rpcOptional(rpcString()),
        role_title: rpcOptional(rpcString()),
        location: rpcOptional(rpcString()),
        manager_name: rpcOptional(rpcString()),
        system_role: rpcOptional(systemRoleField),
        password: rpcOptional(rpcString()),
      })),
      on_conflict: rpcEnum('BulkUserConflictMode', ['skip', 'update'] as const),
      default_password: rpcOptional(rpcString()),
    }),
    logoutAuthSession: rpcMethod<{ ok: boolean }>().noArgs,
    getActivePrincipal: rpcMethod<string>().noArgs,
    setActivePrincipal: rpcMethod<string>().args({
      principalId: nonBlankString,
    }),
    listEnterprisePrincipals: rpcMethod<PrincipalRecord[]>().noArgs,
    upsertEnterprisePrincipal: rpcMethod<PrincipalRecord>().args({
      id: nonBlankString,
      employee_id: rpcOptional(rpcString()),
      display_name: nonBlankString,
      email: rpcString(),
      role_title: rpcString(),
      department: rpcOptional(rpcString()),
      location: rpcOptional(rpcString()),
      manager_name: rpcOptional(rpcString()),
      system_role: rpcOptional(systemRoleField),
      password: rpcOptional(rpcString()),
    }),
    deleteEnterprisePrincipal: rpcMethod<{ deleted: boolean }>().args({
      principalId: nonBlankString,
    }),
    getAdminSystemOverview: rpcMethod<AdminSystemOverview>().noArgs,
    getAdminOpsOverview: rpcMethod<AdminOpsOverview>().noArgs,
    listDepartments: rpcMethod<DepartmentView[]>().noArgs,
    createDepartment: rpcMethod<DepartmentView>().args({
      name: nonBlankString,
      owner_principal_id: nonBlankString,
    }),
    patchDepartment: rpcMethod<DepartmentView>().args({
      departmentId: nonBlankString,
      expected_revision: rpcNumber(),
      name: rpcOptional(rpcString()),
      status: rpcOptional(rpcString()),
    }),
    setDepartmentLeader: rpcMethod<DepartmentView>().args({
      departmentId: nonBlankString,
      expected_revision: rpcNumber(),
      agent_id: agentIdField,
      reason: nonBlankString,
    }),
    putDepartmentMember: rpcMethod<DepartmentView>().args({
      departmentId: nonBlankString,
      principalId: nonBlankString,
      expected_revision: rpcNumber(),
      role: nonBlankString,
      active: rpcBoolean(),
      is_primary: rpcOptional(rpcBoolean()),
    }),
    bindDepartmentBot: rpcMethod<DepartmentView>().args({
      departmentId: nonBlankString,
      agentId: agentIdField,
      expected_revision: rpcNumber(),
      job_code: nonBlankString,
    }),
    getDepartment: rpcMethod<DepartmentView>().args({
      departmentId: nonBlankString,
    }),
    getDepartmentMigrationPreview: rpcMethod<DepartmentMigrationPreview>().noArgs,
    retireAgent: rpcMethod<DepartmentView>().args({
      agentId: agentIdField,
      department_id: nonBlankString,
      expected_revision: rpcNumber(),
      reason: nonBlankString,
    }),
    listDepartmentIdentities: rpcMethod<DepartmentServiceIdentity[]>().args({
      departmentId: nonBlankString,
    }),
    createDepartmentIdentity: rpcMethod<{ identity_id: string }>().args({
      departmentId: nonBlankString,
      provider: nonBlankString,
      external_ref: nonBlankString,
      display_label: nonBlankString,
      default_mailbox: rpcOptional(rpcBoolean()),
    }),
    disableDepartmentIdentity: rpcMethod<{ disabled: boolean }>().args({
      departmentId: nonBlankString,
      identityId: nonBlankString,
    }),
    listDepartmentConnectors: rpcMethod<DepartmentConnectorBinding[]>().args({
      departmentId: nonBlankString,
    }),
    bindDepartmentConnector: rpcMethod<{ connector_id: string }>().args({
      departmentId: nonBlankString,
      identity_id: nonBlankString,
      mcp_server_id: nonBlankString,
      ceiling: rpcArray(rpcObject({
        action: nonBlankString,
        resource: nonBlankString,
        may_write: rpcBoolean(),
      })),
    }),
    testDepartmentConnector: rpcMethod<DepartmentConnectorTestResult>().args({
      departmentId: nonBlankString,
      connectorId: nonBlankString,
    }),
    listConnectorGrants: rpcMethod<DepartmentConnectorGrant[]>().args({
      departmentId: nonBlankString,
      connectorId: nonBlankString,
    }),
    createConnectorGrant: rpcMethod<{ grant_id: string }>().args({
      departmentId: nonBlankString,
      connectorId: nonBlankString,
      agent_id: agentIdField,
      action: nonBlankString,
      resource: nonBlankString,
      expires_at_ms: rpcNumber(),
      leader_only: rpcOptional(rpcBoolean()),
    }),
    revokeConnectorGrant: rpcMethod<{ revoked: boolean }>().args({
      departmentId: nonBlankString,
      connectorId: nonBlankString,
      grantId: nonBlankString,
    }),
    listDepartmentDelegations: rpcMethod<DepartmentDelegationRule[]>().args({
      departmentId: nonBlankString,
    }),
    createDepartmentDelegation: rpcMethod<{ delegation_id: string }>().args({
      departmentId: nonBlankString,
      grant_id: nonBlankString,
      principal_id: nonBlankString,
      task_id: nonBlankString,
      trigger_source: rpcEnum('DelegationTriggerSource', ['routine', 'delegation'] as const),
      expires_at_ms: rpcNumber(),
    }),
    revokeDepartmentDelegation: rpcMethod<{ revoked: boolean }>().args({
      departmentId: nonBlankString,
      delegationId: nonBlankString,
    }),
    getDaemonReadiness: rpcMethod<DaemonReadiness>().noArgs,
    setDaemonDrain: rpcMethod<DaemonDrainResult>().args({
      draining: rpcBoolean(),
    }),
    patchUserRoleAndProfile: rpcMethod<PrincipalRecord>().args({
      userId: nonBlankString,
      system_role: rpcOptional(systemRoleField),
      display_name: rpcOptional(rpcString()),
      role_title: rpcOptional(rpcString()),
      department: rpcOptional(rpcString()),
      email: rpcOptional(rpcString()),
      location: rpcOptional(rpcString()),
      reset_password: rpcOptional(rpcString()),
    }),
    putUserAssignments: rpcMethod<AdminSystemOverview>().args({
      userId: nonBlankString,
      managed_bot_ids: rpcOptional(rpcArray(nonBlankString)),
      joined_group_ids: rpcOptional(rpcArray(nonBlankString)),
      managed_group_ids: rpcOptional(rpcArray(nonBlankString)),
      approver_agent_ids: rpcOptional(rpcArray(nonBlankString)),
    }),
    transferAgentOwner: rpcMethod<AgentProfile>().args({
      agentId: agentIdField,
      newOwnerId: nonBlankString,
      keepPreviousAsManager: rpcOptional(rpcBoolean()),
    }),
    getEndpointSettings: rpcMethod<DaemonEndpointSettings>().noArgs,
    testDaemonEndpoint: rpcMethod<DaemonEndpointProbe>().args({
      daemonUrl: nonBlankString,
      authToken: rpcOptional(rpcString()),
    }),
    setEndpointSettings: rpcMethod<DaemonEndpointSettings & { serverChanged: boolean }>().args({
      daemonUrl: nonBlankString,
      authToken: rpcString(),
    }),
    getDaemonConfig: rpcMethod<DaemonConfig>().noArgs,
    updateDaemonConfig: rpcMethod<DaemonConfig>().args({
      desktop:rpcOptional(rpcObject({enabled:rpcBoolean(),host_pool:rpcString()})),
      browser:rpcOptional(rpcObject({enabled:rpcBoolean(),slots:rpcNumber()})),
      enterprise: rpcOptional(rpcObject({
        mode: rpcEnum('DeploymentMode', ['legacy', 'enterprise'] as const),
        personal_agent_enabled: rpcBoolean(),
        personal_routines_enabled: rpcBoolean(),
        personal_connectors_enabled: rpcBoolean(),
        team_bot_enabled: rpcBoolean(),
        group_chat_enabled: rpcBoolean(),
        group_boro_enabled: rpcBoolean(),
        cloud_fallback_enabled: rpcBoolean(),
      })),
      inference: rpcOptional(rpcObject({
        max_in_flight: rpcNumber(),
        max_heavy_tasks_per_user: rpcNumber(),
        max_subagents_per_task: rpcNumber(),
        interactive_context_tokens: rpcNumber(),
        task_context_tokens: rpcNumber(),
        interactive_output_tokens: rpcNumber(),
        task_output_tokens: rpcNumber(),
        max_pending: rpcNumber(),
        background_idle_only: rpcBoolean(),
        mac_studio_preset: rpcOptional(providerConfigField),
      })),
      provider: providerConfigField,
      security: securityPresetField,
      allowed_egress_hosts: rpcArray(rpcString()),
      allow_private_egress_ips: rpcBoolean(),
      notification_webhook_url: rpcOptional(rpcNullable(rpcString())),
      workspace_roots: rpcOptional(rpcArray(rpcString())),
    }),
  };
}

export type AccountMethods = ReturnType<typeof createAccountMethods>;
