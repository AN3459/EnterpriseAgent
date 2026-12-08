import React, { useEffect, useId, useState } from 'react';
import type { TeamBotQueueItemView, TeamBotQueueSnapshot } from '../../shared/ea-types.js';
import { useAppRuntime } from '../app-runtime/index.js';
import { useI18n } from '../i18n/index.js';
import { Icon } from './icons.js';
import { TeamBotActivityText } from './team-bot-activity-text.js';

function callerName(task: TeamBotQueueItemView): string {
  return task.caller_employee_id
    ? `${task.caller_display_name} (${task.caller_employee_id})`
    : task.caller_display_name;
}

function useQueueClock(busy: boolean): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!busy) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [busy]);
  return now;
}

function QueueBoard({
  queue,
  principalId,
  compact,
  showActivityMotion = false,
}: {
  queue: TeamBotQueueSnapshot;
  principalId?: string;
  compact?: boolean;
  showActivityMotion?: boolean;
}) {
  const runtime = useAppRuntime();
  const { t } = useI18n();
  const listId = useId();
  const ownPosition = queue.queued.find((task) => task.caller_id === principalId)?.position;
  const [expanded, setExpanded] = useState<boolean>();
  const [cancelling, setCancelling] = useState<string | null>(null);
  const open = !compact || (expanded ?? ownPosition !== undefined);
  const active = queue.active;
  const now = useQueueClock(Boolean(active || queue.queued.length));

  const elapsed = (since: number) => {
    const seconds = Math.max(0, Math.floor((now - since) / 1_000));
    return seconds < 60
      ? t('teamBotQueue.seconds', { seconds })
      : t('teamBotQueue.minutes', { minutes: Math.floor(seconds / 60), seconds: seconds % 60 });
  };
  const step = active?.status === 'waiting_approval'
    ? t('teamBotQueue.waitingApproval')
    : active?.current_step?.startsWith('tool:')
      ? t('teamBotQueue.tool', { name: active.current_step.slice('tool:'.length) })
      : t('teamBotQueue.thinking');
  const workspace = queue.shared_workspace_cwd;
  const workspaceName = workspace.split(/[\\/]/).filter(Boolean).at(-1) ?? workspace;

  async function cancel(task: TeamBotQueueItemView) {
    setCancelling(task.queue_id);
    try {
      await runtime.cancelAgentQueuedTask(task.agent_id, task.queue_id);
    } catch {
      runtime.setError(t('teamBotQueue.cancelError'));
    } finally {
      setCancelling(null);
    }
  }

  return (
    <section
      className="sand-team-queue"
      data-compact={compact || undefined}
      data-testid={compact ? 'team-bot-queue-banner' : 'details-team-bot-queue'}
      aria-label={t('teamBotQueue.title')}
      title={compact ? workspace : undefined}
    >
      {!compact && (
        <div className="sand-team-queue__workspace">
          <Icon name="folder" size="md" />
          <div className="sand-team-queue__text">
            <strong>{t('teamBotQueue.workspace')}</strong>
            <span className="sand-team-queue__summary" title={workspace}>
              {workspaceName}
            </span>
            <span className="sand-team-queue__muted">{t('teamBotQueue.workspaceHint')}</span>
          </div>
        </div>
      )}

      {active ? (
        <div className="sand-team-queue__active">
          <span className="sand-team-queue__dot" data-status={active.status} aria-hidden="true" />
          <div className="sand-team-queue__text">
            <strong>{t('teamBotQueue.processing', { name: callerName(active) })}</strong>
            <span className="sand-team-queue__summary" title={active.prompt_summary}>
              {active.prompt_summary || t('teamBotQueue.attachmentTask')}
            </span>
          </div>
          <div className="sand-team-queue__meta">
            <span className="sand-team-queue__step" role={showActivityMotion ? 'status' : undefined}>
              {showActivityMotion ? (
                <TeamBotActivityText moving={active.status === 'running'}>{step}</TeamBotActivityText>
              ) : step}
            </span>
            <span className="sand-team-queue__duration">
              {elapsed(active.started_at_ms ?? active.enqueued_at_ms)}
            </span>
          </div>
        </div>
      ) : (
        <div className="sand-team-queue__idle">{t('teamBotQueue.idle')}</div>
      )}

      {queue.queued.length > 0 && (
        <>
          <div className="sand-team-queue__waiting">
            {compact ? (
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                aria-expanded={open}
                aria-controls={listId}
                onClick={() => setExpanded(!open)}
              >
                <Icon name={open ? 'chevron-down' : 'chevron-right'} size="sm" />
                {t('teamBotQueue.waiting', { count: queue.queued.length })}
              </button>
            ) : (
              <strong>{t('teamBotQueue.waiting', { count: queue.queued.length })}</strong>
            )}
            {ownPosition !== undefined && (
              <span className="sand-team-queue__own">
                {t('teamBotQueue.ownPosition', { position: ownPosition })}
              </span>
            )}
          </div>
          <ol className="sand-team-queue__list" id={listId} hidden={!open}>
            {queue.queued.map((task) => (
              <li
                key={task.queue_id}
                className="sand-team-queue__queued"
                data-own={task.caller_id === principalId}
              >
                <span className="sand-team-queue__position">#{task.position}</span>
                <div className="sand-team-queue__text">
                  <strong>{callerName(task)}</strong>
                  <span className="sand-team-queue__summary" title={task.prompt_summary}>
                    {task.prompt_summary || t('teamBotQueue.attachmentTask')}
                  </span>
                </div>
                <span className="sand-team-queue__duration" title={t('teamBotQueue.waitTime')}>
                  {elapsed(task.enqueued_at_ms)}
                </span>
                {task.can_cancel && (
                  <button
                    type="button"
                    className="sand-btn sand-team-queue__cancel"
                    data-size="sm"
                    disabled={cancelling !== null}
                    onClick={() => void cancel(task)}
                  >
                    {t(
                      cancelling === task.queue_id
                        ? 'teamBotQueue.cancelling'
                        : 'teamBotQueue.cancel',
                    )}
                  </button>
                )}
              </li>
            ))}
          </ol>
        </>
      )}
    </section>
  );
}

export function TeamBotLiveQueueBanner(props: {
  queue: TeamBotQueueSnapshot;
  principalId?: string;
  showActivityMotion?: boolean;
}) {
  return props.queue.active || props.queue.queued.length > 0 ? (
    <QueueBoard {...props} compact />
  ) : null;
}

export function TeamBotQueueDetails(props: { queue: TeamBotQueueSnapshot; principalId?: string }) {
  const { t } = useI18n();
  return (
    <div className="sand-card-group">
      <div className="sand-card-group-title">{t('teamBotQueue.title')}</div>
      <QueueBoard {...props} />
    </div>
  );
}
