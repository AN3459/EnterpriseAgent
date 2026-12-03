import React from 'react';
import { useAppRuntime, useAppState, useSessionTranscript } from '../../app-runtime/index.js';
import { CardItem, CardItems, IconButton, WorktreeApplyCard } from '../../components/index.js';
import { useI18n } from '../../i18n/index.js';

export const CheckpointsTab: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t, formatDate } = useI18n();
  const transcript = useSessionTranscript(state.selectedSessionId);

  const activeSession =
    state.sessions.find((s) => s.session_id === state.selectedSessionId) ?? null;

  if (!activeSession) {
    return (
      <CardItems title={t('tabs.checkpoints.emptyTitle')}>
        <CardItem
          title={t('tabs.checkpoints.noThread')}
          description={t('tabs.checkpoints.noThreadDesc')}
        />
      </CardItems>
    );
  }

  const checkpoints = transcript?.checkpoints ?? [];
  const diff = state.worktreeDiff;

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: '16px' }}>
      <CardItems
        title={t('tabs.checkpoints.title')}
        action={
          <IconButton
            icon="refresh"
            label={t('tabs.checkpoints.refresh')}
            size="sm"
            onClick={() => void runtime.refreshSelectedSessionArtifacts(activeSession.session_id)}
          />
        }
      >
        {checkpoints.length === 0 ? (
          <CardItem
            title={t('tabs.checkpoints.cleanTitle')}
            description={t('tabs.checkpoints.noCheckpoints')}
          />
        ) : (
          checkpoints.map((cp) => (
            <CardItem
              key={cp.checkpoint_id}
              title={cp.label || cp.checkpoint_id}
              description={`${t('details.fileChanges', {
                count: cp.files_changed.length,
              })} · ${formatDate(cp.created_at_ms, { timeStyle: 'short' })}`}
              trailing={
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() => void runtime.rollbackToCheckpoint(cp.checkpoint_id)}
                >
                  {t('tabs.checkpoints.undo')}
                </button>
              }
            />
          ))
        )}
      </CardItems>

      <div className="sand-card-group">
        <span className="sand-card-group-title">
          {diff?.isolated
            ? t('tabs.checkpoints.cumulativeDiff')
            : t('tabs.checkpoints.workingTree')}
        </span>
        <WorktreeApplyCard
          sessionId={activeSession.session_id}
          isolated={Boolean(diff?.isolated)}
          turnActive={Boolean(transcript?.turnActive)}
          applyResult={state.worktreeApplyResult}
          onApply={(dryRun) => runtime.applySessionWorktree(activeSession.session_id, dryRun)}
          onAskBotRegenerate={async (files) => {
            await runtime.sendOrCreateAndSend(
              t('details.regenerateRequest', { files: files.join(', ') }),
            );
          }}
        />
        <pre className="sand-mono-box" style={{ maxHeight: '320px' }}>
          {!diff
            ? t('tabs.checkpoints.diffUnavailable')
            : !diff.diff.trim()
              ? t('tabs.checkpoints.cleanTree')
              : diff.diff}
        </pre>
      </div>
    </div>
  );
};
