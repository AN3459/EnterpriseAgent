import React, { useState } from 'react';
import type { AgentKind, AgentMode, SecurityPreset } from '../../../shared/ea-types.js';
import { useAppRuntime } from '../../app-runtime/index.js';
import { AgentAvatar, FieldRow } from '../../components/index.js';

export const CreateAgentModal: React.FC<{ defaultKind: AgentKind }> = ({ defaultKind }) => {
  const runtime = useAppRuntime();
  const [kind, setKind] = useState<AgentKind>(defaultKind);
  const [name, setName] = useState('');
  const [handle, setHandle] = useState('');
  const [description, setDescription] = useState('');
  const [instructions, setInstructions] = useState('');
  const [avatarShape, setAvatarShape] = useState(
    defaultKind === 'team_bot' ? 'shield' : 'sparkles',
  );
  const [avatarColor, setAvatarColor] = useState(defaultKind === 'team_bot' ? 'purple' : 'blue');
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
    <div className="modal-backdrop" onClick={() => runtime.openModal(null)}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}>
          <h3 style={{ margin: 0 }}>Create Agent</h3>
          <AgentAvatar shape={avatarShape} color={avatarColor} size="md" name={name || 'Preview'} />
        </div>

        <form
          onSubmit={(e) => void handleSubmit(e)}
          style={{ display: 'flex', flexDirection: 'column', gap: '10px', marginTop: '12px' }}
        >
          <div className="row-2">
            <FieldRow label="Archetype">
              <select
                className="input"
                value={kind}
                onChange={(e) => {
                  const next = e.target.value as AgentKind;
                  setKind(next);
                  setIsolateWorktree(next === 'team_bot');
                  setAvatarShape(next === 'team_bot' ? 'shield' : 'sparkles');
                  setAvatarColor(next === 'team_bot' ? 'purple' : 'blue');
                }}
              >
                <option value="personal">Personal Assistant (1:1)</option>
                <option value="team_bot">Team Bot (Shared Worker)</option>
              </select>
            </FieldRow>
            <FieldRow label="Display Name">
              <input
                className="input"
                required
                placeholder={kind === 'team_bot' ? 'OSS Security Fixer' : 'Research Copilot'}
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </FieldRow>
          </div>

          <div className="row-3">
            <FieldRow label="Handle">
              <input
                className="input"
                placeholder="sec-fixer"
                value={handle}
                onChange={(e) => setHandle(e.target.value)}
              />
            </FieldRow>
            <FieldRow label="Emblem">
              <select
                className="input"
                value={avatarShape}
                onChange={(e) => setAvatarShape(e.target.value)}
              >
                <option value="sparkles">Sparkles</option>
                <option value="shield">Shield</option>
                <option value="hex">Hexagon</option>
                <option value="diamond">Diamond</option>
                <option value="orb">Orb</option>
              </select>
            </FieldRow>
            <FieldRow label="Color">
              <select
                className="input"
                value={avatarColor}
                onChange={(e) => setAvatarColor(e.target.value)}
              >
                <option value="blue">Blue</option>
                <option value="purple">Purple</option>
                <option value="green">Green</option>
                <option value="amber">Amber</option>
              </select>
            </FieldRow>
          </div>

          <FieldRow label="Summary">
            <input
              className="input"
              placeholder="What this agent specializes in…"
              value={description}
              onChange={(e) => setDescription(e.target.value)}
            />
          </FieldRow>

          <div className="row-2">
            <FieldRow label="Default Mode">
              <select
                className="input"
                value={defaultMode}
                onChange={(e) => setDefaultMode(e.target.value as AgentMode)}
              >
                <option value="plan">Plan</option>
                <option value="execute">Execute</option>
              </select>
            </FieldRow>
            <FieldRow label="Default Security">
              <select
                className="input"
                value={defaultSecurity}
                onChange={(e) => setDefaultSecurity(e.target.value as SecurityPreset)}
              >
                <option value="auto_safe">Auto Safe</option>
                <option value="strict_ask">Strict Ask</option>
                <option value="full_auto">Full Auto</option>
              </select>
            </FieldRow>
          </div>

          {kind === 'team_bot' && (
            <FieldRow label="Service Account Label">
              <input
                className="input"
                placeholder="e.g. sec-bot@org"
                value={serviceAccountLabel}
                onChange={(e) => setServiceAccountLabel(e.target.value)}
              />
            </FieldRow>
          )}

          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={isolateWorktree}
              onChange={(e) => setIsolateWorktree(e.target.checked)}
            />
            <span>Run sessions inside isolated Git Worktree branches</span>
          </label>

          <FieldRow label="System Instructions">
            <textarea
              className="input"
              rows={4}
              placeholder="Operating guardrails, tools to prefer, escalation policy…"
              value={instructions}
              onChange={(e) => setInstructions(e.target.value)}
            />
          </FieldRow>

          <div
            style={{ display: 'flex', justifyContent: 'flex-end', gap: '8px', marginTop: '6px' }}
          >
            <button
              type="button"
              className="btn-outline-sm"
              onClick={() => runtime.openModal(null)}
            >
              Cancel
            </button>
            <button type="submit" className="btn-primary-sm" disabled={submitting}>
              {submitting ? 'Creating…' : 'Create Agent'}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
