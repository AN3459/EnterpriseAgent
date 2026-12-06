import React, { useEffect, useState } from 'react';
import type { AgentProfile, BotAccessGrant, BotVisibility } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canConfigureSystem, canManageTeamBot } from '../../bot-config-navigation/index.js';
import { CardField, CardItem, CardItems } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export const AccessTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const currentPrincipal = state.authSession?.principal ?? null;
  const isSysAdmin = canConfigureSystem(currentPrincipal);
  const editable = canManageTeamBot(agent, currentPrincipal);
  const canTransferOwner = isSysAdmin || agent.owner_id === currentPrincipal?.id;
  const [managerQuery, setManagerQuery] = React.useState('');
  const [newOwnerId, setNewOwnerId] = React.useState(agent.owner_id);

  const [managers, setManagers] = useState<string[]>(agent.managers);
  const [approvers, setApprovers] = useState<string[]>(agent.approver_ids);
  const [allowCollabRoutines, setAllowCollabRoutines] = useState(agent.allow_collaborator_routines);
  const [visibility, setVisibility] = useState<BotVisibility>(agent.visibility ?? 'organization');
  const [grants, setGrants] = useState<BotAccessGrant[]>(agent.access_grants ?? []);
  const [allowMemberAdd, setAllowMemberAdd] = useState(agent.allow_member_add_bot ?? true);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setManagers(agent.managers);
    setApprovers(agent.approver_ids);
    setAllowCollabRoutines(agent.allow_collaborator_routines);
    setVisibility(agent.visibility ?? 'organization');
    setGrants(agent.access_grants ?? []);
    setAllowMemberAdd(agent.allow_member_add_bot ?? true);
    setNewOwnerId(agent.owner_id);
  }, [agent]);

  const toggleId = (list: string[], id: string, setter: (next: string[]) => void) => {
    setter(list.includes(id) ? list.filter((x) => x !== id) : [...list, id]);
  };

  const handleSave = async () => {
    if (!editable || saving) return;
    setSaving(true);
    try {
      await runtime.updateAgent(agent.id, {
        managers,
        approver_ids: approvers,
        allow_collaborator_routines: allowCollabRoutines,
        visibility,
        access_grants: grants.filter((g) => g.subject_id.trim().length > 0),
        allow_member_add_bot: allowMemberAdd,
      });
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      <CardItems title={t('tabs.access.ownership')}>
        <CardItem
          title={agent.owner_display_name}
          description={t('tabs.access.ownerId', { id: agent.owner_id })}
        />
        {canTransferOwner && agent.kind !== 'personal' && (
          <div className="sand-row-2">
            <CardField label={t('tabs.access.newOwner')}>
              <select
                value={newOwnerId}
                onChange={(e) => setNewOwnerId(e.target.value)}
                aria-label={t('tabs.access.newOwner')}
              >
                {state.principals.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.display_name} ({p.employee_id})
                  </option>
                ))}
              </select>
            </CardField>
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              disabled={!newOwnerId || newOwnerId === agent.owner_id}
              onClick={() => {
                void runtime.mainRpc
                  .transferAgentOwner({
                    agentId: agent.id,
                    newOwnerId,
                    keepPreviousAsManager: true,
                  })
                  .then(() => runtime.refreshAll())
                  .catch((err) =>
                    runtime.setError(err instanceof Error ? err.message : String(err)),
                  );
              }}
            >
              {t('tabs.access.transfer')}
            </button>
          </div>
        )}
      </CardItems>

      {agent.kind === 'personal' ? (
        <div style={{ fontSize: '13px', color: 'var(--sand-text-secondary)' }}>
          {t('tabs.access.personalNote')}
        </div>
      ) : (
        <>
          <CardItems title={t('tabs.access.coManagers')}>
            <input
              value={managerQuery}
              onChange={(e) => setManagerQuery(e.target.value)}
              placeholder={t('tabs.access.searchManagers')}
              aria-label={t('tabs.access.searchManagers')}
            />
            {state.principals
              .filter((p) => {
                const q = managerQuery.trim().toLowerCase();
                return (
                  !q ||
                  [p.display_name, p.employee_id, p.department, p.email]
                    .join(' ')
                    .toLowerCase()
                    .includes(q)
                );
              })
              .map((p) => {
                const isOwner = p.id === agent.owner_id;
                const isGlobal = p.system_role === 'system_admin' || p.system_role === 'team_bot_admin';
                const isScoped = managers.includes(p.id);
                return (
                  <CardItem
                    key={`mgr-${p.id}`}
                    title={p.display_name}
                    description={`${p.employee_id || p.id} · ${p.department || '—'} · ${p.role_title || '—'}${
                      isGlobal
                        ? ` · ${t('tabs.access.globalAdminBadge')}`
                        : isScoped
                          ? ` · ${t('tabs.access.scopedAdminBadge')}`
                          : ''
                    }`}
                    trailing={
                      <input
                        type="checkbox"
                        disabled={!editable || isOwner}
                        checked={isOwner || isScoped}
                        onChange={() => toggleId(managers, p.id, setManagers)}
                      />
                    }
                  />
                );
              })}
          </CardItems>

          <CardItems title={t('tabs.access.approvers')}>
            {state.principals.map((p) => (
              <CardItem
                key={`apr-${p.id}`}
                title={p.display_name}
                description={p.role_title}
                trailing={
                  <input
                    type="checkbox"
                    disabled={!editable}
                    checked={approvers.includes(p.id)}
                    onChange={() => toggleId(approvers, p.id, setApprovers)}
                  />
                }
              />
            ))}
          </CardItems>

          <CardItems title={t('tabs.access.visibility')}>
            <div className="sand-row-2">
              <CardField label={t('tabs.access.visibility')}>
                <select
                  value={visibility}
                  disabled={!editable}
                  onChange={(e) => setVisibility(e.target.value as BotVisibility)}
                >
                  <option value="private">{t('tabs.access.visibilityPrivate')}</option>
                  <option value="restricted">{t('tabs.access.visibilityRestricted')}</option>
                  <option value="department">{t('tabs.access.visibilityDepartment')}</option>
                  <option value="organization">{t('tabs.access.visibilityOrganization')}</option>
                </select>
              </CardField>
            </div>
            {grants.map((grant, index) => (
              <div className="sand-row-2" key={`grant-${index}`}>
                <CardField label={t('tabs.access.grantSubject')}>
                  {grant.subject_kind === 'user' ? (
                    <select
                      value={grant.subject_id}
                      disabled={!editable}
                      onChange={(e) => {
                        const next = [...grants];
                        next[index] = { ...grant, subject_id: e.target.value };
                        setGrants(next);
                      }}
                    >
                      <option value="">{t('tabs.access.selectUser')}</option>
                      {state.principals.map((p) => (
                        <option key={p.id} value={p.id}>
                          {p.display_name} ({p.employee_id})
                        </option>
                      ))}
                    </select>
                  ) : grant.subject_kind === 'department' ? (
                    <input
                      list="ea-access-departments"
                      value={grant.subject_id}
                      disabled={!editable}
                      placeholder={t('tabs.access.selectDepartment')}
                      onChange={(e) => {
                        const next = [...grants];
                        next[index] = { ...grant, subject_id: e.target.value };
                        setGrants(next);
                      }}
                    />
                  ) : (
                    <input
                      value={grant.subject_id || '*'}
                      disabled
                      onChange={(e) => {
                        const next = [...grants];
                        next[index] = { ...grant, subject_id: e.target.value };
                        setGrants(next);
                      }}
                    />
                  )}
                </CardField>
                <CardField label={t('tabs.access.grantRole')}>
                  <div style={{ display: 'flex', gap: '6px' }}>
                    <select
                      value={grant.subject_kind}
                      disabled={!editable}
                      onChange={(e) => {
                        const next = [...grants];
                        next[index] = {
                          ...grant,
                          subject_kind: e.target.value as BotAccessGrant['subject_kind'],
                        };
                        setGrants(next);
                      }}
                    >
                      <option value="user">{t('tabs.access.subjectUser')}</option>
                      <option value="department">{t('tabs.access.subjectDepartment')}</option>
                      <option value="organization">{t('tabs.access.subjectOrganization')}</option>
                    </select>
                    <select
                      value={grant.role}
                      disabled={!editable}
                      onChange={(e) => {
                        const next = [...grants];
                        next[index] = {
                          ...grant,
                          role: e.target.value as BotAccessGrant['role'],
                        };
                        setGrants(next);
                      }}
                    >
                      <option value="manager">{t('tabs.access.roleManager')}</option>
                      <option value="collaborator">{t('tabs.access.roleCollaborator')}</option>
                      <option value="viewer">{t('tabs.access.roleViewer')}</option>
                    </select>
                    {editable && (
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        onClick={() => setGrants(grants.filter((_, i) => i !== index))}
                      >
                        {t('common.remove')}
                      </button>
                    )}
                  </div>
                </CardField>
              </div>
            ))}
            {editable && (
              <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() =>
                    setGrants([
                      ...grants,
                      { subject_kind: 'user', subject_id: '', role: 'collaborator' },
                    ])
                  }
                >
                  {t('tabs.access.addGrant')}
                </button>
              </div>
            )}
          </CardItems>

          {agent.kind === 'group' && (
            <label className="sand-checkbox-row">
              <input
                type="checkbox"
                disabled={!editable}
                checked={allowMemberAdd}
                onChange={(e) => setAllowMemberAdd(e.target.checked)}
              />
              <span>{t('tabs.access.allowMemberAdd')}</span>
            </label>
          )}

          <label className="sand-checkbox-row">
            <input
              type="checkbox"
              disabled={!editable}
              checked={allowCollabRoutines}
              onChange={(e) => setAllowCollabRoutines(e.target.checked)}
            />
            <span>{t('tabs.access.allowRoutines')}</span>
          </label>

          {editable && (
            <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
              <button
                type="button"
                className="sand-btn"
                data-variant="primary"
                disabled={saving}
                onClick={() => void handleSave()}
              >
                {saving ? t('tabs.access.saving') : t('tabs.access.save')}
              </button>
            </div>
          )}
          <datalist id="ea-access-departments">
            {[...new Set(state.principals.map((p) => p.department).filter(Boolean))].map((d) => (
              <option key={d} value={d} />
            ))}
          </datalist>
        </>
      )}
    </div>
  );
};
