import React from 'react';
import { useAppRuntime, useAppState, useSessionTranscript } from '../../app-runtime/index.js';
import { CardBox } from '../../components/index.js';

export const CheckpointsTab: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const transcript = useSessionTranscript(state.selectedSessionId);

  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

  if (!activeSession) {
    return (
      <CardBox title="Shadow Git & Worktree Diff">
        <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
          Select or start a thread to inspect Shadow Git checkpoints and branch diffs.
        </div>
      </CardBox>
    );
  }

  const checkpoints = transcript?.checkpoints ?? [];
  const diff = state.worktreeDiff;

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '12px' }}>
      <CardBox
        title="Shadow Git Checkpoints"
        action={
          <button
            type="button"
            className="btn-outline-sm"
            onClick={() => void runtime.refreshSelectedSessionArtifacts(activeSession.session_id)}
          >
            Refresh
          </button>
        }
      >
        {checkpoints.length === 0 ? (
          <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
            No file mutation checkpoints created in this thread yet.
          </div>
        ) : (
          checkpoints.map((cp) => (
            <div key={cp.checkpoint_id} className="card-row-item">
              <div
                style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center' }}
              >
                <div>
                  <strong>{cp.label || cp.checkpoint_id}</strong>
                  <div style={{ fontSize: '11px', color: 'var(--text-faint)' }}>
                    {cp.files_changed.length} file(s) ·{' '}
                    {new Date(cp.created_at_ms).toLocaleTimeString()}
                  </div>
                </div>
                <button
                  type="button"
                  className="btn-outline-sm"
                  onClick={() => void runtime.rollbackToCheckpoint(cp.checkpoint_id)}
                >
                  Undo to Here
                </button>
              </div>
            </div>
          ))
        )}
      </CardBox>

      <CardBox title={diff?.isolated ? 'Cumulative Worktree Diff' : 'Working Tree Status'}>
        {!diff ? (
          <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
            Diff unavailable for this directory.
          </div>
        ) : !diff.diff.trim() ? (
          <div style={{ fontSize: '12px', color: 'var(--text-faint)' }}>
            Clean working tree (no uncommitted changes).
          </div>
        ) : (
          <pre
            style={{
              margin: 0,
              maxHeight: '360px',
              overflow: 'auto',
              padding: '8px',
              borderRadius: '6px',
              background: 'var(--bg-elevated)',
              fontSize: '11px',
              fontFamily: 'var(--font-mono)',
            }}
          >
            {diff.diff}
          </pre>
        )}
      </CardBox>
    </div>
  );
};
