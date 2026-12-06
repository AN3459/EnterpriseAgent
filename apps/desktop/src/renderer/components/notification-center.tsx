import React from 'react';
import { formatConnectorApproval } from '../../shared/i18n/connector-approval.js';
import type { NotificationRecord } from '../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../app-runtime/index.js';
import { useI18n } from '../i18n/index.js';
import { Icon } from './icons.js';

type Translate = ReturnType<typeof useI18n>['t'];

function kindLabel(kind: string, t: Translate): string {
  if (kind === 'approval_required' || kind === 'connector_approval_required') return t('notifications.typeApproval');
  if (kind === 'routine_report') return t('notifications.typeReport');
  if (kind === 'reminder') return t('notifications.typeReminder');
  return t('notifications.typeSystem');
}

function displayTitle(
  notification: { kind: string; title: string },
  t: Translate,
): string {
  if (notification.kind === 'connector_approval_required') return t('connectors.mcpApprovalTitle');
  if (notification.kind === 'reminder' && notification.title.startsWith('Reminder: ')) {
    return `${t('notifications.typeReminder')}: ${notification.title.slice('Reminder: '.length)}`;
  }
  if (notification.kind === 'routine_report' && notification.title.startsWith('Report: ')) {
    return `${t('notifications.typeReport')}: ${notification.title.slice('Report: '.length)}`;
  }
  if (
    notification.kind === 'approval_required' &&
    notification.title.startsWith('Approval required: ')
  ) {
    return `${t('notifications.typeApproval')}: ${notification.title.slice('Approval required: '.length)}`;
  }
  if (notification.title === 'Task completed') return t('notifications.taskCompleted');
  return notification.title;
}

function displayBody(
  notification: { kind: string; title: string; body: string },
  t: Translate,
): string {
  if (notification.kind === 'connector_approval_required') {
    return formatConnectorApproval(notification.body, '', t).detail;
  }
  if (notification.kind === 'reminder' && notification.title === 'Task completed') {
    const seconds = notification.body.match(/finished in (\d+) seconds/)?.[1] ?? '';
    return t('notifications.taskCompletedBody', { seconds });
  }
  return notification.body;
}

function relativeTime(ms: number, t: Translate, locale: string): string {
  const delta = Math.max(0, Date.now() - ms);
  if (delta < 60_000) return t('notifications.justNow');
  if (delta < 3_600_000)
    return t('notifications.minutesAgo', { count: String(Math.floor(delta / 60_000)) });
  if (delta < 86_400_000)
    return t('notifications.hoursAgo', { count: String(Math.floor(delta / 3_600_000)) });
  if (delta < 7 * 86_400_000)
    return t('notifications.daysAgo', { count: String(Math.floor(delta / 86_400_000)) });
  return new Date(ms).toLocaleDateString(locale);
}

export const NotificationBell: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t } = useI18n();
  const unread = state.unreadNotificationCount;
  const prefs = state.notificationPreferences;
  return (
    <button
      type="button"
      className="sand-icon-btn sand-notification-bell"
      aria-label={t('notifications.bellAria')}
      aria-expanded={state.notificationCenterOpen}
      title={t('notifications.bellAria')}
      onClick={() => runtime.toggleNotificationCenter()}
    >
      <Icon name="bell" size="sm" />
      {unread > 0 && <span className="sand-notification-badge">{unread > 99 ? '99+' : unread}</span>}
      {prefs?.doNotDisturb && <span className="sand-notification-moon">{t('notifications.dnd')}</span>}
    </button>
  );
};

export const NotificationCenter: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t, locale } = useI18n();
  const [filter, setFilter] = React.useState<'all' | 'unread'>('all');
  const notifications = state.notifications.filter((n) =>
    filter === 'unread' ? !n.read_at_ms : true,
  );
  const prefs = state.notificationPreferences;

  return (
    <>
      {state.notificationCenterOpen && (
        <div className="sand-notification-drawer" role="dialog" aria-label={t('notifications.centerAria')}>
          <header>
            <strong>{t('notifications.title')}</strong>
            <button type="button" className="sand-btn" data-size="sm" onClick={() => runtime.toggleNotificationCenter(false)}>
              {t('notifications.close')}
            </button>
          </header>
          <div className="sand-notification-toolbar">
            <button type="button" data-active={filter === 'all'} onClick={() => setFilter('all')}>
              {t('notifications.all')}
            </button>
            <button type="button" data-active={filter === 'unread'} onClick={() => setFilter('unread')}>
              {t('notifications.unread')}
            </button>
            <button type="button" onClick={() => void runtime.markAllNotificationsRead()}>
              {t('notifications.markAllRead')}
            </button>
            <button type="button" onClick={() => void runtime.clearReadNotifications()}>
              {t('notifications.clearRead')}
            </button>
            <label>
              <input
                type="checkbox"
                checked={prefs?.doNotDisturb ?? false}
                onChange={(e) =>
                  void runtime.updateNotificationPreferences({ doNotDisturb: e.target.checked })
                }
              />
              {t('notifications.doNotDisturb')}
            </label>
          </div>
          <div className="sand-notification-list">
            {notifications.length === 0 ? (
              <div className="sand-notification-empty">{t('notifications.empty')}</div>
            ) : (
              notifications.map((item) => (
                <article
                  key={item.id}
                  className="sand-notification-card"
                  data-unread={!item.read_at_ms}
                  data-priority={item.priority}
                >
                  <div className="sand-notification-card__head">
                    <span className="sand-notification-kind">{kindLabel(item.kind, t)}</span>
                    <strong>{displayTitle(item, t)}</strong>
                    <small>{relativeTime(item.created_at_ms, t, locale)}</small>
                  </div>
                  {item.agent_name && <div className="sand-notification-source">@{item.agent_name}</div>}
                  <p>{displayBody(item, t)}</p>
                  <div className="sand-notification-actions">
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      onClick={() => void runtime.openNotification(item)}
                    >
                      {t('notifications.openChat')}
                    </button>
                    {item.report_session_id && item.report_session_id !== item.target_session_id && (
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        onClick={() =>
                          void runtime.selectSession(item.report_session_id!).catch(() => {})
                        }
                      >
                        {t('notifications.executionDetails')}
                      </button>
                    )}
                    {!item.read_at_ms && (
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        onClick={() => void runtime.markNotificationRead(item.id)}
                      >
                        {t('notifications.markRead')}
                      </button>
                    )}
                  </div>
                </article>
              ))
            )}
          </div>
        </div>
      )}

      <div className="sand-notification-toasts" aria-live="polite">
        {state.notificationToasts.map((toast) => (
          <article
            key={toast.id}
            className="sand-notification-toast"
            data-priority={toast.priority}
          >
            <div>
              <strong>{displayTitle(toast, t)}</strong>
              <p>{displayBody(toast, t)}</p>
            </div>
            <div className="sand-notification-toast__actions">
              {toast.targetSessionId && (
                <button
                  type="button"
                  className="sand-btn"
                  data-size="sm"
                  onClick={() => {
                    runtime.dismissNotificationToast(toast.id);
                    void runtime.selectSession(toast.targetSessionId!).catch(() => {});
                  }}
                >
                  {t('notifications.view')}
                </button>
              )}
              <button
                type="button"
                className="sand-btn"
                data-size="sm"
                onClick={() => runtime.dismissNotificationToast(toast.id)}
              >
                {t('notifications.dismiss')}
              </button>
            </div>
          </article>
        ))}
      </div>
    </>
  );
};
