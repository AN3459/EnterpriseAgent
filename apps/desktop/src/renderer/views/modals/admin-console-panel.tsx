import React from 'react';
import { DesktopPanel, RestrictedRules } from '../../components/desktop-controls.js';
import type {
  AdminOpsOverview,
  AdminSystemOverview,
  AdminUserSummary,
  AgentProfile,
  DepartmentConnectorBinding,
  DepartmentConnectorGrant,
  DepartmentConnectorTestResult,
  DepartmentDelegationRule,
  DepartmentMigrationPreview,
  DepartmentServiceIdentity,
  DepartmentToolProfilesView,
  DepartmentView,
  DepartmentProjectView,
  LegacyWorkspaceMigrationPreview,
  LegacyWorkspaceMigrationResult,
  PrincipalRecord,
  ProjectRootEntry,
  SystemRole,
  ToolEnvMigrationPreview,
  ToolProfileRevision,
  BotCollabPolicyView,
  WorkflowDefinitionRecord,
  WorkflowRunRecord,
  MaintenanceItemRecord,
} from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { useI18n } from '../../i18n/index.js';
import {
  CardField,
  IconButton,
  PasswordField,
  SearchField,
  SegmentedControl,
  ToolPolicyEditor,
} from '../../components/index.js';
import { canConfigureSystem, canCreateTeamBot } from '../../bot-config-navigation/index.js';
import { BulkUserImportDialog } from './bulk-user-import-dialog.js';
import { profileSaveError } from './profile-save-error.js';

type Tab = 'users' | 'bots' | 'groups' | 'departments' | 'ops' | 'devices';

const PROFILE_FIELDS = [
  ['display_name', 'adminConsole.adminDisplayName'],
  ['email', 'adminConsole.adminEmail'],
  ['department', 'adminConsole.adminDepartment'],
  ['role_title', 'adminConsole.adminRoleTitle'],
  ['location', 'adminConsole.adminLocation'],
] as const;

type ProfileEditor = {
  userId: string;
  values: Pick<PrincipalRecord, (typeof PROFILE_FIELDS)[number][0]>;
  error?: string;
};

const EMPTY_NEW_USER = {
  id: '',
  employee_id: '',
  display_name: '',
  email: '',
  department: '',
  role_title: '',
  system_role: 'member' as SystemRole,
  password: '',
};

export const roleLabel = (role: SystemRole, t: ReturnType<typeof useI18n>['t']): string => {
  if (role === 'system_admin') return t('adminConsole.adminSystemAdmin');
  if (role === 'team_bot_admin') return t('adminConsole.adminTeamBotAdmin');
  return t('adminConsole.adminMember');
};

export const visibilityLabel = (
  visibility: AgentProfile['visibility'],
  t: ReturnType<typeof useI18n>['t'],
): string => {
  if (visibility === 'restricted') return t('adminConsole.adminRestricted');
  if (visibility === 'private') return t('adminConsole.adminPrivate');
  if (visibility === 'department') return t('adminConsole.adminDepartmentScope');
  return t('adminConsole.adminPublic');
};

export const AdminConsolePanel: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t, locale } = useI18n();
  const labels: Record<string,string> = {
    running: t('peers.running'), waiting_approval: t('peers.waitingApproval'),
    completed: t('usage.completed'), failed: t('usage.failed'), none: t('details.none'),
    cancelled: t('stageF.cancelled'),
    queued: t('stageF.queued'),
    needs_review: t('stageF.needs_review'),
    budget_exceeded: t('stageF.budget_exceeded'),
    present: t('stageF.present'),
    restricted: t('stageF.restricted'),
    healthy: t('stageF.healthy'),
    medium: t('stageF.medium'),
    open: t('stageF.open'),
    dependency_advisory: t('stageF.dependency_advisory'),
    checked: t('stageF.checked'),
  };
  const label = (code: string) => labels[code] ?? code;

  const [overview, setOverview] = React.useState<AdminSystemOverview | null>(null);
  const [departments, setDepartments] = React.useState<DepartmentView[]>(() => state.departments ?? []);
  const [opsOverview, setOpsOverview] = React.useState<AdminOpsOverview | null>(
    () => state.adminOpsOverview ?? null,
  );
  const principal = state.authSession?.principal;
  const systemAdmin = canConfigureSystem(principal);
  const canCreate = canCreateTeamBot(principal);
  const isDeptAdmin = React.useMemo(
    () =>
      Boolean(
        principal &&
          departments.some(
            (d) =>
              d.status === 'active' &&
              (d.can_manage ||
                d.owner_principal_id === principal.id ||
                d.members.some(
                  (m) => m.principal_id === principal.id && m.role === 'admin',
                )),
          ),
      ),
    [departments, principal],
  );
  const [selectedTab, setTab] = React.useState<Tab>(() => (systemAdmin ? 'users' : 'departments'));
  const tab: Tab = systemAdmin
    ? selectedTab
    : isDeptAdmin
      ? selectedTab === 'devices' || selectedTab === 'ops' || selectedTab === 'bots' || selectedTab === 'departments'
        ? selectedTab
        : 'departments'
      : 'bots';
  const [showImport, setShowImport] = React.useState(false);
  const [botQuery, setBotQuery] = React.useState('');
  const [profileEditor, setProfileEditor] = React.useState<ProfileEditor | null>(null);
  const [query, setQuery] = React.useState('');
  const [roleFilter, setRoleFilter] = React.useState<'all' | SystemRole>('all');
  const [editingUserId, setEditingUserId] = React.useState<string | null>(null);
  const [draft, setDraft] = React.useState<{
    managedBots: Set<string>;
    joinedGroups: Set<string>;
    managedGroups: Set<string>;
    approvers: Set<string>;
    password: string;
  } | null>(null);
  const [saving, setSaving] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);
  const [saved, setSaved] = React.useState<
    { kind: 'profile'; userId: string } | { kind: 'assignments' } | null
  >(null);
  const [newUser, setNewUser] = React.useState(EMPTY_NEW_USER);
  const [showNewUser, setShowNewUser] = React.useState(false);
  const [groupPick, setGroupPick] = React.useState<Record<string, string>>({});
  const [newDeptName, setNewDeptName] = React.useState('');
  const [newDeptOwnerId, setNewDeptOwnerId] = React.useState('');
  const [deptLeaderPick, setDeptLeaderPick] = React.useState<Record<string, string>>({});
  const [deptLeaderReason, setDeptLeaderReason] = React.useState<Record<string, string>>({});
  const [deptLeaderFilterOnly, setDeptLeaderFilterOnly] = React.useState<Record<string, boolean>>({});
  const [deptRenameDraft, setDeptRenameDraft] = React.useState<Record<string, string>>({});
  const [deptMemberPick, setDeptMemberPick] = React.useState<Record<string, string>>({});
  const [deptBotPick, setDeptBotPick] = React.useState<Record<string, string>>({});
  const [deptJobCode, setDeptJobCode] = React.useState<Record<string, string>>({});
  const [retireReasonDraft, setRetireReasonDraft] = React.useState<Record<string, string>>({});
  const [migrationPreview, setMigrationPreview] = React.useState<DepartmentMigrationPreview | null>(null);
  const [expandedGovDeptId, setExpandedGovDeptId] = React.useState<string | null>(null);
  const [deptIdentities, setDeptIdentities] = React.useState<DepartmentServiceIdentity[]>([]);
  const [deptConnectors, setDeptConnectors] = React.useState<DepartmentConnectorBinding[]>([]);
  const [deptGrants, setDeptGrants] = React.useState<Record<string, DepartmentConnectorGrant[]>>({});
  const [deptDelegations, setDeptDelegations] = React.useState<DepartmentDelegationRule[]>([]);
  const [connectorTests, setConnectorTests] = React.useState<Record<string, DepartmentConnectorTestResult>>({});
  const [identityProvider, setIdentityProvider] = React.useState('github');
  const [identityExternalRef, setIdentityExternalRef] = React.useState('');
  const [identityLabel, setIdentityLabel] = React.useState('');
  const [delegationGrantId, setDelegationGrantId] = React.useState('');
  const [delegationPrincipalId, setDelegationPrincipalId] = React.useState('');
  const [delegationTaskId, setDelegationTaskId] = React.useState('');
  const [deptToolProfiles, setDeptToolProfiles] = React.useState<DepartmentToolProfilesView | null>(null);
  const [deptToolJobCode, setDeptToolJobCode] = React.useState('dev');
  const [envToolMigration, setEnvToolMigration] = React.useState<ToolEnvMigrationPreview | null>(null);
  const [projectRoots, setProjectRoots] = React.useState<ProjectRootEntry[]>([]);
  const [deptProjects, setDeptProjects] = React.useState<DepartmentProjectView[]>([]);
  const [projRootPick, setProjRootPick] = React.useState('');
  const [projNameDraft, setProjNameDraft] = React.useState('');
  const [projWritePolicy, setProjWritePolicy] = React.useState<'publish_via_copy' | 'read_only'>(
    'publish_via_copy',
  );
  const [projMemberUser, setProjMemberUser] = React.useState<Record<string, string>>({});
  const [projMemberRole, setProjMemberRole] = React.useState<Record<string, string>>({});
  const [legacyPreviews, setLegacyPreviews] = React.useState<
    Record<string, LegacyWorkspaceMigrationPreview>
  >({});
  const [legacyResults, setLegacyResults] = React.useState<
    Record<string, LegacyWorkspaceMigrationResult>
  >({});
  const [deptCollabPolicies, setDeptCollabPolicies] = React.useState<BotCollabPolicyView[]>([]);
  const [collabSrcJob, setCollabSrcJob] = React.useState('dev');
  const [collabDstJob, setCollabDstJob] = React.useState('qa');
  const [collabAllowed, setCollabAllowed] = React.useState(true);
  const [collabServiceTrigger, setCollabServiceTrigger] = React.useState(true);
  const [collabMaxTurns, setCollabMaxTurns] = React.useState(16);
  const [collabMaxDepth, setCollabMaxDepth] = React.useState(6);
  const collabMaxFanout = 4;
  const collabMaxTokens = 200000;
  const [collabSavedDept, setCollabSavedDept] = React.useState<string | null>(null);
  const [deptWorkflows, setDeptWorkflows] = React.useState<WorkflowDefinitionRecord[]>([]);
  const [deptWorkflowRuns, setDeptWorkflowRuns] = React.useState<WorkflowRunRecord[]>([]);
  const [deptMaintenanceItems, setDeptMaintenanceItems] = React.useState<MaintenanceItemRecord[]>([]);
  const [wfIdDraft, setWfIdDraft] = React.useState('');
  const [wfNameDraft, setWfNameDraft] = React.useState('');
  const [wfScriptDraft, setWfScriptDraft] = React.useState(
    'let meta = #{ name: "dept-flow", description: "Published department workflow" };\ncomplete(#{ status: "ok" });',
  );
  const [wfSavedDept, setWfSavedDept] = React.useState<string | null>(null);

  const load = React.useCallback(async () => {
    try {
      const [sysNext, deptsNext, previewNext, envToolMigNext] = await Promise.all([
        systemAdmin ? runtime.mainRpc.getAdminSystemOverview?.() : Promise.resolve(null),
        runtime.mainRpc.listDepartments?.(),
        systemAdmin ? runtime.mainRpc.getDepartmentMigrationPreview?.().catch(() => null) : Promise.resolve(null),
        systemAdmin ? runtime.getToolEnvMigrationPreview?.().catch(() => null) : Promise.resolve(null),
      ]);
      if (sysNext) setOverview(sysNext);
      if (previewNext) setMigrationPreview(previewNext);
      if (envToolMigNext) setEnvToolMigration(envToolMigNext);
      const nextDepts = deptsNext ?? (state.departments ?? []);
      setDepartments(nextDepts);
      const deptAdmin = Boolean(
        principal &&
          nextDepts.some(
            (d) =>
              d.status === 'active' &&
              (d.can_manage ||
                d.owner_principal_id === principal.id ||
                d.members.some(
                  (m) => m.principal_id === principal.id && m.role === 'admin',
                )),
          ),
      );
      if (systemAdmin || deptAdmin) {
        const opsNext = await runtime.mainRpc.getAdminOpsOverview?.().catch(() => null);
        if (opsNext) setOpsOverview(opsNext);
      }
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }, [principal, runtime, state.departments, systemAdmin]);

  React.useEffect(() => {
    void load();
  }, [load]);

  const scrollProfileIntoView = React.useCallback((form: HTMLFormElement | null) => {
    form?.scrollIntoView?.({ block: 'nearest' });
  }, []);

  const principalsById = React.useMemo(() => {
    const map = new Map<string, PrincipalRecord>();
    for (const p of state.principals) map.set(p.id, p);
    return map;
  }, [state.principals]);

  const openAssignments = (user: AdminUserSummary) => {
    setProfileEditor(null);
    setEditingUserId(user.principal.id);
    setSaved(null);
    setError(null);
    setDraft({
      managedBots: new Set(user.managed_bot_ids),
      joinedGroups: new Set(user.joined_group_ids),
      managedGroups: new Set(user.managed_group_ids),
      approvers: new Set(user.approver_agent_ids),
      password: '',
    });
  };

  const toggleProfile = (principal: PrincipalRecord) => {
    setEditingUserId(null);
    setDraft(null);
    setSaved(null);
    setError(null);
    setProfileEditor((current) => current?.userId === principal.id ? null : {
      userId: principal.id,
      values: {
        display_name: principal.display_name,
        email: principal.email,
        department: principal.department,
        role_title: principal.role_title,
        location: principal.location,
      },
    });
  };

  const saveProfile = async () => {
    if (!profileEditor || saving) return;
    setSaving(true);
    setProfileEditor({ ...profileEditor, error: undefined });
    try {
      await runtime.mainRpc.patchUserRoleAndProfile({
        userId: profileEditor.userId,
        ...profileEditor.values,
      });
      await load();
      await runtime.refreshAuthAndCatalog();
      setProfileEditor(null);
      setSaved({ kind: 'profile', userId: profileEditor.userId });
    } catch (err) {
      setProfileEditor({ ...profileEditor, error: profileSaveError(err, t) });
    } finally {
      setSaving(false);
    }
  };

  const toggleDraft = (key: keyof Omit<NonNullable<typeof draft>, 'password'>, id: string) => {
    setDraft((prev) => {
      if (!prev) return prev;
      const next = new Set(prev[key]);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return { ...prev, [key]: next };
    });
  };

  const saveAssignments = async (user: AdminUserSummary) => {
    if (!draft || saving) return;
    setSaving(true);
    setError(null);
    try {
      const next = await runtime.mainRpc.putUserAssignments({
        userId: user.principal.id,
        managed_bot_ids: [...draft.managedBots],
        joined_group_ids: [...draft.joinedGroups],
        managed_group_ids: [...draft.managedGroups],
        approver_agent_ids: [...draft.approvers],
      });
      if (draft.password.trim()) {
        await runtime.mainRpc.patchUserRoleAndProfile({
          userId: user.principal.id,
          reset_password: draft.password.trim(),
        });
      }
      setOverview(next);
      setSaved({ kind: 'assignments' });
      setEditingUserId(null);
      setDraft(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const changeRole = async (user: AdminUserSummary, systemRole: SystemRole) => {
    if (user.principal.system_role === systemRole) return;
    if (
      user.principal.system_role === 'system_admin' &&
      systemRole !== 'system_admin' &&
      (overview?.stats.system_admin_count ?? 0) <= 1
    ) {
      setError(t('adminConsole.adminLastAdmin'));
      return;
    }
    setError(null);
    try {
      await runtime.mainRpc.patchUserRoleAndProfile({
        userId: user.principal.id,
        system_role: systemRole,
      });
      await load();
      await runtime.refreshAuthAndCatalog();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const createUser = async () => {
    if (!newUser.id.trim() || !newUser.display_name.trim()) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.upsertEnterprisePrincipal({
        id: newUser.id.trim(),
        employee_id: newUser.employee_id.trim() || undefined,
        display_name: newUser.display_name.trim(),
        email: newUser.email.trim(),
        role_title: newUser.role_title.trim() || 'Employee',
        department: newUser.department.trim() || undefined,
        system_role: newUser.system_role,
        password: newUser.password.trim() || undefined,
      });
      setNewUser(EMPTY_NEW_USER);
      setShowNewUser(false);
      await load();
      await runtime.refreshAuthAndCatalog();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const deleteUser = async (user: AdminUserSummary) => {
    if (
      user.principal.id === state.authSession?.principal.id ||
      ((user.principal.system_role ?? 'member') === 'system_admin' &&
        (overview?.stats.system_admin_count ?? 0) <= 1)
    ) {
      setError(t('adminConsole.adminLastAdmin'));
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.deleteEnterprisePrincipal({ principalId: user.principal.id });
      await load();
      await runtime.refreshAuthAndCatalog();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const addGroupMember = async (group: AgentProfile) => {
    const userId = groupPick[group.id];
    if (!userId) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.setGroupMembers(group.id, {
        member_agent_ids: group.member_agent_ids ?? [],
        primary_agent_id: group.primary_agent_id,
        human_member_ids: [...(group.human_member_ids ?? []), userId],
        managers: group.managers ?? [],
        visibility: group.visibility,
      });
      setGroupPick((prev) => ({ ...prev, [group.id]: '' }));
      await load();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const teamBotsList = React.useMemo(
    () =>
      overview?.virtual_employees ??
      state.agents.filter((agent) => agent.kind === 'team_bot'),
    [overview?.virtual_employees, state.agents],
  );

  const createDepartment = async () => {
    const name = newDeptName.trim();
    const ownerId = newDeptOwnerId || principal?.id || '';
    if (!name || !ownerId || saving) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.createDepartment?.({ name, owner_principal_id: ownerId });
      setNewDeptName('');
      await load();
      await runtime.refreshDepartments?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const activateDepartment = async (dept: DepartmentView) => {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.patchDepartment?.({
        departmentId: dept.id,
        status: 'active',
        expected_revision: dept.revision,
      });
      await load();
      await runtime.refreshDepartments?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const rotateDepartmentLeader = async (dept: DepartmentView) => {
    const leaderId = deptLeaderPick[dept.id];
    if (!leaderId || saving) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.setDepartmentLeader?.({
        departmentId: dept.id,
        agent_id: leaderId,
        reason: deptLeaderReason[dept.id]?.trim() || 'admin_console_rotate',
        expected_revision: dept.revision,
      });
      setDeptLeaderReason((prev) => ({ ...prev, [dept.id]: '' }));
      await load();
      await runtime.refreshAuthAndCatalog();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const renameDepartment = async (dept: DepartmentView) => {
    const nextName = (deptRenameDraft[dept.id] ?? '').trim();
    if (!nextName || saving) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.patchDepartment?.({
        departmentId: dept.id,
        name: nextName,
        expected_revision: dept.revision,
      });
      setDeptRenameDraft((prev) => ({ ...prev, [dept.id]: '' }));
      await load();
      await runtime.refreshDepartments?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const setDepartmentStatus = async (dept: DepartmentView, status: 'active' | 'disabled') => {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.patchDepartment?.({
        departmentId: dept.id,
        status,
        expected_revision: dept.revision,
      });
      await load();
      await runtime.refreshDepartments?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const updateDepartmentMember = async (
    dept: DepartmentView,
    principalId: string,
    role: string,
    active: boolean,
    isPrimary: boolean,
  ) => {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.putDepartmentMember?.({
        departmentId: dept.id,
        principalId,
        role,
        active,
        is_primary: isPrimary,
        expected_revision: dept.revision,
      });
      await load();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const retireBot = async (dept: DepartmentView, agentId: string) => {
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.retireAgent?.({
        agentId,
        department_id: dept.id,
        expected_revision: dept.revision,
        reason: retireReasonDraft[agentId]?.trim() || 'admin_console_retire',
      });
      await load();
      await runtime.refreshRosterAndSessions();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const loadDeptGovernance = async (deptId: string) => {
    setExpandedGovDeptId(deptId);
    try {
      const [ids, conns, dels, profilesView, rootsView, projectsView, collabView, wfView, runsView, maintView] =
        await Promise.all([
          runtime.mainRpc.listDepartmentIdentities?.({ departmentId: deptId }).catch(() => []) ?? [],
          runtime.mainRpc.listDepartmentConnectors?.({ departmentId: deptId }).catch(() => []) ?? [],
          runtime.mainRpc.listDepartmentDelegations?.({ departmentId: deptId }).catch(() => []) ?? [],
          runtime.listDepartmentToolProfiles?.(deptId).catch(() => null) ?? Promise.resolve(null),
          systemAdmin ? runtime.listProjectRoots?.().catch(() => []) ?? [] : Promise.resolve([]),
          runtime.listDepartmentProjects?.(deptId).catch(() => []) ?? [],
          runtime.listCollabPolicies?.(deptId).catch(() => []) ?? [],
          runtime.listDepartmentWorkflows?.(deptId).catch(() => []) ?? [],
          runtime.listDepartmentWorkflowRuns?.(deptId).catch(() => []) ?? [],
          runtime.listDepartmentMaintenanceItems?.(deptId).catch(() => []) ?? [],
        ]);
      setDeptIdentities(ids ?? []);
      setDeptConnectors(conns ?? []);
      setDeptDelegations(dels ?? []);
      setDeptToolProfiles(profilesView);
      const nextRoots = rootsView ?? [];
      setProjectRoots(nextRoots);
      if (nextRoots.length > 0 && !projRootPick) {
        setProjRootPick(nextRoots[0].resource_id);
      }
      setDeptProjects(projectsView ?? []);
      setDeptCollabPolicies(collabView ?? []);
      setDeptWorkflows(wfView ?? []);
      setDeptWorkflowRuns(runsView ?? []);
      setDeptMaintenanceItems(maintView ?? []);
      const grantsMap: Record<string, DepartmentConnectorGrant[]> = {};
      await Promise.all(
        (conns ?? []).map(async (c) => {
          const rows = await runtime.mainRpc
            .listConnectorGrants?.({ departmentId: deptId, connectorId: c.connector_id })
            .catch(() => []);
          grantsMap[c.connector_id] = rows ?? [];
        }),
      );
      setDeptGrants(grantsMap);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const addDepartmentMember = async (dept: DepartmentView) => {
    const memberId = deptMemberPick[dept.id];
    if (!memberId || saving) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.putDepartmentMember?.({
        departmentId: dept.id,
        principalId: memberId,
        role: 'member',
        active: true,
        expected_revision: dept.revision,
      });
      setDeptMemberPick((prev) => ({ ...prev, [dept.id]: '' }));
      await load();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const bindDepartmentBot = async (dept: DepartmentView) => {
    const botId = deptBotPick[dept.id];
    if (!botId || saving) return;
    setSaving(true);
    setError(null);
    try {
      await runtime.mainRpc.bindDepartmentBot?.({
        departmentId: dept.id,
        agentId: botId,
        job_code: deptJobCode[dept.id]?.trim() || 'general',
        expected_revision: dept.revision,
      });
      setDeptBotPick((prev) => ({ ...prev, [dept.id]: '' }));
      setDeptJobCode((prev) => ({ ...prev, [dept.id]: '' }));
      await load();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const normalizedQuery = query.trim().toLowerCase();
  const users = (overview?.users ?? []).filter((u) => {
    if (roleFilter !== 'all' && u.principal.system_role !== roleFilter) return false;
    if (!normalizedQuery) return true;
    const p = u.principal;
    return [p.display_name, p.employee_id, p.department, p.email]
      .join(' ')
      .toLowerCase()
      .includes(normalizedQuery);
  });

  return (
    <div className="sand-admin-console" data-testid="admin-console-panel">
      <div className="sand-admin-heading">
        <p>{t('adminConsole.adminSubtitle')}</p>
        <IconButton icon="refresh" label={t('adminConsole.adminRefresh')} onClick={() => void load()} />
      </div>

      {systemAdmin && (
        <div className="sand-admin-stats">
          <div className="sand-admin-stat" data-testid="admin-stat-users">
            <strong>{overview?.stats.total_users ?? 0}</strong>
            <span>{t('adminConsole.adminTotalUsers')}</span>
            <small>{t('adminConsole.adminStatsUsersHint')}</small>
          </div>
          <div className="sand-admin-stat">
            <strong>
              {(overview?.stats.system_admin_count ?? 0) + (overview?.stats.team_bot_admin_count ?? 0)}
            </strong>
            <span>{t('adminConsole.adminAdmins')}</span>
            <small>{t('adminConsole.adminStatsAdminsHint')}</small>
          </div>
          <div className="sand-admin-stat">
            <strong>{overview?.stats.total_team_bots ?? 0}</strong>
            <span>{t('adminConsole.adminTotalBots')}</span>
            <small>{t('adminConsole.adminBotsHint')}</small>
          </div>
          <div className="sand-admin-stat">
            <strong>{overview?.stats.total_groups ?? 0}</strong>
            <span>{t('adminConsole.adminTotalGroups')}</span>
            <small>{t('adminConsole.adminGroupsHint')}</small>
          </div>
        </div>
      )}

      {error && (
        <div className="sand-admin-error" role="alert">
          {error}
        </div>
      )}
      {saved?.kind === 'assignments' && (
        <div className="sand-admin-saved" role="status">
          {t('adminConsole.adminAssignmentsSaved')}
        </div>
      )}

      {(systemAdmin || isDeptAdmin) && (
        <SegmentedControl<Tab>
          ariaLabel={t('adminConsole.adminTitle')}
          value={tab}
          onChange={setTab}
          options={
            systemAdmin
              ? [
                  { value: 'devices', label: t('machine.title') },
                  { value: 'users', label: t('adminConsole.adminUsers') },
                  { value: 'bots', label: t('adminConsole.adminBots') },
                  { value: 'groups', label: t('adminConsole.adminGroups') },
                  { value: 'departments', label: t('adminConsole.adminDepartments') },
                  { value: 'ops', label: t('adminConsole.adminOps') },
                ]
              : [
                  { value: 'devices', label: t('machine.rules') },
                  { value: 'departments', label: t('adminConsole.adminDepartments') },
                  { value: 'ops', label: t('adminConsole.adminOps') },
                  { value: 'bots', label: t('adminConsole.adminBots') },
                ]
          }
        />
      )}

      {tab === 'users' && (
        <div className="sand-admin-users">
          <div className="sand-admin-toolbar">
            <SearchField label={t('adminConsole.adminSearch')} value={query} onChange={setQuery} />
            <div className="sand-field-control">
              <select
                value={roleFilter}
                onChange={(e) => setRoleFilter(e.target.value as 'all' | SystemRole)}
                aria-label={t('adminConsole.adminAllRoles')}
              >
                <option value="all">{t('adminConsole.adminAllRoles')}</option>
                <option value="system_admin">{t('adminConsole.adminSystemAdmin')}</option>
                <option value="team_bot_admin">{t('adminConsole.adminTeamBotAdmin')}</option>
                <option value="member">{t('adminConsole.adminMember')}</option>
              </select>
            </div>
            <button
              type="button"
              className="sand-btn"
              data-testid="admin-add-user"
              aria-expanded={showNewUser}
              onClick={() => setShowNewUser((v) => !v)}
            >
              {t('adminConsole.adminAddUser')}
            </button>
            <button type="button" className="sand-btn" data-testid="admin-bulk-import-btn"
              onClick={() => setShowImport(true)}>
              {t('employeeImport.button')}
            </button>
          </div>

          {showNewUser && (
            <form
              className="sand-admin-new-user"
              onSubmit={(event) => {
                event.preventDefault();
                void createUser();
              }}
            >
              {(
                [
                  ['id', 'adminConsole.adminPrincipalId'],
                  ['employee_id', 'adminConsole.adminEmployeeId'],
                  ['display_name', 'adminConsole.adminDisplayName'],
                  ['email', 'adminConsole.adminEmail'],
                  ['department', 'adminConsole.adminDepartment'],
                  ['role_title', 'adminConsole.adminRoleTitle'],
                ] as const
              ).map(([field, label]) => (
                <CardField key={field} label={t(label)}>
                  <input
                    value={newUser[field]}
                    onChange={(e) => setNewUser((prev) => ({ ...prev, [field]: e.target.value }))}
                  />
                </CardField>
              ))}
              <CardField label={t('settings.principals.systemRole')}>
                <select
                  value={newUser.system_role}
                  onChange={(e) => setNewUser((prev) => ({ ...prev, system_role: e.target.value as SystemRole }))}
                >
                  <option value="member">{t('adminConsole.adminMember')}</option>
                  <option value="team_bot_admin">{t('adminConsole.adminTeamBotAdmin')}</option>
                  <option value="system_admin">{t('adminConsole.adminSystemAdmin')}</option>
                </select>
              </CardField>
              <PasswordField
                label={t('settings.principals.initialPassword')}
                value={newUser.password}
                onChange={(password) => setNewUser((prev) => ({ ...prev, password }))}
              />
              <div className="sand-admin-create-action">
                <button
                  type="submit"
                  className="sand-btn"
                  data-variant="primary"
                  disabled={saving || !newUser.id.trim() || !newUser.display_name.trim()}
                >
                  {t('adminConsole.adminCreate')}
                </button>
              </div>
            </form>
          )}

          <div className="sand-admin-list">
            {users.map((user) => {
              const managedCount =
                user.managed_bot_ids.length +
                (user.managed_group_ids?.length ?? 0) +
                (user.joined_group_ids?.length ?? 0);
              return (
                <div className="sand-admin-card" key={user.principal.id} data-testid="admin-user-card">
                  <div className="sand-admin-card__head">
                    <div>
                      <strong>{user.principal.display_name}</strong>
                      <span>
                        {user.principal.employee_id} · {user.principal.department || '—'} ·{' '}
                        {user.principal.role_title || '—'}
                      </span>
                      <small>{user.principal.email}</small>
                    </div>
                    <div className="sand-field-control">
                      <select
                        value={user.principal.system_role ?? 'member'}
                        disabled={
                          (user.principal.system_role ?? 'member') === 'system_admin' &&
                          (overview?.stats.system_admin_count ?? 0) <= 1
                        }
                        title={
                          (user.principal.system_role ?? 'member') === 'system_admin' &&
                          (overview?.stats.system_admin_count ?? 0) <= 1
                            ? t('adminConsole.adminLastAdmin')
                            : undefined
                        }
                        onChange={(e) => void changeRole(user, e.target.value as SystemRole)}
                        aria-label={t('settings.principals.systemRole')}
                      >
                        <option value="member">{t('adminConsole.adminMember')}</option>
                        <option value="team_bot_admin">{t('adminConsole.adminTeamBotAdmin')}</option>
                        <option value="system_admin">{t('adminConsole.adminSystemAdmin')}</option>
                      </select>
                    </div>
                  </div>
                  <div className="sand-admin-badges">
                    <span>{roleLabel(user.principal.system_role ?? 'member', t)}</span>
                    {user.managed_bot_ids.length > 0 && (
                      <span data-tone="scoped">
                        {t('adminConsole.adminManagedBots')} {user.managed_bot_ids.length}
                      </span>
                    )}
                    {user.joined_group_ids.length > 0 && (
                      <span>
                        {t('adminConsole.adminJoinedGroups')} {user.joined_group_ids.length}
                      </span>
                    )}
                  </div>
                  <div className="sand-admin-card__actions">
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      data-testid={`admin-profile-${user.principal.id}`}
                      aria-expanded={profileEditor?.userId === user.principal.id}
                      disabled={saving}
                      onClick={() => toggleProfile(user.principal)}
                    >
                      {t('adminConsole.adminProfile')}
                    </button>
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      data-variant="primary"
                      data-testid={`admin-assign-${user.principal.id}`}
                      disabled={saving}
                      onClick={() => openAssignments(user)}
                    >
                      {t('adminConsole.adminSavePermissions')}
                    </button>
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      disabled={saving}
                      onClick={() => void deleteUser(user)}
                    >
                      {t('adminConsole.adminDeleteUser')}
                    </button>
                  </div>

                  {saved?.kind === 'profile' && saved.userId === user.principal.id && (
                    <div className="sand-admin-saved" role="status">
                      {t('adminConsole.adminProfileSaved')}
                    </div>
                  )}
                  {profileEditor?.userId === user.principal.id && (
                    <form
                      ref={scrollProfileIntoView}
                      className="sand-admin-assignments"
                      data-testid="admin-profile-form"
                      onSubmit={(event) => {
                        event.preventDefault();
                        void saveProfile();
                      }}
                    >
                      <div className="sand-row-2">
                        {PROFILE_FIELDS.map(([field, label]) => (
                          <CardField key={field} label={t(label)}>
                            <input
                              type={field === 'email' ? 'email' : 'text'}
                              required={field === 'display_name'}
                              autoFocus={field === 'display_name'}
                              value={profileEditor.values[field]}
                              disabled={saving}
                              onChange={(event) => setProfileEditor({
                                ...profileEditor,
                                values: { ...profileEditor.values, [field]: event.target.value },
                                error: undefined,
                              })}
                            />
                          </CardField>
                        ))}
                      </div>
                      {profileEditor.error && (
                        <div className="sand-admin-error" role="alert">{profileEditor.error}</div>
                      )}
                      <div className="sand-admin-assignment-footer">
                        <button type="button" className="sand-btn" data-size="sm"
                          disabled={saving} onClick={() => setProfileEditor(null)}>
                          {t('common.cancel')}
                        </button>
                        <button type="submit" className="sand-btn" data-size="sm" data-variant="primary"
                          data-testid="admin-profile-save" disabled={saving}>
                          {t(saving ? 'adminConsole.adminSaving' : 'adminConsole.adminSave')}
                        </button>
                      </div>
                    </form>
                  )}

                  {editingUserId === user.principal.id && draft && (
                    <div className="sand-admin-assignments" data-testid="admin-assignment-panel">
                      <div className="sand-admin-assignment-grid">
                        <div>
                          <h4>{t('adminConsole.adminManagedBots')}</h4>
                          {(overview?.virtual_employees ?? []).map((bot) => (
                            <label key={bot.id} className="sand-admin-check">
                              <input
                                type="checkbox"
                                checked={draft.managedBots.has(bot.id)}
                                onChange={() => toggleDraft('managedBots', bot.id)}
                              />
                              <span>
                                {bot.name} <small>@{bot.handle}</small>
                              </span>
                            </label>
                          ))}
                        </div>
                        <div>
                          <h4>{t('adminConsole.adminJoinedGroups')}</h4>
                          {(overview?.groups ?? []).map((group) => (
                            <label key={group.id} className="sand-admin-check">
                              <input
                                type="checkbox"
                                checked={draft.joinedGroups.has(group.id)}
                                onChange={() => toggleDraft('joinedGroups', group.id)}
                              />
                              <span>{group.name}</span>
                            </label>
                          ))}
                          <h4>{t('adminConsole.adminManagedGroups')}</h4>
                          {(overview?.groups ?? []).map((group) => (
                            <label key={`mgr-${group.id}`} className="sand-admin-check">
                              <input
                                type="checkbox"
                                checked={draft.managedGroups.has(group.id)}
                                onChange={() => toggleDraft('managedGroups', group.id)}
                              />
                              <span>{group.name}</span>
                            </label>
                          ))}
                        </div>
                        <div>
                          <h4>{t('adminConsole.adminApprovers')}</h4>
                          {[...(overview?.virtual_employees ?? []), ...(overview?.groups ?? [])].map(
                            (agent) => (
                              <label key={`apr-${agent.id}`} className="sand-admin-check">
                                <input
                                  type="checkbox"
                                  checked={draft.approvers.has(agent.id)}
                                  onChange={() => toggleDraft('approvers', agent.id)}
                                />
                                <span>{agent.name}</span>
                              </label>
                            ),
                          )}
                          <CardField label={t('adminConsole.adminResetPassword')}>
                            <input
                              type="password"
                              value={draft.password}
                              placeholder={t('adminConsole.adminPasswordPlaceholder')}
                              onChange={(e) =>
                                setDraft((prev) =>
                                  prev ? { ...prev, password: e.target.value } : prev,
                                )
                              }
                            />
                          </CardField>
                        </div>
                      </div>
                      <div className="sand-admin-assignment-footer">
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          onClick={() => {
                            setEditingUserId(null);
                            setDraft(null);
                          }}
                        >
                          {t('common.cancel')}
                        </button>
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          data-variant="primary"
                          disabled={saving}
                          onClick={() => void saveAssignments(user)}
                        >
                          {saving ? t('adminConsole.adminSaving') : t('adminConsole.adminSave')}
                        </button>
                      </div>
                    </div>
                  )}
                </div>
              );
            })}
            {users.length === 0 && <div className="sand-admin-empty">{t('adminConsole.adminNoResults')}</div>}
          </div>
        </div>
      )}

      {tab === 'bots' && (
        <div className="sand-admin-list" data-testid="admin-bots-list">
          <div className="sand-admin-toolbar">
            <SearchField label={t('teamBotCreation.searchBots')} value={botQuery} onChange={setBotQuery} />
            {canCreate && (
              <button type="button" className="sand-btn" data-variant="primary" data-testid="admin-create-team-bot"
                onClick={() => runtime.openModal({ kind: 'create-team-bot' })}>
                {t('teamBotCreation.title')}
              </button>
            )}
          </div>
          {(systemAdmin ? overview?.virtual_employees ?? [] : state.agents.filter((agent) => agent.kind === 'team_bot'))
            .filter((bot) => [bot.name, bot.handle, bot.owner_display_name].some((value) =>
              value.toLowerCase().includes(botQuery.trim().toLowerCase().replace(/^@/, ''))))
            .map((bot) => {
              const boundDept = departments.find(
                (d) => d.can_manage && d.bots.some((b) => b.agent_id === bot.id && b.status === 'active'),
              );
              return (
            <div className="sand-admin-card" key={bot.id}>
              <div className="sand-admin-card__head">
                <div>
                  <strong>{bot.name}</strong>
                  <span>
                    @{bot.handle} · {t('adminConsole.adminOwner')}: {bot.owner_display_name}
                  </span>
                  <small>
                    {visibilityLabel(bot.visibility, t)} · {t('adminConsole.adminBotManagers')}:{' '}
                    {bot.managers.length} · {t('adminConsole.adminApprovers')}: {bot.approver_ids.length}
                  </small>
                </div>
              </div>
              <div className="sand-admin-card__actions">
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() =>
                    runtime.openModal({ kind: 'bot-config', agentId: bot.id, initialTab: 'access' })
                  }
                >
                  {t('adminConsole.adminConfigure')}
                </button>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() => void runtime.selectAgent(bot.id)}
                >
                  {t('adminConsole.adminChat')}
                </button>
                {boundDept && (
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid={`admin-retire-bot-${bot.id}`}
                    disabled={saving}
                    onClick={() => void retireBot(boundDept, bot.id)}
                  >
                    {t('adminConsole.deptRetireBotBtn')}
                  </button>
                )}
              </div>
            </div>
              );
            })}
        </div>
      )}

      {tab === 'groups' && (
        <div className="sand-admin-list" data-testid="admin-groups-list">
          {(overview?.groups ?? []).map((group) => (
            <div className="sand-admin-card" key={group.id}>
              <div className="sand-admin-card__head">
                <div>
                  <strong>{group.name}</strong>
                  <span>
                    {t('adminConsole.adminGroupBots')}: {(group.member_agent_ids ?? []).length} ·{' '}
                    {t('adminConsole.adminGroupMembers')}: {(group.human_member_ids ?? []).length}
                  </span>
                  <small>{visibilityLabel(group.visibility, t)}</small>
                </div>
                <div className="sand-field-control">
                  <select
                    value={groupPick[group.id] ?? ''}
                    onChange={(e) => setGroupPick((prev) => ({ ...prev, [group.id]: e.target.value }))}
                    aria-label={t('adminConsole.adminSelectUser')}
                  >
                    <option value="">{t('adminConsole.adminSelectUser')}</option>
                    {state.principals
                      .filter((p) => !(group.human_member_ids ?? []).includes(p.id))
                      .map((p) => (
                        <option key={p.id} value={p.id}>
                          {p.display_name} ({p.employee_id})
                        </option>
                      ))}
                  </select>
                </div>
              </div>
              <div className="sand-admin-card__actions">
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  disabled={!groupPick[group.id] || saving}
                  onClick={() => void addGroupMember(group)}
                >
                  {t('adminConsole.adminAdd')}
                </button>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() => void runtime.selectAgent(group.id)}
                >
                  {t('adminConsole.adminChat')}
                </button>
              </div>
            </div>
          ))}
        </div>
      )}

      {tab === 'departments' && (
        <div className="sand-admin-list" data-testid="admin-departments-list">
          {systemAdmin && (
            <form
              className="sand-admin-new-user"
              onSubmit={(event) => {
                event.preventDefault();
                void createDepartment();
              }}
            >
              <div className="sand-row-2">
                <CardField label={t('adminConsole.deptCreateTitle')}>
                  <input
                    data-testid="admin-dept-name-input"
                    placeholder={t('adminConsole.deptNamePlaceholder')}
                    value={newDeptName}
                    onChange={(e) => setNewDeptName(e.target.value)}
                  />
                </CardField>
                <CardField label={t('adminConsole.deptOwnerLabel')}>
                  <select
                    data-testid="admin-dept-owner-select"
                    value={newDeptOwnerId || principal?.id || ''}
                    onChange={(e) => setNewDeptOwnerId(e.target.value)}
                    aria-label={t('adminConsole.deptOwnerLabel')}
                  >
                    {(overview?.users.map((u) => u.principal) ?? state.principals).map((p) => (
                      <option key={p.id} value={p.id}>
                        {p.display_name} ({p.employee_id || p.id})
                      </option>
                    ))}
                  </select>
                </CardField>
              </div>
              <div className="sand-admin-create-action">
                <button
                  type="submit"
                  className="sand-btn"
                  data-variant="primary"
                  data-testid="admin-create-dept-btn"
                  disabled={saving || !newDeptName.trim()}
                >
                  {t('adminConsole.deptCreateBtn')}
                </button>
              </div>
            </form>
          )}

          {systemAdmin && migrationPreview && (
            <div className="sand-admin-card" data-testid="dept-migration-preview">
              <div className="sand-admin-card__head">
                <div>
                  <strong>{t('adminConsole.migrationPreviewTitle')}</strong>
                  <small>
                    {t('adminConsole.migrationPreviewSummary', {
                      employees: String(migrationPreview.employees.length),
                      bots: String(migrationPreview.unassigned_bots.length),
                      grants: String(migrationPreview.ambiguous_grants.length),
                      groups: String(migrationPreview.groups_to_review.length),
                    })}
                  </small>
                </div>
              </div>
            </div>
          )}

          {systemAdmin && envToolMigration && envToolMigration.env_var_set && (
            <div className="sand-admin-card" data-testid="admin-env-tool-migration-card">
              <div className="sand-admin-card__head">
                <div>
                  <strong>{t('toolsPolicy.envMigrationTitle')}</strong>
                  <small>
                    {t('toolsPolicy.envMigrationSummary', {
                      count: String(envToolMigration.entries.length),
                      raw: envToolMigration.raw_value || '-',
                    })}
                  </small>
                </div>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  data-testid="admin-env-tool-migrate-btn"
                  disabled={saving}
                  onClick={() => {
                    setSaving(true);
                    void runtime
                      .applyToolEnvMigration?.(false, 'admin_console_env_migration')
                      .then((res) => {
                        if (res) setEnvToolMigration(res);
                      })
                      .finally(() => setSaving(false));
                  }}
                >
                  {t('toolsPolicy.envMigrationApplyBtn')}
                </button>
              </div>
              <div className="sand-admin-badges">
                {envToolMigration.entries.map((entry) => (
                  <span key={entry.agent_id}>
                    {entry.agent_id}: {entry.status}
                  </span>
                ))}
              </div>
            </div>
          )}

          {departments.map((dept) => {
            const statusLabel =
              dept.status === 'active'
                ? t('adminConsole.deptStatusActive')
                : dept.status === 'disabled'
                  ? t('adminConsole.deptStatusDisabled')
                  : t('adminConsole.deptStatusDraft');
            const leaderBot = teamBotsList.find((b) => b.id === dept.leader_agent_id);
            const deptUsers = overview?.users.map((u) => u.principal) ?? state.principals;
            const deptBotIds = new Set(dept.bots.map((b) => b.agent_id));
            const leaderCandidateBots = deptLeaderFilterOnly[dept.id]
              ? teamBotsList.filter((b) => deptBotIds.has(b.id))
              : teamBotsList;
            const govOpen = expandedGovDeptId === dept.id;
            return (
              <div className="sand-admin-card" key={dept.id} data-testid={`dept-card-${dept.id}`}>
                <div className="sand-admin-card__head">
                  <div>
                    <strong>{dept.name}</strong>
                    <span>
                      {statusLabel} · {t('adminConsole.deptRevision', { rev: String(dept.revision) })} ·{' '}
                      {t('adminConsole.adminOwner')}:{' '}
                      {principalsById.get(dept.owner_principal_id)?.display_name ??
                        dept.owner_principal_id}
                    </span>
                    <small>
                      {t('adminConsole.deptLeaderLabel')}:{' '}
                      {leaderBot ? `${leaderBot.name} (@${leaderBot.handle})` : dept.leader_agent_id || '—'} ·{' '}
                      {t('adminConsole.adminMembers', { count: dept.members.length })}
                    </small>
                  </div>
                </div>

                <div className="sand-admin-badges">
                  <span>{statusLabel}</span>
                  {dept.bots.map((binding) => {
                    const boundBot = teamBotsList.find((b) => b.id === binding.agent_id);
                    return (
                      <span key={binding.agent_id}>
                        {boundBot?.name ?? binding.agent_id}
                        {binding.job_code ? ` (${binding.job_code})` : ''}
                        {binding.is_leader || binding.agent_id === dept.leader_agent_id
                          ? ` · ${t('adminConsole.leaderBadge')}`
                          : ''}
                      </span>
                    );
                  })}
                </div>

                {dept.members.length > 0 && (
                  <div className="sand-admin-badges" data-testid={`dept-members-${dept.id}`}>
                    {dept.members.map((member) => {
                      const p = principalsById.get(member.principal_id);
                      return (
                        <span key={member.principal_id} style={{ display: 'inline-flex', alignItems: 'center', gap: '4px' }}>
                          {p?.display_name ?? member.principal_id} ({member.role})
                          {member.is_primary ? ` · ${t('adminConsole.primaryBadge')}` : ''}
                          {dept.can_manage && (
                            <>
                              <button
                                type="button"
                                className="sand-btn"
                                data-size="sm"
                                disabled={saving}
                                onClick={() =>
                                  void updateDepartmentMember(
                                    dept,
                                    member.principal_id,
                                    member.role === 'admin' ? 'member' : 'admin',
                                    true,
                                    member.is_primary,
                                  )
                                }
                              >
                                {t('adminConsole.deptMemberAdminToggle')}
                              </button>
                              {!member.is_primary && (
                                <button
                                  type="button"
                                  className="sand-btn"
                                  data-size="sm"
                                  disabled={saving}
                                  onClick={() =>
                                    void updateDepartmentMember(
                                      dept,
                                      member.principal_id,
                                      member.role,
                                      true,
                                      true,
                                    )
                                  }
                                >
                                  {t('adminConsole.deptMemberPrimaryBtn')}
                                </button>
                              )}
                              {member.principal_id !== dept.owner_principal_id && (
                                <button
                                  type="button"
                                  className="sand-btn"
                                  data-size="sm"
                                  disabled={saving}
                                  onClick={() =>
                                    void updateDepartmentMember(
                                      dept,
                                      member.principal_id,
                                      member.role,
                                      false,
                                      false,
                                    )
                                  }
                                >
                                  {t('adminConsole.deptMemberRemoveBtn')}
                                </button>
                              )}
                            </>
                          )}
                        </span>
                      );
                    })}
                  </div>
                )}

                <div className="sand-admin-card__actions">
                  {dept.status === 'draft' && (
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      data-variant="primary"
                      data-testid={`dept-activate-${dept.id}`}
                      disabled={saving || !dept.leader_agent_id}
                      onClick={() => void activateDepartment(dept)}
                    >
                      {t('adminConsole.deptActivateBtn')}
                    </button>
                  )}
                  {dept.status === 'active' && systemAdmin && (
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      data-testid={`dept-disable-${dept.id}`}
                      disabled={saving}
                      onClick={() => void setDepartmentStatus(dept, 'disabled')}
                    >
                      {t('adminConsole.deptDisableBtn')}
                    </button>
                  )}
                  {dept.status === 'disabled' && systemAdmin && (
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      data-testid={`dept-reactivate-${dept.id}`}
                      disabled={saving}
                      onClick={() => void setDepartmentStatus(dept, 'active')}
                    >
                      {t('adminConsole.deptReactivateBtn')}
                    </button>
                  )}

                  {dept.can_manage && (
                    <>
                      <input
                        placeholder={t('adminConsole.deptNamePlaceholder')}
                        value={deptRenameDraft[dept.id] ?? ''}
                        onChange={(e) =>
                          setDeptRenameDraft((prev) => ({ ...prev, [dept.id]: e.target.value }))
                        }
                      />
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        disabled={saving || !(deptRenameDraft[dept.id] ?? '').trim()}
                        onClick={() => void renameDepartment(dept)}
                      >
                        {t('adminConsole.deptRenameBtn')}
                      </button>
                    </>
                  )}

                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    onClick={() =>
                      setDeptLeaderFilterOnly((prev) => ({ ...prev, [dept.id]: !prev[dept.id] }))
                    }
                  >
                    {deptLeaderFilterOnly[dept.id]
                      ? t('adminConsole.deptShowDeptBotsOnly')
                      : t('adminConsole.deptShowAllBots')}
                  </button>

                  <select
                    value={deptLeaderPick[dept.id] ?? ''}
                    onChange={(e) =>
                      setDeptLeaderPick((prev) => ({ ...prev, [dept.id]: e.target.value }))
                    }
                    aria-label={t('adminConsole.deptLeaderLabel')}
                  >
                    <option value="">{t('adminConsole.deptLeaderLabel')}</option>
                    {leaderCandidateBots.map((bot) => (
                      <option key={bot.id} value={bot.id}>
                        {bot.name} (@{bot.handle})
                      </option>
                    ))}
                  </select>
                  <input
                    placeholder={t('adminConsole.deptLeaderReasonPlaceholder')}
                    value={deptLeaderReason[dept.id] ?? ''}
                    onChange={(e) =>
                      setDeptLeaderReason((prev) => ({ ...prev, [dept.id]: e.target.value }))
                    }
                  />
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid={`dept-set-leader-${dept.id}`}
                    disabled={saving || !deptLeaderPick[dept.id]}
                    onClick={() => void rotateDepartmentLeader(dept)}
                  >
                    {t('adminConsole.deptRotateLeaderBtn')}
                  </button>

                  <select
                    value={deptBotPick[dept.id] ?? ''}
                    onChange={(e) =>
                      setDeptBotPick((prev) => ({ ...prev, [dept.id]: e.target.value }))
                    }
                    aria-label={t('adminConsole.deptBindBotBtn')}
                  >
                    <option value="">{t('adminConsole.adminBots')}</option>
                    {teamBotsList.map((bot) => (
                      <option key={bot.id} value={bot.id}>
                        {bot.name} (@{bot.handle})
                      </option>
                    ))}
                  </select>
                  <input
                    placeholder={t('adminConsole.deptJobCodePlaceholder')}
                    value={deptJobCode[dept.id] ?? ''}
                    onChange={(e) =>
                      setDeptJobCode((prev) => ({ ...prev, [dept.id]: e.target.value }))
                    }
                  />
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid={`dept-bind-bot-${dept.id}`}
                    disabled={saving || !deptBotPick[dept.id]}
                    onClick={() => void bindDepartmentBot(dept)}
                  >
                    {t('adminConsole.deptBindBotBtn')}
                  </button>

                  <select
                    value={deptMemberPick[dept.id] ?? ''}
                    onChange={(e) =>
                      setDeptMemberPick((prev) => ({ ...prev, [dept.id]: e.target.value }))
                    }
                    aria-label={t('adminConsole.adminSelectUser')}
                  >
                    <option value="">{t('adminConsole.adminSelectUser')}</option>
                    {deptUsers
                      .filter((p) => !dept.members.some((m) => m.principal_id === p.id))
                      .map((p) => (
                        <option key={p.id} value={p.id}>
                          {p.display_name} ({p.employee_id || p.id})
                        </option>
                      ))}
                  </select>
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid={`dept-add-member-${dept.id}`}
                    disabled={saving || !deptMemberPick[dept.id]}
                    onClick={() => void addDepartmentMember(dept)}
                  >
                    {t('adminConsole.adminAddMember')}
                  </button>

                  {dept.can_manage && (
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      data-testid={`dept-gov-toggle-${dept.id}`}
                      onClick={() =>
                        govOpen ? setExpandedGovDeptId(null) : void loadDeptGovernance(dept.id)
                      }
                    >
                      {t('adminConsole.deptGovernanceBtn')}
                    </button>
                  )}
                </div>

                {govOpen && (
                  <div className="sand-admin-assignments" data-testid={`dept-gov-panel-${dept.id}`}>
                    <h4>{t('adminConsole.deptIdentitiesTitle')}</h4>
                    <div className="sand-admin-badges">
                      {deptIdentities.map((idRow) => (
                        <span key={idRow.identity_id}>
                          {idRow.display_label} ({idRow.provider}:{idRow.external_ref}) · {idRow.status}
                          {systemAdmin && idRow.status === 'active' && (
                            <button
                              type="button"
                              className="sand-btn"
                              data-size="sm"
                              onClick={() =>
                                void runtime.mainRpc
                                  .disableDepartmentIdentity?.({
                                    departmentId: dept.id,
                                    identityId: idRow.identity_id,
                                  })
                                  .then(() => loadDeptGovernance(dept.id))
                              }
                            >
                              {t('adminConsole.deptDisableIdentityBtn')}
                            </button>
                          )}
                        </span>
                      ))}
                    </div>
                    {systemAdmin && (
                      <div className="sand-admin-card__actions">
                        <input
                          placeholder={t('adminConsole.deptIdentityProviderPlaceholder')}
                          value={identityProvider}
                          onChange={(e) => setIdentityProvider(e.target.value)}
                        />
                        <input
                          placeholder={t('adminConsole.deptIdentityExternalPlaceholder')}
                          value={identityExternalRef}
                          onChange={(e) => setIdentityExternalRef(e.target.value)}
                        />
                        <input
                          placeholder={t('adminConsole.deptIdentityLabelPlaceholder')}
                          value={identityLabel}
                          onChange={(e) => setIdentityLabel(e.target.value)}
                        />
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          disabled={!identityExternalRef.trim() || !identityLabel.trim()}
                          onClick={() =>
                            void runtime.mainRpc
                              .createDepartmentIdentity?.({
                                departmentId: dept.id,
                                provider: identityProvider.trim(),
                                external_ref: identityExternalRef.trim(),
                                display_label: identityLabel.trim(),
                                default_mailbox: false,
                              })
                              .then(() => {
                                setIdentityExternalRef('');
                                setIdentityLabel('');
                                return loadDeptGovernance(dept.id);
                              })
                          }
                        >
                          {t('adminConsole.deptCreateIdentityBtn')}
                        </button>
                      </div>
                    )}

                    <h4>{t('adminConsole.deptConnectorsTitle')}</h4>
                    <div className="sand-admin-badges">
                      {deptConnectors.map((conn) => {
                        const probe = connectorTests[conn.connector_id];
                        return (
                          <span key={conn.connector_id}>
                            {conn.mcp_server_id} ·{' '}
                            {t('adminConsole.deptConnectorOk', {
                              count: String(conn.ceilings.length),
                              runtime: conn.runtime_connected
                                ? t('adminConsole.deptRuntimeOnline')
                                : t('adminConsole.deptRuntimeOffline'),
                            })}
                            {probe ? ` (${probe.ok ? 'OK' : probe.status})` : ''}
                            <button
                              type="button"
                              className="sand-btn"
                              data-size="sm"
                              data-testid={`dept-test-conn-${conn.connector_id}`}
                              onClick={() =>
                                void runtime.mainRpc
                                  .testDepartmentConnector?.({
                                    departmentId: dept.id,
                                    connectorId: conn.connector_id,
                                  })
                                  .then((res) => {
                                    if (res) {
                                      setConnectorTests((prev) => ({
                                        ...prev,
                                        [conn.connector_id]: res,
                                      }));
                                    }
                                  })
                              }
                            >
                              {t('adminConsole.deptTestConnectorBtn')}
                            </button>
                          </span>
                        );
                      })}
                    </div>

                    <h4>{t('adminConsole.deptGrantsTitle')}</h4>
                    <div className="sand-admin-badges">
                      {Object.values(deptGrants)
                        .flat()
                        .map((grantRow) => (
                          <span key={grantRow.grant_id}>
                            {grantRow.agent_id} · {grantRow.action} ({grantRow.status})
                          </span>
                        ))}
                      {deptDelegations.map((delg) => (
                        <span key={delg.delegation_id}>
                          {delg.principal_id} → {delg.task_id} ({delg.status})
                          {delg.status === 'active' && (
                            <button
                              type="button"
                              className="sand-btn"
                              data-size="sm"
                              onClick={() =>
                                void runtime.mainRpc
                                  .revokeDepartmentDelegation?.({
                                    departmentId: dept.id,
                                    delegationId: delg.delegation_id,
                                  })
                                  .then(() => loadDeptGovernance(dept.id))
                              }
                            >
                              {t('adminConsole.deptDelegationRevokeBtn')}
                            </button>
                          )}
                        </span>
                      ))}
                    </div>
                    {Object.values(deptGrants).flat().length > 0 && (
                      <div className="sand-admin-card__actions">
                        <select
                          value={delegationGrantId}
                          onChange={(e) => setDelegationGrantId(e.target.value)}
                        >
                          <option value="">{t('adminConsole.deptGrantsTitle')}</option>
                          {Object.values(deptGrants)
                            .flat()
                            .filter((g) => g.status === 'active')
                            .map((g) => (
                              <option key={g.grant_id} value={g.grant_id}>
                                {g.agent_id} · {g.action}
                              </option>
                            ))}
                        </select>
                        <select
                          value={delegationPrincipalId}
                          onChange={(e) => setDelegationPrincipalId(e.target.value)}
                        >
                          <option value="">{t('adminConsole.adminSelectUser')}</option>
                          {dept.members
                            .filter((m) => m.principal_id !== principal?.id)
                            .map((m) => (
                              <option key={m.principal_id} value={m.principal_id}>
                                {principalsById.get(m.principal_id)?.display_name ?? m.principal_id}
                              </option>
                            ))}
                        </select>
                        <input
                          placeholder="task_id"
                          value={delegationTaskId}
                          onChange={(e) => setDelegationTaskId(e.target.value)}
                        />
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          disabled={!delegationGrantId || !delegationPrincipalId || !delegationTaskId.trim()}
                          onClick={() =>
                            void runtime.mainRpc
                              .createDepartmentDelegation?.({
                                departmentId: dept.id,
                                grant_id: delegationGrantId,
                                principal_id: delegationPrincipalId,
                                task_id: delegationTaskId.trim(),
                                trigger_source: 'routine',
                                expires_at_ms: Date.now() + 86_400_000,
                              })
                              .then(() => {
                                setDelegationTaskId('');
                                return loadDeptGovernance(dept.id);
                              })
                          }
                        >
                          {t('adminConsole.deptDelegationAddBtn')}
                        </button>
                      </div>
                    )}

                    <div className="sand-dept-tool-profiles" data-testid={`dept-tool-profiles-${dept.id}`}>
                      <h4>{t('toolsPolicy.deptJobProfilesTitle')}</h4>
                      {(() => {
                        const savedForJob = (deptToolProfiles?.department_id === dept.id
                          ? deptToolProfiles.profiles
                          : []
                        )
                          .filter((p) => p.job_code === deptToolJobCode)
                          .sort((a, b) => b.version - a.version);
                        const latestSaved: ToolProfileRevision | undefined = savedForJob[0];
                        const builtinTemplate = (deptToolProfiles?.department_id === dept.id
                          ? deptToolProfiles.builtin_templates
                          : []
                        ).find((p) => p.job_code === deptToolJobCode);
                        const activeProfile = latestSaved ?? builtinTemplate;
                        const knownJobs = Array.from(
                          new Set([
                            'dev',
                            'review',
                            'qa',
                            'docs',
                            'ops',
                            ...(deptToolProfiles?.profiles ?? []).map((p) => p.job_code),
                          ]),
                        );
                        return (
                          <>
                            <div className="sand-admin-card__actions">
                              <select
                                aria-label={t('toolsPolicy.jobCodeLabel')}
                                data-testid={`dept-tool-job-select-${dept.id}`}
                                value={deptToolJobCode}
                                onChange={(e) => setDeptToolJobCode(e.target.value)}
                              >
                                {knownJobs.map((jc) => (
                                  <option key={jc} value={jc}>
                                    {jc}
                                  </option>
                                ))}
                              </select>
                              {savedForJob.length > 0 && (
                                <span className="sand-tool-pill" data-testid={`dept-tool-rev-${dept.id}`}>
                                  v{latestSaved?.version ?? 0}
                                </span>
                              )}
                            </div>
                            {savedForJob.length > 1 && (
                              <div className="sand-admin-badges" data-testid={`dept-tool-history-${dept.id}`}>
                                {savedForJob.slice(1, 5).map((rev) => (
                                  <span key={`${rev.profile_id}-${rev.version}`}>
                                    v{rev.version} ({rev.change_reason})
                                    <button
                                      type="button"
                                      className="sand-btn"
                                      data-size="sm"
                                      data-testid={`dept-tool-rollback-${dept.id}-${rev.version}`}
                                      disabled={saving}
                                      onClick={() => {
                                        setSaving(true);
                                        void runtime
                                          .saveDepartmentToolProfile?.(dept.id, {
                                            job_code: deptToolJobCode,
                                            expected_revision: latestSaved?.version ?? 0,
                                            rollback_to_version: rev.version,
                                            selection_mode: 'explicit',
                                            allowed_tools: [],
                                            denied_tools: [],
                                            change_reason: `rollback to v${rev.version}`,
                                          })
                                          .then(() => loadDeptGovernance(dept.id))
                                          .finally(() => setSaving(false));
                                      }}
                                    >
                                      {t('toolsPolicy.rollbackVersionBtn', { version: String(rev.version) })}
                                    </button>
                                  </span>
                                ))}
                              </div>
                            )}
                            <ToolPolicyEditor
                              departmentId={dept.id}
                              jobCode={deptToolJobCode}
                              allowInherit={false}
                              initialSelectionMode={activeProfile?.selection_mode ?? 'explicit'}
                              initialAllowedTools={activeProfile?.allowed_tools ?? []}
                              initialDeniedTools={activeProfile?.denied_tools ?? []}
                              initialRevision={latestSaved?.version ?? 0}
                              sourceLabel={
                                latestSaved
                                  ? `dept:v${latestSaved.version}`
                                  : builtinTemplate
                                    ? 'builtin_template'
                                    : 'default'
                              }
                              testIdPrefix={`dept-tool-policy-${dept.id}`}
                              onSave={async (draft) => {
                                await runtime.saveDepartmentToolProfile?.(dept.id, {
                                  job_code: deptToolJobCode,
                                  name: `${dept.name} ${deptToolJobCode}`,
                                  expected_revision: latestSaved?.version ?? 0,
                                  selection_mode: draft.selection_mode,
                                  allowed_tools: draft.allowed_tools,
                                  denied_tools: draft.denied_tools,
                                  change_reason: draft.change_reason,
                                });
                                await loadDeptGovernance(dept.id);
                              }}
                            />
                          </>
                        );
                      })()}
                    </div>

                    <div
                      className="sand-dept-projects-section"
                      data-testid={`dept-projects-section-${dept.id}`}
                    >
                      <h4>{t('workspaceGovernance.projectsSectionTitle')}</h4>
                      {systemAdmin && (
                        <div className="sand-admin-card__actions">
                          {projectRoots.length > 0 ? (
                            <>
                              <select
                                data-testid={`dept-project-root-select-${dept.id}`}
                                aria-label={t('workspaceGovernance.projectRootLabel')}
                                value={projRootPick || projectRoots[0]?.resource_id || ''}
                                onChange={(e) => setProjRootPick(e.target.value)}
                              >
                                {projectRoots.map((r) => (
                                  <option key={r.resource_id} value={r.resource_id}>
                                    {r.name || r.resource_id}
                                  </option>
                                ))}
                              </select>
                              <input
                                data-testid={`dept-project-name-input-${dept.id}`}
                                placeholder={t('workspaceGovernance.projectNameLabel')}
                                value={projNameDraft}
                                onChange={(e) => setProjNameDraft(e.target.value)}
                              />
                              <select
                                data-testid={`dept-project-policy-select-${dept.id}`}
                                aria-label={t('workspaceGovernance.projectWritePolicyLabel')}
                                value={projWritePolicy}
                                onChange={(e) =>
                                  setProjWritePolicy(
                                    e.target.value as 'publish_via_copy' | 'read_only',
                                  )
                                }
                              >
                                <option value="publish_via_copy">
                                  {t('workspaceGovernance.writePolicyPublishCopy')}
                                </option>
                                <option value="read_only">
                                  {t('workspaceGovernance.writePolicyReadOnly')}
                                </option>
                              </select>
                              <button
                                type="button"
                                className="sand-btn"
                                data-size="sm"
                                data-testid={`dept-project-create-btn-${dept.id}`}
                                disabled={
                                  saving ||
                                  !(projRootPick || projectRoots[0]?.resource_id) ||
                                  dept.bots.length === 0
                                }
                                onClick={() => {
                                  const resId = projRootPick || projectRoots[0]?.resource_id;
                                  if (!resId || dept.bots.length === 0) return;
                                  setSaving(true);
                                  setError(null);
                                  const ownerId = dept.owner_principal_id || principal?.id || '';
                                  void runtime
                                    .createDepartmentProject?.(dept.id, {
                                      resource_id: resId,
                                      name: projNameDraft.trim() || undefined,
                                      write_policy: projWritePolicy,
                                      agents: dept.bots
                                        .filter((b) => b.status === 'active')
                                        .map((b) => b.agent_id),
                                      members: ownerId ? [{ principal_id: ownerId, role: 'owner' }] : [],
                                    })
                                    .then(() => {
                                      setProjNameDraft('');
                                      return loadDeptGovernance(dept.id);
                                    })
                                    .catch((err) =>
                                      setError(err instanceof Error ? err.message : String(err)),
                                    )
                                    .finally(() => setSaving(false));
                                }}
                              >
                                {t('workspaceGovernance.createProjectBtn')}
                              </button>
                            </>
                          ) : (
                            <span className="sand-admin-empty">
                              {t('workspaceGovernance.noProjectRoots')}
                            </span>
                          )}
                        </div>
                      )}

                      {deptProjects.filter((p) => p.department_id === dept.id).length === 0 ? (
                        <div className="sand-admin-empty">
                          {t('workspaceGovernance.noProjects')}
                        </div>
                      ) : (
                        deptProjects
                          .filter((p) => p.department_id === dept.id)
                          .map((proj) => {
                            const pickedUser =
                              projMemberUser[proj.id] ??
                              dept.members.find(
                                (m) => !proj.members.some((pm) => pm.principal_id === m.principal_id),
                              )?.principal_id ??
                              '';
                            const pickedRole = projMemberRole[proj.id] ?? 'editor';
                            return (
                              <div
                                key={proj.id}
                                className="sand-workspace-card"
                                data-testid={`dept-project-card-${proj.id}`}
                              >
                                <div className="sand-workspace-meta-row">
                                  <strong>{proj.name}</strong>
                                  <span className="sand-tool-pill">
                                    {proj.write_policy === 'read_only'
                                      ? t('workspaceGovernance.writePolicyReadOnly')
                                      : t('workspaceGovernance.writePolicyPublishCopy')}
                                  </span>
                                  <span>
                                    {t('workspaceGovernance.projectBotsLabel')}:{' '}
                                    {proj.allowed_bots.length}
                                  </span>
                                </div>
                                <div className="sand-admin-badges">
                                  {proj.members.map((pm) => (
                                    <span key={pm.principal_id}>
                                      {principalsById.get(pm.principal_id)?.display_name ??
                                        pm.principal_id}{' '}
                                      ({pm.role})
                                      {dept.can_manage && (
                                        <button
                                          type="button"
                                          className="sand-btn"
                                          data-size="sm"
                                          data-testid={`project-remove-member-${proj.id}-${pm.principal_id}`}
                                          disabled={saving}
                                          onClick={() => {
                                            setSaving(true);
                                            void runtime
                                              .removeProjectMember?.(proj.id, pm.principal_id)
                                              .then(() => loadDeptGovernance(dept.id))
                                              .finally(() => setSaving(false));
                                          }}
                                        >
                                          {t('workspaceGovernance.removeMemberBtn')}
                                        </button>
                                      )}
                                    </span>
                                  ))}
                                </div>
                                {dept.can_manage && (
                                  <div className="sand-admin-card__actions">
                                    <select
                                      data-testid={`project-policy-select-${proj.id}`}
                                      value={proj.write_policy}
                                      disabled={saving}
                                      onChange={(e) => {
                                        setSaving(true);
                                        void runtime
                                          .updateDepartmentProject?.(proj.id, {
                                            write_policy: e.target.value,
                                          })
                                          .then(() => loadDeptGovernance(dept.id))
                                          .finally(() => setSaving(false));
                                      }}
                                    >
                                      <option value="publish_via_copy">
                                        {t('workspaceGovernance.writePolicyPublishCopy')}
                                      </option>
                                      <option value="read_only">
                                        {t('workspaceGovernance.writePolicyReadOnly')}
                                      </option>
                                    </select>
                                    {dept.members.length > 0 && (
                                      <>
                                        <select
                                          data-testid={`project-member-user-${proj.id}`}
                                          value={pickedUser}
                                          onChange={(e) =>
                                            setProjMemberUser((prev) => ({
                                              ...prev,
                                              [proj.id]: e.target.value,
                                            }))
                                          }
                                        >
                                          <option value="">{t('adminConsole.adminSelectUser')}</option>
                                          {dept.members.map((m) => (
                                            <option key={m.principal_id} value={m.principal_id}>
                                              {principalsById.get(m.principal_id)?.display_name ??
                                                m.principal_id}
                                            </option>
                                          ))}
                                        </select>
                                        <select
                                          data-testid={`project-member-role-${proj.id}`}
                                          value={pickedRole}
                                          onChange={(e) =>
                                            setProjMemberRole((prev) => ({
                                              ...prev,
                                              [proj.id]: e.target.value,
                                            }))
                                          }
                                        >
                                          <option value="editor">
                                            {t('workspaceGovernance.roleEditor')}
                                          </option>
                                          <option value="viewer">
                                            {t('workspaceGovernance.roleViewer')}
                                          </option>
                                          <option value="owner">
                                            {t('workspaceGovernance.roleOwner')}
                                          </option>
                                        </select>
                                        <button
                                          type="button"
                                          className="sand-btn"
                                          data-size="sm"
                                          data-testid={`project-add-member-btn-${proj.id}`}
                                          disabled={saving || !pickedUser}
                                          onClick={() => {
                                            if (!pickedUser) return;
                                            setSaving(true);
                                            void runtime
                                              .upsertProjectMember?.(proj.id, pickedUser, pickedRole)
                                              .then(() => loadDeptGovernance(dept.id))
                                              .finally(() => setSaving(false));
                                          }}
                                        >
                                          {t('workspaceGovernance.addMemberBtn')}
                                        </button>
                                      </>
                                    )}
                                  </div>
                                )}
                              </div>
                            );
                          })
                      )}

                      {dept.can_manage && dept.bots.length > 0 && (
                        <div
                          className="sand-workspace-card"
                          data-testid={`dept-legacy-migration-${dept.id}`}
                        >
                          <strong>{t('workspaceGovernance.legacyMigrationTitle')}</strong>
                          {dept.bots.map((botRow) => {
                            const prev = legacyPreviews[botRow.agent_id];
                            const migRes = legacyResults[botRow.agent_id];
                            return (
                              <div key={botRow.agent_id} className="sand-workspace-meta-row">
                                <span>
                                  {botRow.agent_id} ({botRow.job_code})
                                </span>
                                <button
                                  type="button"
                                  className="sand-btn"
                                  data-size="sm"
                                  data-testid={`legacy-preview-btn-${botRow.agent_id}`}
                                  disabled={saving}
                                  onClick={() => {
                                    void runtime
                                      .getLegacyWorkspaceMigrationPreview?.(botRow.agent_id)
                                      .then((r) =>
                                        setLegacyPreviews((cur) => ({
                                          ...cur,
                                          [botRow.agent_id]: r,
                                        })),
                                      )
                                      .catch((err) =>
                                        setError(err instanceof Error ? err.message : String(err)),
                                      );
                                  }}
                                >
                                  {t('workspaceGovernance.previewMigrationBtn')}
                                </button>
                                <button
                                  type="button"
                                  className="sand-btn"
                                  data-size="sm"
                                  data-testid={`legacy-migrate-btn-${botRow.agent_id}`}
                                  disabled={saving || (prev ? !prev.can_migrate : false)}
                                  onClick={() => {
                                    setSaving(true);
                                    void runtime
                                      .migrateLegacyWorkspace?.(botRow.agent_id, {
                                        target_kind: 'managed_git_repo',
                                        confirm_switch: true,
                                      })
                                      .then((r) =>
                                        setLegacyResults((cur) => ({
                                          ...cur,
                                          [botRow.agent_id]: r,
                                        })),
                                      )
                                      .catch((err) =>
                                        setError(err instanceof Error ? err.message : String(err)),
                                      )
                                      .finally(() => setSaving(false));
                                  }}
                                >
                                  {t('workspaceGovernance.migrateConfirmBtn')}
                                </button>
                                <button
                                  type="button"
                                  className="sand-btn"
                                  data-size="sm"
                                  data-testid={`legacy-rollback-btn-${botRow.agent_id}`}
                                  disabled={saving}
                                  onClick={() => {
                                    setSaving(true);
                                    void runtime
                                      .migrateLegacyWorkspace?.(botRow.agent_id, {
                                        rollback: true,
                                      })
                                      .then((r) =>
                                        setLegacyResults((cur) => ({
                                          ...cur,
                                          [botRow.agent_id]: r,
                                        })),
                                      )
                                      .catch((err) =>
                                        setError(err instanceof Error ? err.message : String(err)),
                                      )
                                      .finally(() => setSaving(false));
                                  }}
                                >
                                  {t('workspaceGovernance.rollbackMigrationBtn')}
                                </button>
                                {prev && (
                                  <span data-testid={`legacy-preview-summary-${botRow.agent_id}`}>
                                    {t('workspaceGovernance.migrationPreviewSummary', {
                                      files: String(prev.file_count),
                                      bytes: String(prev.total_bytes),
                                      active: String(prev.active_session_count),
                                    })}
                                    {!prev.can_migrate &&
                                      ` · ${t('workspaceGovernance.migrationBlockedActive')}`}
                                  </span>
                                )}
                                {migRes && (
                                  <span
                                    className="sand-tool-status"
                                    data-testid={`legacy-migrate-result-${botRow.agent_id}`}
                                  >
                                    {t('workspaceGovernance.migrationCompleted', {
                                      count: String(migRes.copied_files),
                                      backupId: migRes.backup_id,
                                    })}
                                  </span>
                                )}
                              </div>
                            );
                          })}
                        </div>
                      )}

                      {dept.can_manage && (
                        <div
                          className="sand-dept-projects-section"
                          data-testid={`dept-collab-matrix-${dept.id}`}
                        >
                          <h4>{t('botCollab.matrixSectionTitle')}</h4>
                          {deptCollabPolicies.filter((p) => p.department_id === dept.id).length === 0 ? (
                            <p className="sand-hint">{t('botCollab.matrixEmpty')}</p>
                          ) : (
                            <div className="sand-collab-list">
                              {deptCollabPolicies
                                .filter((p) => p.department_id === dept.id)
                                .map((rule) => (
                                  <div
                                    key={`${rule.source_job_code}->${rule.target_job_code}`}
                                    className="sand-collab-thread-row"
                                    data-testid={`collab-policy-row-${rule.source_job_code}-${rule.target_job_code}`}
                                  >
                                    <div>
                                      <strong>
                                        {rule.source_job_code} → {rule.target_job_code}
                                      </strong>
                                      <small>
                                        {t('botCollab.maxTurnsLabel')}: {rule.max_turns_per_task} ·{' '}
                                        {t('botCollab.maxDepthLabel')}: {rule.max_depth} ·{' '}
                                        {t('botCollab.maxFanoutLabel')}: {rule.max_fanout}
                                      </small>
                                    </div>
                                    <div className="sand-workspace-meta-row">
                                      <span className="sand-tool-pill">
                                        {rule.allowed ? t('botCollab.allowedLabel') : 'Blocked'}
                                      </span>
                                      {rule.allow_service_trigger && (
                                        <span className="sand-tool-pill">
                                          {t('botCollab.serviceTriggerLabel')}
                                        </span>
                                      )}
                                    </div>
                                  </div>
                                ))}
                            </div>
                          )}

                          <div className="sand-collab-matrix-grid">
                            <CardField label={t('botCollab.sourceJobLabel')}>
                              <input
                                data-testid={`collab-src-input-${dept.id}`}
                                value={collabSrcJob}
                                onChange={(e) => setCollabSrcJob(e.target.value)}
                              />
                            </CardField>
                            <CardField label={t('botCollab.targetJobLabel')}>
                              <input
                                data-testid={`collab-dst-input-${dept.id}`}
                                value={collabDstJob}
                                onChange={(e) => setCollabDstJob(e.target.value)}
                              />
                            </CardField>
                            <CardField label={t('botCollab.maxTurnsLabel')}>
                              <input
                                type="number"
                                min={1}
                                max={64}
                                data-testid={`collab-turns-input-${dept.id}`}
                                value={collabMaxTurns}
                                onChange={(e) => setCollabMaxTurns(Number(e.target.value) || 1)}
                              />
                            </CardField>
                            <CardField label={t('botCollab.maxDepthLabel')}>
                              <input
                                type="number"
                                min={0}
                                max={16}
                                data-testid={`collab-depth-input-${dept.id}`}
                                value={collabMaxDepth}
                                onChange={(e) => setCollabMaxDepth(Number(e.target.value) || 0)}
                              />
                            </CardField>
                          </div>

                          <div className="sand-admin-card__actions">
                            <label className="sand-collab-check">
                              <input
                                type="checkbox"
                                data-testid={`collab-allowed-check-${dept.id}`}
                                checked={collabAllowed}
                                onChange={(e) => setCollabAllowed(e.target.checked)}
                              />
                              <span>{t('botCollab.allowedLabel')}</span>
                            </label>
                            <label className="sand-collab-check">
                              <input
                                type="checkbox"
                                data-testid={`collab-service-check-${dept.id}`}
                                checked={collabServiceTrigger}
                                onChange={(e) => setCollabServiceTrigger(e.target.checked)}
                              />
                              <span>{t('botCollab.serviceTriggerLabel')}</span>
                            </label>
                            <button
                              type="button"
                              className="sand-btn"
                              data-size="sm"
                              data-variant="primary"
                              data-testid={`collab-policy-save-btn-${dept.id}`}
                              disabled={saving || !collabSrcJob.trim() || !collabDstJob.trim()}
                              onClick={() => {
                                setSaving(true);
                                setError(null);
                                setCollabSavedDept(null);
                                void runtime
                                  .updateCollabPolicies?.(dept.id, [
                                    {
                                      source_job_code: collabSrcJob.trim(),
                                      target_job_code: collabDstJob.trim(),
                                      allowed: collabAllowed,
                                      allow_service_trigger: collabServiceTrigger,
                                      max_turns_per_task: collabMaxTurns,
                                      max_depth: collabMaxDepth,
                                      max_fanout: collabMaxFanout,
                                      max_tokens_per_task: collabMaxTokens,
                                    },
                                  ])
                                  .then((updated) => {
                                    setDeptCollabPolicies(updated ?? []);
                                    setCollabSavedDept(dept.id);
                                  })
                                  .catch((err) =>
                                    setError(err instanceof Error ? err.message : String(err)),
                                  )
                                  .finally(() => setSaving(false));
                              }}
                            >
                              {saving ? t('botCollab.savingPolicy') : t('botCollab.savePolicyBtn')}
                            </button>
                            {collabSavedDept === dept.id && (
                              <span
                                className="sand-tool-status"
                                data-testid={`collab-policy-saved-${dept.id}`}
                              >
                                {t('botCollab.policySaved')}
                              </span>
                            )}
                          </div>
                        </div>
                      )}
                    </div>

                    <div className="sand-admin-subpanel" data-testid={`dept-workflows-${dept.id}`}>
                      <div className="sand-admin-subpanel__head">
                        <strong>{t('stageF.workflowsTitle')}</strong>
                      </div>
                      <div className="sand-stagef-section">
                        {deptWorkflows.length === 0 ? (
                          <div className="sand-admin-empty">{t('stageF.workflowsEmpty')}</div>
                        ) : (
                          deptWorkflows.map((wf) => (
                            <div
                              key={`${wf.definition_id}@${wf.version}`}
                              className="sand-stagef-row"
                              data-testid={`dept-wf-item-${wf.definition_id}`}
                            >
                              <div>
                                <strong>
                                  {wf.name} ({wf.definition_id} v{wf.version})
                                </strong>
                                <small>{wf.status}</small>
                              </div>
                              {wf.status === 'published' && (
                                <button
                                  type="button"
                                  className="sand-btn"
                                  data-size="sm"
                                  data-testid={`run-wf-btn-${wf.definition_id}`}
                                  disabled={saving}
                                  onClick={() => {
                                    setSaving(true);
                                    setError(null);
                                    void runtime
                                      .startDepartmentWorkflowRun?.({
                                        departmentId: dept.id,
                                        definitionId: wf.definition_id,
                                        version: wf.version,
                                      })
                                      .then(() => loadDeptGovernance(dept.id))
                                      .catch((err) =>
                                        setError(err instanceof Error ? err.message : String(err)),
                                      )
                                      .finally(() => setSaving(false));
                                  }}
                                >
                                  {t('stageF.runWorkflowBtn')}
                                </button>
                              )}
                            </div>
                          ))
                        )}

                        {(dept.can_manage || systemAdmin) && (
                          <div className="sand-stagef-section">
                            <div className="sand-stagef-input-row">
                              <input
                                className="sand-input"
                                data-testid={`wf-id-input-${dept.id}`}
                                placeholder={t('stageF.workflowIdPlaceholder')}
                                value={wfIdDraft}
                                onChange={(e) => setWfIdDraft(e.target.value)}
                              />
                              <input
                                className="sand-input"
                                data-testid={`wf-name-input-${dept.id}`}
                                placeholder={t('stageF.workflowNamePlaceholder')}
                                value={wfNameDraft}
                                onChange={(e) => setWfNameDraft(e.target.value)}
                              />
                            </div>
                            <textarea
                              className="sand-stagef-textarea"
                              data-testid={`wf-script-input-${dept.id}`}
                              placeholder={t('stageF.workflowScriptPlaceholder')}
                              value={wfScriptDraft}
                              onChange={(e) => setWfScriptDraft(e.target.value)}
                            />
                            <button
                              type="button"
                              className="sand-btn"
                              data-variant="primary"
                              data-size="sm"
                              data-testid={`publish-wf-btn-${dept.id}`}
                              disabled={saving || !wfIdDraft.trim() || !wfNameDraft.trim()}
                              onClick={() => {
                                setSaving(true);
                                setError(null);
                                void runtime
                                  .registerDepartmentWorkflow?.({
                                    departmentId: dept.id,
                                    definition_id: wfIdDraft.trim(),
                                    name: wfNameDraft.trim(),
                                    script_body: wfScriptDraft.trim(),
                                    status: 'published',
                                  })
                                  .then(() => {
                                    setWfIdDraft('');
                                    setWfNameDraft('');
                                    setWfSavedDept(dept.id);
                                    return loadDeptGovernance(dept.id);
                                  })
                                  .catch((err) =>
                                    setError(err instanceof Error ? err.message : String(err)),
                                  )
                                  .finally(() => setSaving(false));
                              }}
                            >
                              {saving ? t('stageF.savingWorkflow') : t('stageF.registerWorkflowBtn')}
                            </button>
                            {wfSavedDept === dept.id && (
                              <span className="sand-tool-status">{t('stageF.workflowSaved')}</span>
                            )}
                          </div>
                        )}

                        <strong>{t('stageF.workflowRunsTitle')}</strong>
                        {deptWorkflowRuns.length === 0 ? (
                          <div className="sand-admin-empty">{t('stageF.workflowRunsEmpty')}</div>
                        ) : (
                          deptWorkflowRuns.slice(0, 6).map((run) => (
                            <div
                              key={run.workflow_run_id}
                              className="sand-stagef-row"
                              data-testid={`dept-wf-run-${run.workflow_run_id}`}
                            >
                              <div>
                                <strong>{run.definition_id}</strong>
                                <small style={{ overflowWrap: 'anywhere' }}>{run.workflow_run_id}</small>
                                {run.parent_workflow_run_id && <small style={{ overflowWrap: 'anywhere' }}>
                                  {t('stageF.parent', { id: run.parent_workflow_run_id })}
                                </small>}
                                <small>
                                  {t('stageF.workflowRunMeta', {
                                    version: String(run.definition_version),
                                    tokens: String(run.tokens_used ?? '—'),
                                    state: label(run.state),
                                  })}
                                </small>
                              </div>
                              <div className="sand-workspace-meta-row">
                                {['queued', 'running', 'waiting_approval'].includes(run.state) && (
                                  <button
                                    type="button"
                                    className="sand-btn"
                                    data-size="sm"
                                    data-testid={`cancel-wf-run-${run.workflow_run_id}`}
                                    disabled={saving}
                                    onClick={() => {
                                      setSaving(true);
                                      void runtime
                                        .cancelWorkflowRun?.(run.workflow_run_id)
                                        .then(() => loadDeptGovernance(dept.id))
                                        .finally(() => setSaving(false));
                                    }}
                                  >
                                    {t('stageF.cancelRunBtn')}
                                  </button>
                                )}
                                {['cancelled', 'failed', 'needs_review'].includes(run.state) && (
                                  <button
                                    type="button"
                                    className="sand-btn"
                                    data-size="sm"
                                    data-testid={`resume-wf-run-${run.workflow_run_id}`}
                                    disabled={saving}
                                    onClick={() => {
                                      setSaving(true);
                                      void runtime
                                        .resumeWorkflowRun?.(run.workflow_run_id)
                                        .then(() => loadDeptGovernance(dept.id))
                                        .catch(() => setError(t('stageF.failed')))
                                        .finally(() => setSaving(false));
                                    }}
                                  >
                                    {t('stageF.resumeRunBtn')}
                                  </button>
                                )}
                                {['completed','cancelled','failed','needs_review','budget_exceeded'].includes(run.state) && (
                                  <button type="button" className="sand-btn" data-size="sm"
                                    data-testid={`rerun-wf-run-${run.workflow_run_id}`} disabled={saving}
                                    onClick={() => {
                                      if (!window.confirm(t('stageF.rerunConfirm'))) return;
                                      setSaving(true);
                                      void runtime.startDepartmentWorkflowRun({
                                        departmentId: dept.id, definitionId: run.definition_id,
                                        version: run.definition_version, args: run.args,
                                      }).then(() => loadDeptGovernance(dept.id))
                                        .catch(() => setError(t('stageF.failed')))
                                        .finally(() => setSaving(false));
                                    }}>{t('stageF.rerun')}</button>
                                )}
                              </div>
                            </div>
                          ))
                        )}

                        <strong>{t('stageF.maintenanceTitle')}</strong>
                        {deptMaintenanceItems.length === 0 ? (
                          <div className="sand-admin-empty">{t('stageF.maintenanceEmpty')}</div>
                        ) : (
                          deptMaintenanceItems.map((item) => (
                            <div
                              key={item.item_id ?? item.item_key}
                              className="sand-stagef-row"
                              data-testid={`dept-maint-item-${item.item_id ?? item.item_key}`}
                            >
                              <div>
                                <strong>{item.title ?? [item.package_name, item.advisory_id].join(' · ')}</strong>
                                <small>
                                  {[item.kind, item.severity, item.state ?? item.status].filter(Boolean).map(label).join(' · ')}
                                </small>
                              </div>
                            </div>
                          ))
                        )}
                      </div>
                    </div>
                  </div>
                )}
              </div>
            );
          })}
          {departments.length === 0 && (
            <div className="sand-admin-empty">{t('adminConsole.adminNoResults')}</div>
          )}
        </div>
      )}

      {tab === 'devices' && (systemAdmin ? <DesktopPanel key={principal?.id}/> : isDeptAdmin ? <RestrictedRules key={principal?.id}/> : null)}
      {tab === 'ops' && (
        <div className="sand-admin-list" data-testid="admin-ops-panel">
          {!opsOverview ? (
            <div className="sand-admin-empty">{t('adminConsole.adminNoResults')}</div>
          ) : (
            <>
              <div className="sand-admin-toolbar">
                <span>
                  {opsOverview.draining
                    ? t('adminConsole.opsDrainActive')
                    : t('adminConsole.opsDrainInactive')}
                </span>
                {systemAdmin && (
                  <button
                    type="button"
                    className="sand-btn"
                    data-size="sm"
                    data-testid="ops-drain-toggle-btn"
                    disabled={saving}
                    onClick={() => {
                      setSaving(true);
                      void runtime
                        .setDaemonDrain(!Boolean(opsOverview.draining))
                        .then(() => load())
                        .finally(() => setSaving(false));
                    }}
                  >
                    {opsOverview.draining
                      ? t('adminConsole.opsDrainDisableBtn')
                      : t('adminConsole.opsDrainEnableBtn')}
                  </button>
                )}
              </div>
              <div className="sand-admin-stats">
                <div className="sand-admin-stat" data-testid="ops-pool-card">
                  <strong>{opsOverview.inference_pool.running}</strong>
                  <span>{t('adminConsole.opsPoolLoad')}</span>
                  <small>
                    {t('adminConsole.opsRunningPending', {
                      running: String(opsOverview.inference_pool.running),
                      pending: String(opsOverview.inference_pool.pending),
                      maxInFlight: String(opsOverview.inference_pool.max_in_flight),
                      maxPending: String(opsOverview.inference_pool.max_pending),
                    })}
                  </small>
                </div>
                <div className="sand-admin-stat" data-testid="ops-queue-card">
                  <strong>
                    {opsOverview.queue_summary.queued_runs +
                      opsOverview.queue_summary.waiting_approval_runs +
                      opsOverview.queue_summary.waiting_child_runs}
                  </strong>
                  <small>{t('stageF.age', { ms: String(opsOverview.queue_summary.max_queue_age_ms ?? '—') })}</small>
                  <span>{t('adminConsole.opsQueueSummary')}</span>
                  <small>
                    {t('adminConsole.opsQueueStats', {
                      queued: String(opsOverview.queue_summary.queued_runs),
                      waitingApproval: String(opsOverview.queue_summary.waiting_approval_runs),
                      waitingChild: String(opsOverview.queue_summary.waiting_child_runs),
                      failures: String(opsOverview.queue_summary.recent_failures_24h),
                    })}
                  </small>
                </div>
                <div className="sand-admin-stat" data-testid="ops-storage-card">
                  <strong>{label(opsOverview.storage.backup_status)}</strong>
                  <small>{t('stageF.backup', { date: opsOverview.storage.latest_backup_at_ms == null ? '—'
                    : new Date(opsOverview.storage.latest_backup_at_ms).toLocaleString(locale) })}</small>
                  <span>{t('adminConsole.adminOps')}</span>
                  <small>
                    {opsOverview.storage.shared_blobs_bytes !== undefined
                      ? t('stageF.opsSharedStorageDetail', {
                          dbBytes: String(opsOverview.storage.db_bytes),
                          blobBytes: String(opsOverview.storage.shared_blobs_bytes),
                          freeBytes:
                            opsOverview.storage.free_disk_bytes != null
                              ? `${opsOverview.storage.free_disk_bytes} B`
                              : t('stageF.opsUnknownDisk'),
                        })
                      : t('adminConsole.opsStorageStatus', {
                          bytes: String(opsOverview.storage.db_bytes),
                          status: label(opsOverview.storage.backup_status),
                        })}
                  </small>
                </div>
                {opsOverview.failure_breakdown && (
                  <div className="sand-admin-stat" data-testid="ops-failure-breakdown-card">
                    <strong>
                      {opsOverview.failure_breakdown.failed +
                        opsOverview.failure_breakdown.needs_review +
                        opsOverview.failure_breakdown.budget_exceeded}
                    </strong>
                    <span>{t('stageF.opsFailureBreakdownTitle')}</span>
                    <small>
                      {t('stageF.opsFailureBreakdownDetail', {
                        failed: String(opsOverview.failure_breakdown.failed),
                        needsReview: String(opsOverview.failure_breakdown.needs_review),
                        budget: String(opsOverview.failure_breakdown.budget_exceeded),
                      })}
                    </small>
                  </div>
                )}
                {opsOverview.reliability && (
                  <div className="sand-admin-stat" data-testid="ops-reliability">
                    <strong>{opsOverview.reliability.segments}</strong>
                    <span>{t('adminConsole.segmentCount')}</span>
                    <small>{t('adminConsole.reliability',{continued:String(opsOverview.reliability.continued),paused:String(opsOverview.reliability.paused),pending:String(opsOverview.reliability.unconfirmed)})}</small>
                  </div>
                )}
                {opsOverview.bot_collab_health && (
                  <div className="sand-admin-stat" data-testid="ops-collab-health-card">
                    <strong>{opsOverview.bot_collab_health.open_conversations}</strong>
                    <span>{t('stageF.opsCollabHealthTitle')}</span>
                    <small>
                      {t('stageF.opsCollabHealthDetail', {
                        open: String(opsOverview.bot_collab_health.open_conversations),
                        escalated: String(opsOverview.bot_collab_health.escalated_conversations),
                        queued: String(opsOverview.bot_collab_health.queued_deliveries),
                        review: String(opsOverview.bot_collab_health.needs_review_deliveries),
                      })}
                    </small>
                  </div>
                )}
              </div>

              {opsOverview.departments.map((deptStat) => (
                <div
                  className="sand-admin-card"
                  key={deptStat.department_id}
                  data-testid={`ops-dept-${deptStat.department_id}`}
                >
                  <div className="sand-admin-card__head">
                    <div>
                      <strong>{deptStat.department_name}</strong>
                      <span>
                        {t('adminConsole.opsSuccessRate', {
                          rate: String(deptStat.success_rate_pct),
                          completed: String(deptStat.completed_runs),
                          total: String(deptStat.total_runs),
                        })}
                        {' · '}
                        {t('adminConsole.opsPendingApprovals', {
                          approvals: String(deptStat.pending_approvals ?? 0),
                          active: String(deptStat.running_runs ?? deptStat.active_runs),
                        })}
                      </span>
                      <small>
                        {t('adminConsole.opsQueueStats', {
                          queued: String(deptStat.queued_runs ?? 0),
                          waitingApproval: String(deptStat.waiting_approval_runs ?? 0),
                          waitingChild: String(deptStat.waiting_child_runs ?? 0),
                          failures: String(deptStat.failed_runs_24h ?? deptStat.failed_runs),
                        })}
                      </small>
                    </div>
                  </div>
                </div>
              ))}
            </>
          )}
        </div>
      )}

      {overview && overview.personal_bots.length > 0 && (
        <div className="sand-admin-personal">
          <span>{t('adminConsole.adminPersonalBots')}</span>
          <span>{overview.personal_bots.length}</span>
        </div>
      )}
      {systemAdmin && showImport && tab === 'users' && (
        <BulkUserImportDialog
          principals={overview?.users.map((user) => user.principal) ?? state.principals}
          onClose={() => setShowImport(false)}
          onImported={async () => {
            await Promise.all([load(), runtime.refreshAuthAndCatalog()]);
          }}
        />
      )}
    </div>
  );
};
