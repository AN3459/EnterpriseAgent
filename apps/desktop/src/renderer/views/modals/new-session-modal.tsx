import React, { useState } from 'react';
import type { AgentMode, SecurityPreset } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { AgentAvatar, CardDialog, CardField } from '../../components/index.js';

export const NewSessionModal: React.FC<{ agentId: string }> = ({ agentId }) => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const agent = state.agents.find((a) => a.id === agentId);

  const [title, setTitle] = useState('');
  const [cwd, setCwd] = useState(state.defaultWorkspace);
  const [mode, setMode] = useState<AgentMode>(agent?.default_mode ?? 'plan');
  const [security, setSecurity] = useState<SecurityPreset>(agent?.default_security ?? 'auto_safe');
  const [useWorktree, setUseWorktree] = useState(agent?.isolate_worktree ?? false);
  const [busy, setBusy] = useState(false);

  const handleBrowse = async () => {
    const picked = await runtime.mainRpc.pickWorkspaceDirectory();
    if (picked) setCwd(picked);
  };

  const handleCreate = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!cwd.trim() || busy) return;
    setBusy(true);
    try {
      await runtime.createSession({
        agentId,
        cwd: cwd.trim(),
        title: title.trim() || undefined,
        mode,
        security,
        useWorktree,
      });
    } catch (err) {
      runtime.setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <CardDialog
      title={
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: '10px' }}>
          {agent && (
            <AgentAvatar
              shape={agent.avatar_shape}
              color={agent.avatar_color}
              seed={agent.id}
              size="sm"
              name={agent.name}
            />
          )}
          <span>New Thread · {agent?.name ?? agentId}</span>
        </span>
      }
      onClose={() => runtime.openModal(null)}
    >
      <form
        onSubmit={(e) => void handleCreate(e)}
        style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}
      >
        <CardField label="Thread Title">
          <input
            placeholder="Optional title (auto-generated if blank)"
            value={title}
            onChange={(e) => setTitle(e.target.value)}
          />
        </CardField>

        <div style={{ display: 'flex', alignItems: 'flex-end', gap: '8px' }}>
          <div style={{ flex: 1 }}>
            <CardField label="Workspace Directory">
              <input required value={cwd} onChange={(e) => setCwd(e.target.value)} />
            </CardField>
          </div>
          <button
            type="button"
            className="sand-btn"
            style={{ height: '36px' }}
            onClick={() => void handleBrowse()}
          >
            Browse…
          </button>
        </div>

        <div className="sand-row-2">
          <CardField label="Execution Mode">
            <select value={mode} onChange={(e) => setMode(e.target.value as AgentMode)}>
              <option value="plan">Plan (Read-only)</option>
              <option value="execute">Execute (Mutations allowed)</option>
            </select>
          </CardField>
          <CardField label="Security Preset">
            <select
              value={security}
              onChange={(e) => setSecurity(e.target.value as SecurityPreset)}
            >
              <option value="auto_safe">Auto Safe</option>
              <option value="strict_ask">Strict Ask</option>
              <option value="full_auto">Full Auto</option>
            </select>
          </CardField>
        </div>

        <label className="sand-checkbox-row">
          <input
            type="checkbox"
            checked={useWorktree}
            onChange={(e) => setUseWorktree(e.target.checked)}
          />
          <span>Provision isolated Git Worktree branch for this thread</span>
        </label>

        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: '8px', marginTop: '6px' }}>
          <button type="button" className="sand-btn" onClick={() => runtime.openModal(null)}>
            Cancel
          </button>
          <button type="submit" className="sand-btn" data-variant="primary" disabled={busy}>
            {busy ? 'Creating…' : 'Start Thread'}
          </button>
        </div>
      </form>
    </CardDialog>
  );
};
