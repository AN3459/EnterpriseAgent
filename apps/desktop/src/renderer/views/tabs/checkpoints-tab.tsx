import React from 'react';
import { useAppRuntime, useAppState, useSessionTranscript } from '../../app-runtime/index.js';
import { CardItem, CardItems, IconButton } from '../../components/index.js';

export const CheckpointsTab: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const transcript = useSessionTranscript(state.selectedSessionId);

  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

  if (!activeSession) {
    return (
      <CardItems title="Shadow Git & Worktree Diff">
        <CardItem
          title="No active thread selected"
          description="Select or start a thread to inspect Shadow Git checkpoints and branch diffs."
        />
      </CardItems>
    );
  }

  const checkpoints = transcript?.checkpoints ?? [];
  const diff = state.worktreeDiff;

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      <CardItems
        title="Shadow Git Checkpoints"
        action={
          <IconButton
            icon="refresh"
            label="Refresh checkpoints and diff"
            size="sm"
            onClick={() => void runtime.refreshSelectedSessionArtifacts(activeSession.session_id)}
          />
        }
      >
        {checkpoints.length === 0 ? (
          <CardItem
            title="Clean timeline"
            description="No file mutation checkpoints created in this thread yet."
          />
        ) : (
          checkpoints.map((cp) => (
            <CardItem
              key={cp.checkpoint_id}
              title={cp.label || cp.checkpoint_id}
              description={`${cp.files_changed.length} file(s) · ${new Date(cp.created_at_ms).toLocaleTimeString()}`}
              trailing={
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() => void runtime.rollbackToCheckpoint(cp.checkpoint_id)}
                >
                  Undo to Here
                </button>
              }
            />
          ))
        )}
      </CardItems>

      <div className="sand-card-group">
        <span className="sand-card-group-title">
          {diff?.isolated ? 'Cumulative Worktree Diff' : 'Working Tree Status'}
        </span>
        <pre className="sand-mono-box" style={{ maxHeight: '320px' }}>
          {!diff
            ? 'Diff unavailable for this directory.'
            : !diff.diff.trim()
              ? 'Clean working tree (no uncommitted changes).'
              : diff.diff}
        </pre>
      </div>
    </div>
  );
};
