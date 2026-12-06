import React from 'react';
import type { NotificationRecord } from '../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../app-runtime/index.js';
import { IconButton } from './index.js';

function kindLabel(kind: string): string {
  if (kind === 'approval_required') return 'APR';
  if (kind === 'routine_report') return 'RPT';
  if (kind === 'reminder') return 'REM';
  return 'SYS';
}

function relativeTime(ms: number): string {
  const delta = Math.max(0, Date.now() - ms);
  if (delta < 60_000) return 'just now';
  if (delta < 3_600_000) return `${Math.floor(delta / 60_000)}m ago`;
  if (delta < 86_400_000) return `${Math.floor(delta / 3_600_000)}h ago`;
  return new Date(ms).toLocaleDateString();
}

export const NotificationCenter: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const [filter, setFilter] = React.useState<'all' | 'unread'>('all');
  const unread = state.unreadNotificationCount;
  const notifications = state.notifications.filter((n) =>
    filter === 'unread' ? !n.read_at_ms : true,
  );
  const prefs = state.notificationPreferences;

  return (
    <>
      <div className="sand-notification-bell-wrap">
        <button
          type="button"
          className="sand-notification-bell"
          aria-label="Notifications"
          onClick={() => runtime.toggleNotificationCenter()}
        >
          <svg
            width="17"
            height="17"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.8"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9" />
            <path d="M13.7 21a2 2 0 0 1-3.4 0" />
          </svg>
          {unread > 0 && <span className="sand-notification-badge">{unread > 99 ? '99+' : unread}</span>}
          {prefs?.doNotDisturb && <span className="sand-notification-moon">DND</span>}
        </button>
      </div>

      {state.notificationCenterOpen && (
        <div className="sand-notification-drawer" role="dialog" aria-label="Notification center">
          <header>
            <strong>Notifications</strong>
            <button type="button" className="sand-btn" data-size="sm" onClick={() => runtime.toggleNotificationCenter(false)}>
              Close
            </button>
          </header>
          <div className="sand-notification-toolbar">
            <button type="button" data-active={filter === 'all'} onClick={() => setFilter('all')}>
              All
            </button>
            <button type="button" data-active={filter === 'unread'} onClick={() => setFilter('unread')}>
              Unread
            </button>
            <button type="button" onClick={() => void runtime.markAllNotificationsRead()}>
              Mark all read
            </button>
            <button type="button" onClick={() => void runtime.clearReadNotifications()}>
              Clear read
            </button>
            <label>
              <input
                type="checkbox"
                checked={prefs?.doNotDisturb ?? false}
                onChange={(e) =>
                  void runtime.updateNotificationPreferences({ doNotDisturb: e.target.checked })
                }
              />
              Do not disturb
            </label>
          </div>
          <div className="sand-notification-list">
            {notifications.length === 0 ? (
              <div className="sand-notification-empty">You are all caught up.</div>
            ) : (
              notifications.map((item) => (
                <article
                  key={item.id}
                  className="sand-notification-card"
                  data-unread={!item.read_at_ms}
                  data-priority={item.priority}
                >
                  <div className="sand-notification-card__head">
                    <span className="sand-notification-kind">{kindLabel(item.kind)}</span>
                    <strong>{item.title}</strong>
                    <small>{relativeTime(item.created_at_ms)}</small>
                  </div>
                  {item.agent_name && <div className="sand-notification-source">@{item.agent_name}</div>}
                  <p>{item.body}</p>
                  <div className="sand-notification-actions">
                    <button
                      type="button"
                      className="sand-btn"
                      data-size="sm"
                      onClick={() => void runtime.openNotification(item)}
                    >
                      Open chat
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
                        Execution details
                      </button>
                    )}
                    {!item.read_at_ms && (
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        onClick={() => void runtime.markNotificationRead(item.id)}
                      >
                        Mark read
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
              <strong>{toast.title}</strong>
              <p>{toast.body}</p>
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
                  View
                </button>
              )}
              <IconButton
                icon="close"
                label="Dismiss notification"
                size="sm"
                onClick={() => runtime.dismissNotificationToast(toast.id)}
              />
            </div>
          </article>
        ))}
      </div>
    </>
  );
};
