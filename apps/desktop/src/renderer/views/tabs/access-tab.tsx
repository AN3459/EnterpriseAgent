import React, { useEffect, useState } from 'react';
import type { AgentProfile } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageAgentProfile } from '../../bot-config-navigation/index.js';
import { CardBox } from '../../components/index.js';

export const AccessTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const editable = canManageAgentProfile(agent, state.activePrincipalId);

  const [managers, setManagers] = useState<string[]>(agent.managers);
  const [approvers, setApprovers] = useState<string[]>(agent.approver_ids);
  const [allowCollabRoutines, setAllowCollabRoutines] = useState(agent.allow_collaborator_routines);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setManagers(agent.managers);
    setApprovers(agent.approver_ids);
    setAllowCollabRoutines(agent.allow_collaborator_routines);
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
      });
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}>
      <CardBox title="Ownership & RBAC Policy">
        <div style={{ fontSize: '12px', color: 'var(--text-dim)', marginBottom: '6px' }}>
          Owner: <strong>{agent.owner_display_name}</strong> ({agent.owner_id})
        </div>

        {agent.kind === 'personal' ? (
          <div style={{ fontSize: '12px', color: 'var(--text-dim)' }}>
            Personal Assistants are private 1:1 workspaces. Use “Promote / Clone to Team Bot” in
            Overview to share with collaborators.
          </div>
        ) : (
          <>
            <div style={{ fontSize: '12px', fontWeight: 600, marginTop: '6px' }}>
              Co-Managers (can edit config, secrets & publish)
            </div>
            {state.principals.map((p) => {
              const isOwner = p.id === agent.owner_id;
              return (
                <label key={`mgr-${p.id}`} className="checkbox-row">
                  <input
                    type="checkbox"
                    disabled={!editable || isOwner}
                    checked={isOwner || managers.includes(p.id)}
                    onChange={() => toggleId(managers, p.id, setManagers)}
                  />
                  <span>
                    {p.display_name} ({p.role_title})
                  </span>
                </label>
              );
            })}

            <div style={{ fontSize: '12px', fontWeight: 600, marginTop: '10px' }}>
              Designated Approvers (can approve Shell / Write / Egress escalation)
            </div>
            {state.principals.map((p) => (
              <label key={`apr-${p.id}`} className="checkbox-row">
                <input
                  type="checkbox"
                  disabled={!editable}
                  checked={approvers.includes(p.id)}
                  onChange={() => toggleId(approvers, p.id, setApprovers)}
                />
                <span>
                  {p.display_name} ({p.role_title})
                </span>
              </label>
            ))}

            <label className="checkbox-row" style={{ marginTop: '8px' }}>
              <input
                type="checkbox"
                disabled={!editable}
                checked={allowCollabRoutines}
                onChange={(e) => setAllowCollabRoutines(e.target.checked)}
              />
              <span>Allow any collaborator to register scheduled / webhook routines</span>
            </label>

            {editable && (
              <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: '8px' }}>
                <button
                  type="button"
                  className="btn-primary-sm"
                  disabled={saving}
                  onClick={() => void handleSave()}
                >
                  {saving ? 'Saving…' : 'Save Permissions'}
                </button>
              </div>
            )}
          </>
        )}
      </CardBox>
    </div>
  );
};
