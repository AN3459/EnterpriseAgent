import React, { useState } from 'react';
import type { AgentKind, AgentMode, SecurityPreset } from '../../../shared/ea-types.js';
import { useAppRuntime } from '../../app-runtime/index.js';
import {
  AgentAvatar,
  CardDialog,
  CardField,
  GROK_AVATAR_COLORS,
  GROK_AVATAR_SHAPES,
  SegmentedControl,
} from '../../components/index.js';
import type { GrokAvatarShape } from '../../components/index.js';

export const CreateAgentModal: React.FC<{ defaultKind: AgentKind }> = ({ defaultKind }) => {
  const runtime = useAppRuntime();
  const [kind, setKind] = useState<AgentKind>(defaultKind);
  const [name, setName] = useState('');
  const [handle, setHandle] = useState('');
  const [description, setDescription] = useState('');
  const [instructions, setInstructions] = useState('');
  const [avatarShape, setAvatarShape] = useState<GrokAvatarShape>(
    defaultKind === 'team_bot' ? 'shield' : 'sparkle',
  );
  const [avatarColor, setAvatarColor] = useState(defaultKind === 'team_bot' ? 'violet' : 'blue');
  const [defaultMode, setDefaultMode] = useState<AgentMode>('plan');
  const [defaultSecurity, setDefaultSecurity] = useState<SecurityPreset>('auto_safe');
  const [isolateWorktree, setIsolateWorktree] = useState(defaultKind === 'team_bot');
  const [serviceAccountLabel, setServiceAccountLabel] = useState('');
  const [submitting, setSubmitting] = useState(false);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || submitting) return;
    setSubmitting(true);
    try {
      await runtime.createAgent({
        kind,
        name: name.trim(),
        handle: handle.trim() || undefined,
        description: description.trim(),
        instructions: instructions.trim(),
        avatar_shape: avatarShape,
        avatar_color: avatarColor,
        default_mode: defaultMode,
        default_security: defaultSecurity,
        isolate_worktree: isolateWorktree,
        service_account_label: serviceAccountLabel.trim() || null,
      });
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <CardDialog
      title={kind === 'team_bot' ? 'New Team Bot' : 'New Personal Assistant'}
      onClose={() => runtime.openModal(null)}
    >
      <form
        onSubmit={(e) => void handleSubmit(e)}
        style={{ display: 'flex', flexDirection: 'column', gap: '14px' }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: '16px' }}>
          <AgentAvatar
            shape={avatarShape}
            color={avatarColor}
            seed={handle || name || 'new-agent'}
            size="lg"
            name={name || 'Preview'}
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
                  title={s}
                  onClick={() => setAvatarShape(s)}
                >
                  <AgentAvatar shape={s} color={avatarColor} size="sm" />
                </button>
              ))}
            </div>
          </div>
        </div>

        <SegmentedControl
          ariaLabel="Agent Archetype"
          value={kind}
          options={[
            { value: 'personal', label: 'Personal Assistant' },
            { value: 'team_bot', label: 'Team Bot' },
          ]}
          onChange={(next) => {
            setKind(next);
            setIsolateWorktree(next === 'team_bot');
            setAvatarShape(next === 'team_bot' ? 'shield' : 'sparkle');
            setAvatarColor(next === 'team_bot' ? 'violet' : 'blue');
          }}
        />

        <div className="sand-row-2">
          <CardField label="Display Name">
            <input
              required
              placeholder={kind === 'team_bot' ? 'OSS Security Fixer' : 'Research Copilot'}
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </CardField>
          <CardField label="Handle">
            <input
              placeholder="sec-fixer"
              value={handle}
              onChange={(e) => setHandle(e.target.value)}
            />
          </CardField>
        </div>

        <CardField label="Summary">
          <input
            placeholder="What this teammate specializes in…"
            value={description}
            onChange={(e) => setDescription(e.target.value)}
          />
        </CardField>

        <div className="sand-row-2">
          <CardField label="Default Mode">
            <select
              value={defaultMode}
              onChange={(e) => setDefaultMode(e.target.value as AgentMode)}
            >
              <option value="plan">Plan (Read-first)</option>
              <option value="execute">Execute (Writes enabled)</option>
            </select>
          </CardField>
          <CardField label="Default Security">
            <select
              value={defaultSecurity}
              onChange={(e) => setDefaultSecurity(e.target.value as SecurityPreset)}
            >
              <option value="auto_safe">Auto Safe</option>
              <option value="strict_ask">Strict Ask</option>
              <option value="full_auto">Full Auto</option>
            </select>
          </CardField>
        </div>

        {kind === 'team_bot' && (
          <CardField label="Service Account Label" hint="Host-brokered credential identity">
            <input
              placeholder="sec-bot@org"
              value={serviceAccountLabel}
              onChange={(e) => setServiceAccountLabel(e.target.value)}
            />
          </CardField>
        )}

        <label className="sand-checkbox-row">
          <input
            type="checkbox"
            checked={isolateWorktree}
            onChange={(e) => setIsolateWorktree(e.target.checked)}
          />
          <span>Run threads inside isolated Git Worktree branches</span>
        </label>

        <CardField label="System Instructions" asTextarea>
          <textarea
            className="sand-field-textarea"
            rows={3}
            placeholder="Operating guardrails, tools to prefer, escalation policy…"
            value={instructions}
            onChange={(e) => setInstructions(e.target.value)}
          />
        </CardField>

        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: '8px', marginTop: '4px' }}>
          <button type="button" className="sand-btn" onClick={() => runtime.openModal(null)}>
            Cancel
          </button>
          <button type="submit" className="sand-btn" data-variant="primary" disabled={submitting}>
            {submitting ? 'Creating…' : 'Create'}
          </button>
        </div>
      </form>
    </CardDialog>
  );
};
