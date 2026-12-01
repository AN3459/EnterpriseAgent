import React, { useEffect, useState } from 'react';
import type { AgentMode, AgentProfile, SecurityPreset } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageAgentProfile } from '../../bot-config-navigation/index.js';
import { CardBox, FieldRow } from '../../components/index.js';

export const OverviewTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const editable = canManageAgentProfile(agent, state.activePrincipalId);

  const [name, setName] = useState(agent.name);
  const [handle, setHandle] = useState(agent.handle);
  const [description, setDescription] = useState(agent.description);
  const [instructions, setInstructions] = useState(agent.instructions);
  const [defaultMode, setDefaultMode] = useState<AgentMode>(agent.default_mode);
  const [defaultSecurity, setDefaultSecurity] = useState<SecurityPreset>(agent.default_security);
  const [isolateWorktree, setIsolateWorktree] = useState(agent.isolate_worktree);
  const [serviceAccountLabel, setServiceAccountLabel] = useState(agent.service_account_label ?? '');
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    setName(agent.name);
    setHandle(agent.handle);
    setDescription(agent.description);
    setInstructions(agent.instructions);
    setDefaultMode(agent.default_mode);
    setDefaultSecurity(agent.default_security);
    setIsolateWorktree(agent.isolate_worktree);
    setServiceAccountLabel(agent.service_account_label ?? '');
  }, [agent]);

  const handleSave = async () => {
    if (!editable || saving) return;
    setSaving(true);
    try {
      await runtime.updateAgent(agent.id, {
        name: name.trim() || agent.name,
        handle: handle.trim() || agent.handle,
        description,
        instructions,
        default_mode: defaultMode,
        default_security: defaultSecurity,
        isolate_worktree: isolateWorktree,
        service_account_label: serviceAccountLabel.trim(),
      });
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}>
      {!editable && (
        <div className="readonly-banner">
          Read-only view: only owner ({agent.owner_display_name}) or managers can modify this agent.
        </div>
      )}

      <CardBox
        title="Profile & Runtime"
        action={
          agent.kind === 'team_bot' && editable ? (
            <button
              type="button"
              className="btn-outline-sm"
              onClick={() => void runtime.togglePublished(agent)}
            >
              {agent.published ? 'Unpublish' : 'Publish to Org'}
            </button>
          ) : undefined
        }
      >
        <div className="row-2">
          <FieldRow label="Name">
            <input
              className="input"
              disabled={!editable}
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </FieldRow>
          <FieldRow label="Handle">
            <input
              className="input"
              disabled={!editable}
              value={handle}
              onChange={(e) => setHandle(e.target.value)}
            />
          </FieldRow>
        </div>

        <FieldRow label="Description">
          <input
            className="input"
            disabled={!editable}
            value={description}
            onChange={(e) => setDescription(e.target.value)}
          />
        </FieldRow>

        <div className="row-2">
          <FieldRow label="Default Mode">
            <select
              className="input"
              disabled={!editable}
              value={defaultMode}
              onChange={(e) => setDefaultMode(e.target.value as AgentMode)}
            >
              <option value="plan">Plan (Read-first)</option>
              <option value="execute">Execute (Writes enabled)</option>
            </select>
          </FieldRow>
          <FieldRow label="Default Security">
            <select
              className="input"
              disabled={!editable}
              value={defaultSecurity}
              onChange={(e) => setDefaultSecurity(e.target.value as SecurityPreset)}
            >
              <option value="auto_safe">Auto Safe</option>
              <option value="strict_ask">Strict Ask</option>
              <option value="full_auto">Full Auto</option>
            </select>
          </FieldRow>
        </div>

        {agent.kind === 'team_bot' && (
          <FieldRow label="Service Account Label" hint="Host-brokered credential identity">
            <input
              className="input"
              disabled={!editable}
              value={serviceAccountLabel}
              placeholder="e.g. sec-bot@org"
              onChange={(e) => setServiceAccountLabel(e.target.value)}
            />
          </FieldRow>
        )}

        <label className="checkbox-row">
          <input
            type="checkbox"
            disabled={!editable}
            checked={isolateWorktree}
            onChange={(e) => setIsolateWorktree(e.target.checked)}
          />
          <span>Isolate each thread inside a dedicated Git Worktree</span>
        </label>

        <FieldRow label="System Instructions">
          <textarea
            className="input"
            rows={5}
            disabled={!editable}
            value={instructions}
            onChange={(e) => setInstructions(e.target.value)}
          />
        </FieldRow>

        {editable && (
          <div
            style={{ display: 'flex', justifyContent: 'flex-end', gap: '8px', marginTop: '4px' }}
          >
            <button
              type="button"
              className="btn-primary-sm"
              disabled={saving}
              onClick={() => void handleSave()}
            >
              {saving ? 'Saving…' : 'Save Profile'}
            </button>
          </div>
        )}
      </CardBox>

      <CardBox title="Lifecycle Actions">
        <div style={{ display: 'flex', gap: '8px', flexWrap: 'wrap' }}>
          {agent.kind === 'personal' && (
            <button
              type="button"
              className="btn-outline-sm"
              onClick={() => void runtime.clonePersonalToTeam(agent.id)}
            >
              Promote / Clone to Team Bot
            </button>
          )}
          {editable && (
            <button
              type="button"
              className="btn-danger-sm"
              onClick={() => void runtime.deleteAgent(agent.id)}
            >
              Delete Agent
            </button>
          )}
        </div>
      </CardBox>
    </div>
  );
};
