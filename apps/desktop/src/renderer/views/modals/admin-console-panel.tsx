import React from 'react';
import type {
  AdminOpsOverview,
  AdminSystemOverview,
  AdminUserSummary,
  AgentProfile,
  DepartmentView,
  PrincipalRecord,
  SystemRole,
} from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { useI18n } from '../../i18n/index.js';
import {
  CardField,
  IconButton,
  PasswordField,
  SearchField,
  SegmentedControl,
} from '../../components/index.js';
import { canConfigureSystem, canCreateTeamBot } from '../../bot-config-navigation/index.js';
import { BulkUserImportDialog } from './bulk-user-import-dialog.js';
import { profileSaveError } from './profile-save-error.js';

type Tab = 'users' | 'bots' | 'groups' | 'departments' | 'ops';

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
  const { t } = useI18n();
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
      ? selectedTab === 'ops' || selectedTab === 'bots' || selectedTab === 'departments'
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
  const [deptMemberPick, setDeptMemberPick] = React.useState<Record<string, string>>({});
  const [deptBotPick, setDeptBotPick] = React.useState<Record<string, string>>({});
  const [deptJobCode, setDeptJobCode] = React.useState<Record<string, string>>({});

  const load = React.useCallback(async () => {
    try {
      const [sysNext, deptsNext] = await Promise.all([
        systemAdmin ? runtime.mainRpc.getAdminSystemOverview?.() : Promise.resolve(null),
        runtime.mainRpc.listDepartments?.(),
      ]);
      if (sysNext) setOverview(sysNext);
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
        reason: 'admin_console_rotate',
        expected_revision: dept.revision,
      });
      await load();
      await runtime.refreshAuthAndCatalog();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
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
                  { value: 'users', label: t('adminConsole.adminUsers') },
                  { value: 'bots', label: t('adminConsole.adminBots') },
                  { value: 'groups', label: t('adminConsole.adminGroups') },
                  { value: 'departments', label: t('adminConsole.adminDepartments') },
                  { value: 'ops', label: t('adminConsole.adminOps') },
                ]
              : [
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
            .map((bot) => (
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
              </div>
            </div>
          ))}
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

          {departments.map((dept) => {
            const statusLabel =
              dept.status === 'active'
                ? t('adminConsole.deptStatusActive')
                : dept.status === 'disabled'
                  ? t('adminConsole.deptStatusDisabled')
                  : t('adminConsole.deptStatusDraft');
            const leaderBot = teamBotsList.find((b) => b.id === dept.leader_agent_id);
            const deptUsers = overview?.users.map((u) => u.principal) ?? state.principals;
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

                  <select
                    value={deptLeaderPick[dept.id] ?? ''}
                    onChange={(e) =>
                      setDeptLeaderPick((prev) => ({ ...prev, [dept.id]: e.target.value }))
                    }
                    aria-label={t('adminConsole.deptLeaderLabel')}
                  >
                    <option value="">{t('adminConsole.deptLeaderLabel')}</option>
                    {teamBotsList.map((bot) => (
                      <option key={bot.id} value={bot.id}>
                        {bot.name} (@{bot.handle})
                      </option>
                    ))}
                  </select>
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
                </div>
              </div>
            );
          })}
          {departments.length === 0 && (
            <div className="sand-admin-empty">{t('adminConsole.adminNoResults')}</div>
          )}
        </div>
      )}

      {tab === 'ops' && (
        <div className="sand-admin-list" data-testid="admin-ops-panel">
          {!opsOverview ? (
            <div className="sand-admin-empty">{t('adminConsole.adminNoResults')}</div>
          ) : (
            <>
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
                  <strong>{opsOverview.storage.backup_status}</strong>
                  <span>{t('adminConsole.adminOps')}</span>
                  <small>
                    {t('adminConsole.opsStorageStatus', {
                      bytes: String(opsOverview.storage.db_bytes),
                      status: opsOverview.storage.backup_status,
                    })}
                  </small>
                </div>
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
                      </span>
                      <small>
                        {t('adminConsole.opsQueueStats', {
                          queued: String(opsOverview.queue_summary.queued_runs),
                          waitingApproval: String(opsOverview.queue_summary.waiting_approval_runs),
                          waitingChild: String(deptStat.active_runs),
                          failures: String(deptStat.failed_runs),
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
