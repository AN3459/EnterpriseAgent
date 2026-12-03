import React, { useState } from 'react';
import type { PeerTaskSummary, WorktreeApplyOutcome } from '../../shared/ea-types.js';
import { Icon, IconButton } from './icons.js';

export interface RepoPeerActivityBannerProps {
  peers: readonly PeerTaskSummary[];
  overlapHint?: string | null;
  onSwitchSession(sessionId: string): void;
  onDismiss?: () => void;
}

/**
 * Non-intrusive Sand banner alerting teammates when others are actively editing or holding
 * unmerged worktree changes against the same repository, with one-click session spectating.
 */
export const RepoPeerActivityBanner: React.FC<RepoPeerActivityBannerProps> = ({
  peers,
  overlapHint,
  onSwitchSession,
  onDismiss,
}) => {
  if (peers.length === 0) return null;

  return (
    <div className="sand-peer-activity-banner" role="status" aria-live="polite">
      <div className="sand-peer-activity-banner__header">
        <span className="sand-peer-activity-banner__title">
          <Icon name="sparkles" size="xs" />
          <span>同仓库协作动态 ({peers.length})</span>
        </span>
        {overlapHint && <span className="sand-peer-overlap-pill">{overlapHint}</span>}
        {onDismiss && (
          <IconButton icon="close" label="暂不显示同仓库动态" size="sm" onClick={onDismiss} />
        )}
      </div>
      <div className="sand-peer-activity-banner__list">
        {peers.map((peer) => {
          const actorName = peer.caller_display_name || peer.caller_id || '同事';
          const botTag = peer.agent_handle ? `@${peer.agent_handle}` : '助手';
          const statusLabel =
            peer.status === 'waiting_approval'
              ? '等待审批'
              : peer.status === 'completed_unmerged'
                ? '待合入'
                : '运行中';
          return (
            <div key={peer.session_id} className="sand-peer-chip">
              <div className="sand-peer-chip__meta">
                <strong>
                  {actorName} · {botTag}
                </strong>
                <span className="sand-peer-chip__status" data-status={peer.status}>
                  {statusLabel}
                  {peer.touched_files.length > 0 ? ` · ${peer.touched_files.length} 文件` : ''}
                </span>
                {peer.prompt_summary && (
                  <small className="sand-peer-chip__prompt" title={peer.prompt_summary}>
                    {peer.prompt_summary}
                  </small>
                )}
              </div>
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                onClick={() => onSwitchSession(peer.session_id)}
              >
                切换围观会话
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
};

export interface WorktreeApplyCardProps {
  sessionId: string;
  isolated: boolean;
  turnActive: boolean;
  applyResult: WorktreeApplyOutcome | null;
  onApply(dryRun: boolean): Promise<WorktreeApplyOutcome>;
  onAskBotRegenerate(conflictingFiles: readonly string[]): Promise<void>;
}

/**
 * Provides Dry-Run conflict checking and 3-way patch merging (`git apply --3way`) from an isolated
 * Team Bot worktree back to the source repository, with one-click rebase prompt on conflict.
 */
export const WorktreeApplyCard: React.FC<WorktreeApplyCardProps> = ({
  isolated,
  turnActive,
  applyResult,
  onApply,
  onAskBotRegenerate,
}) => {
  const [submitting, setSubmitting] = useState(false);
  const [errMsg, setErrMsg] = useState<string | null>(null);

  if (!isolated) return null;

  const runApply = async (dryRun: boolean) => {
    setSubmitting(true);
    setErrMsg(null);
    try {
      await onApply(dryRun);
    } catch (err) {
      setErrMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="sand-worktree-apply-card">
      <div className="sand-worktree-apply-card__actions">
        <button
          type="button"
          className="sand-btn"
          data-size="sm"
          disabled={submitting || turnActive}
          onClick={() => void runApply(true)}
        >
          预检合入 (Dry Run)
        </button>
        <button
          type="button"
          className="sand-btn"
          data-variant="primary"
          data-size="sm"
          disabled={submitting || turnActive}
          onClick={() => void runApply(false)}
        >
          预检并合入原仓库 (Apply to Source Repo)
        </button>
      </div>

      {turnActive && (
        <div className="sand-worktree-apply-card__hint">
          当前回合仍在执行中，完成后可执行预检与安全合入。
        </div>
      )}

      {errMsg && <div className="sand-form-error">{errMsg}</div>}

      {applyResult && (
        <div
          className="sand-worktree-apply-card__status"
          data-state={
            applyResult.conflict ? 'conflict' : applyResult.applied ? 'applied' : 'dry-run-ok'
          }
        >
          <div className="sand-worktree-apply-card__headline">
            {applyResult.conflict
              ? '检测到合入冲突，原仓库未被修改'
              : applyResult.applied
                ? `已成功合入 ${applyResult.changed_files.length} 个文件到原仓库`
                : applyResult.changed_files.length === 0
                  ? '隔离工作区暂无待合入的未提交变更'
                  : `预检通过：${applyResult.changed_files.length} 个文件可无冲突合入`}
          </div>

          {applyResult.applied && applyResult.changed_files.length > 0 && (
            <div className="sand-conflict-list">
              {applyResult.changed_files.map((f) => (
                <span key={f} className="sand-conflict-pill" data-ok="true">
                  {f}
                </span>
              ))}
            </div>
          )}

          {applyResult.conflict && (
            <>
              <div className="sand-conflict-list">
                {applyResult.conflicting_files.map((f) => (
                  <span key={f} className="sand-conflict-pill">
                    {f}
                  </span>
                ))}
              </div>
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                disabled={submitting || turnActive}
                onClick={() => void onAskBotRegenerate(applyResult.conflicting_files)}
              >
                让 Bot 基于原仓库最新状态重新生成补丁
              </button>
            </>
          )}
        </div>
      )}
    </div>
  );
};
