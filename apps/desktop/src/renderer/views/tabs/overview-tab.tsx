import React, { useEffect, useState } from 'react';
import type { AgentMode, AgentProfile, SecurityPreset } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { canManageAgentProfile } from '../../bot-config-navigation/index.js';
import {
  AgentAvatar,
  CardField,
  CardItem,
  CardItems,
  GROK_AVATAR_COLORS,
  GROK_AVATAR_SHAPES,
  normalizeGrokColor,
  normalizeGrokShape,
} from '../../components/index.js';

export const OverviewTab: React.FC<{ agent: AgentProfile }> = ({ agent }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const editable = canManageAgentProfile(agent, state.activePrincipalId);

  const [name, setName] = useState(agent.name);
  const [handle, setHandle] = useState(agent.handle);
  const [description, setDescription] = useState(agent.description);
  const [instructions, setInstructions] = useState(agent.instructions);
  const [avatarShape, setAvatarShape] = useState(() =>
    normalizeGrokShape(agent.avatar_shape, agent.id),
  );
  const [avatarColor, setAvatarColor] = useState(
    () => normalizeGrokColor(agent.avatar_color, agent.id).id,
  );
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
    setAvatarShape(normalizeGrokShape(agent.avatar_shape, agent.id));
    setAvatarColor(normalizeGrokColor(agent.avatar_color, agent.id).id);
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
        avatar_shape: avatarShape,
        avatar_color: avatarColor,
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
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      {!editable && (
        <div className="sand-readonly-note">
          Read-only view: only owner ({agent.owner_display_name}) or managers can modify this agent.
        </div>
      )}

      <div style={{ display: 'flex', alignItems: 'center', gap: '16px' }}>
        <AgentAvatar
          shape={avatarShape}
          color={avatarColor}
          seed={agent.id}
          size="lg"
          name={name}
          followPointer
        />
        <div style={{ flex: 1, display: 'flex', flexDirection: 'column', gap: '8px' }}>
          <div className="sand-picker-grid">
            {GROK_AVATAR_COLORS.map((c) => (
              <button
                key={c.id}
                type="button"
                className="sand-swatch-btn"
                data-active={avatarColor === c.id}
                disabled={!editable}
                title={c.label}
                style={{ background: c.value }}
                onClick={() => setAvatarColor(c.id)}
              />
            ))}
          </div>
          <div className="sand-picker-grid">
            {GROK_AVATAR_SHAPES.map((s) => (
              <button
                key={s}
                type="button"
                className="sand-shape-btn"
                data-active={avatarShape === s}
                disabled={!editable}
                title={s}
                onClick={() => setAvatarShape(s)}
              >
                <AgentAvatar shape={s} color={avatarColor} seed={agent.id} size="sm" />
              </button>
            ))}
          </div>
        </div>
      </div>

      <div className="sand-row-2">
        <CardField label="Display Name">
          <input disabled={!editable} value={name} onChange={(e) => setName(e.target.value)} />
        </CardField>
        <CardField label="Handle">
          <input disabled={!editable} value={handle} onChange={(e) => setHandle(e.target.value)} />
        </CardField>
      </div>

      <CardField label="Description">
        <input
          disabled={!editable}
          value={description}
          onChange={(e) => setDescription(e.target.value)}
        />
      </CardField>

      <div className="sand-row-2">
        <CardField label="Default Mode">
          <select
            disabled={!editable}
            value={defaultMode}
            onChange={(e) => setDefaultMode(e.target.value as AgentMode)}
          >
            <option value="plan">Plan (Read-first)</option>
            <option value="execute">Execute (Writes enabled)</option>
          </select>
        </CardField>
        <CardField label="Security Preset">
          <select
            disabled={!editable}
            value={defaultSecurity}
            onChange={(e) => setDefaultSecurity(e.target.value as SecurityPreset)}
          >
            <option value="auto_safe">Auto Safe</option>
            <option value="strict_ask">Strict Ask</option>
            <option value="full_auto">Full Auto</option>
          </select>
        </CardField>
      </div>

      {agent.kind === 'team_bot' && (
        <CardField label="Service Account Label" hint="Host-brokered credential identity">
          <input
            disabled={!editable}
            value={serviceAccountLabel}
            placeholder="sec-bot@org"
            onChange={(e) => setServiceAccountLabel(e.target.value)}
          />
        </CardField>
      )}

      <label className="sand-checkbox-row">
        <input
          type="checkbox"
          disabled={!editable}
          checked={isolateWorktree}
          onChange={(e) => setIsolateWorktree(e.target.checked)}
        />
        <span>Isolate every thread inside its own Git Worktree branch</span>
      </label>

      <CardField label="System Instructions" asTextarea>
        <textarea
          className="sand-field-textarea"
          rows={4}
          disabled={!editable}
          value={instructions}
          onChange={(e) => setInstructions(e.target.value)}
        />
      </CardField>

      {editable && (
        <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
          <button
            type="button"
            className="sand-btn"
            data-variant="primary"
            disabled={saving}
            onClick={() => void handleSave()}
          >
            {saving ? 'Saving…' : 'Save Changes'}
          </button>
        </div>
      )}

      <CardItems title="Lifecycle">
        {agent.kind === 'team_bot' && editable && (
          <CardItem
            title={agent.published ? 'Published to workspace' : 'Draft visibility'}
            description="Toggle org-wide teammate visibility"
            trailing={
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                onClick={() => void runtime.togglePublished(agent)}
              >
                {agent.published ? 'Unpublish' : 'Publish'}
              </button>
            }
          />
        )}
        {agent.kind === 'personal' && (
          <CardItem
            title="Promote to Team Bot"
            description="Clone instructions and skills into a shared digital teammate"
            trailing={
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                onClick={() => {
                  runtime.openModal(null);
                  void runtime.clonePersonalToTeam(agent.id);
                }}
              >
                Clone
              </button>
            }
          />
        )}
        {editable && (
          <CardItem
            title="Delete Agent"
            description="Permanently remove this agent and detach its settings"
            trailing={
              <button
                type="button"
                className="sand-btn"
                data-variant="danger"
                data-size="sm"
                onClick={() => {
                  runtime.openModal(null);
                  void runtime.deleteAgent(agent.id);
                }}
              >
                Delete
              </button>
            }
          />
        )}
      </CardItems>
    </div>
  );
};
