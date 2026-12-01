import React, { useState } from 'react';
import type { AgentMode, SecurityPreset } from '../../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../../app-runtime/index.js';
import { FieldRow } from '../../components/index.js';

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
    <div className="modal-backdrop" onClick={() => runtime.openModal(null)}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <h3 style={{ margin: '0 0 12px' }}>New Thread · {agent?.name ?? agentId}</h3>

        <form
          onSubmit={(e) => void handleCreate(e)}
          style={{ display: 'flex', flexDirection: 'column', gap: '10px' }}
        >
          <FieldRow label="Thread Title">
            <input
              className="input"
              placeholder="Optional title (auto-generated if blank)"
              value={title}
              onChange={(e) => setTitle(e.target.value)}
            />
          </FieldRow>

          <FieldRow label="Workspace Repository / Directory">
            <div className="row-pick">
              <input
                className="input"
                required
                value={cwd}
                onChange={(e) => setCwd(e.target.value)}
              />
              <button type="button" className="btn-outline-sm" onClick={() => void handleBrowse()}>
                Browse…
              </button>
            </div>
          </FieldRow>

          <div className="row-2">
            <FieldRow label="Mode">
              <select
                className="input"
                value={mode}
                onChange={(e) => setMode(e.target.value as AgentMode)}
              >
                <option value="plan">Plan (Read-only)</option>
                <option value="execute">Execute (Mutations allowed)</option>
              </select>
            </FieldRow>
            <FieldRow label="Security Preset">
              <select
                className="input"
                value={security}
                onChange={(e) => setSecurity(e.target.value as SecurityPreset)}
              >
                <option value="auto_safe">Auto Safe</option>
                <option value="strict_ask">Strict Ask</option>
                <option value="full_auto">Full Auto</option>
              </select>
            </FieldRow>
          </div>

          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={useWorktree}
              onChange={(e) => setUseWorktree(e.target.checked)}
            />
            <span>Provision isolated Git Worktree branch for this thread</span>
          </label>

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
            <button type="submit" className="btn-primary-sm" disabled={busy}>
              {busy ? 'Creating…' : 'Start Thread'}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};
