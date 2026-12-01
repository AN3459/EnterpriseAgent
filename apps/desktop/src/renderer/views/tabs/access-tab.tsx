import React, { useEffect, useState } from 'react';
import type { AgentProfile } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageAgentProfile } from '../../bot-config-navigation/index.js';
import { CardItem, CardItems } from '../../components/index.js';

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
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      <CardItems title="Ownership">
        <CardItem
          title={agent.owner_display_name}
          description={`Owner principal ID: ${agent.owner_id}`}
        />
      </CardItems>

      {agent.kind === 'personal' ? (
        <div style={{ fontSize: '13px', color: 'var(--sand-text-secondary)' }}>
          Personal Assistants are private 1:1 workspaces. Use “Promote to Team Bot” in Overview to
          collaborate with teammates.
        </div>
      ) : (
        <>
          <CardItems title="Co-Managers">
            {state.principals.map((p) => {
              const isOwner = p.id === agent.owner_id;
              return (
                <CardItem
                  key={`mgr-${p.id}`}
                  title={p.display_name}
                  description={`${p.role_title} · ${p.id}`}
                  trailing={
                    <input
                      type="checkbox"
                      disabled={!editable || isOwner}
                      checked={isOwner || managers.includes(p.id)}
                      onChange={() => toggleId(managers, p.id, setManagers)}
                    />
                  }
                />
              );
            })}
          </CardItems>

          <CardItems title="Designated Approvers">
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

          <label className="sand-checkbox-row">
            <input
              type="checkbox"
              disabled={!editable}
              checked={allowCollabRoutines}
              onChange={(e) => setAllowCollabRoutines(e.target.checked)}
            />
            <span>Allow any collaborator to register scheduled or webhook routines</span>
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
                {saving ? 'Saving…' : 'Save Permissions'}
              </button>
            </div>
          )}
        </>
      )}
    </div>
  );
};
