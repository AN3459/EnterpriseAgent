import React from 'react';
import { formatLocalizedNotification } from '../../shared/i18n/notification-copy.js';
import type { NotificationRecord, ProactiveMessageRecord } from '../../shared/ea-types.js';
import { useAppRuntime, useAppState } from '../app-runtime/index.js';
import { useI18n } from '../i18n/index.js';
import { Icon } from './icons.js';

type Translate = ReturnType<typeof useI18n>['t'];

function kindLabel(kind: string, t: Translate): string {
  if (kind === 'approval_required' || kind === 'connector_approval_required')
    return t('notifications.typeApproval');
  if (kind === 'proactive_action_required') return t('notifications.proactiveActionTitle');
  if (kind === 'routine_report') return t('notifications.typeReport');
  if (kind === 'reminder') return t('notifications.typeReminder');
  return t('notifications.typeSystem');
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
      {unread > 0 && (
        <span className="sand-notification-badge">{unread > 99 ? '99+' : unread}</span>
      )}
      {prefs?.doNotDisturb && (
        <span className="sand-notification-moon">{t('notifications.dnd')}</span>
      )}
    </button>
  );
};

export const NotificationCenter: React.FC = () => {
  const runtime = useAppRuntime();
  const state = useAppState();
  const { t, locale } = useI18n();
  const [filter, setFilter] = React.useState<'all' | 'unread' | 'proactive'>('all');
  const [proactiveFeedback, setProactiveFeedback] = React.useState<string | null>(null);
  const notifications = state.notifications.filter((n) =>
    filter === 'unread' ? !n.read_at_ms : true,
  );
  const proactiveMessages: ProactiveMessageRecord[] = state.proactiveMessages ?? [];
  const prefs = state.notificationPreferences;

  const openProactiveChat = (msg: ProactiveMessageRecord) => {
    runtime.setReplyToProactiveMessage({
      messageId: msg.message_id,
      sessionId: msg.target_session_id ?? '',
      runId: msg.run_id ?? '',
      stepKey: msg.step_key ?? '',
    });
    if (msg.target_session_id) {
      void runtime.selectSession(msg.target_session_id).catch(() => {});
    }
  };

  const handleProactiveItemAction = async (
    msg: ProactiveMessageRecord,
    itemKey: string,
    action: 'qa' | 'defer',
  ) => {
    const res = await runtime
      .respondToProactiveMessage(msg.message_id, {
        reply_text: action === 'qa' ? `Run QA for ${itemKey}` : `Defer ${itemKey}`,
        expected_revision: msg.expected_revision,
        item_actions: [
          {
            item_key: itemKey,
            action,
            deferred_until_ms: action === 'defer' ? Date.now() + 86_400_000 : null,
          },
        ],
      })
      .catch(() => null);
    const firstQa = res?.item_results?.find((entry) => entry.qa_session_id)?.qa_session_id;
    if (firstQa) {
      setProactiveFeedback(t('notifications.proactiveQaStarted', { sessionId: firstQa }));
    }
  };

  return (
    <>
      {state.notificationCenterOpen && (
        <div
          className="sand-notification-drawer"
          role="dialog"
          aria-label={t('notifications.centerAria')}
        >
          <header>
            <strong>{t('notifications.title')}</strong>
            <button
              type="button"
              className="sand-btn"
              data-size="sm"
              onClick={() => runtime.toggleNotificationCenter(false)}
            >
              {t('notifications.close')}
            </button>
          </header>
          <div className="sand-notification-toolbar">
            <button type="button" data-active={filter === 'all'} onClick={() => setFilter('all')}>
              {t('notifications.all')}
            </button>
            <button
              type="button"
              data-active={filter === 'unread'}
              onClick={() => setFilter('unread')}
            >
              {t('notifications.unread')}
            </button>
            <button
              type="button"
              data-active={filter === 'proactive'}
              data-testid="notifications-proactive-tab"
              onClick={() => {
                setFilter('proactive');
                void runtime.refreshProactiveMessages();
              }}
            >
              {t('notifications.proactiveTab')}
              {proactiveMessages.filter((m) => m.reply_state === 'pending').length > 0
                ? ` (${proactiveMessages.filter((m) => m.reply_state === 'pending').length})`
                : ''}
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
            {filter === 'proactive' ? (
              <>
                {proactiveFeedback && (
                  <div className="sand-notification-source">{proactiveFeedback}</div>
                )}
                {proactiveMessages.length === 0 ? (
                  <div className="sand-notification-empty">{t('notifications.proactiveEmpty')}</div>
                ) : (
                  proactiveMessages.map((msg) => (
                    <article
                      key={msg.message_id}
                      className="sand-notification-card"
                      data-unread={msg.reply_state === 'pending'}
                      data-testid={`proactive-card-${msg.message_id}`}
                    >
                      <div className="sand-notification-card__head">
                        <span className="sand-notification-kind">
                          {msg.reply_state === 'handled'
                            ? t('notifications.proactiveHandledBadge')
                            : t('notifications.proactivePendingBadge')}
                        </span>
                        <strong>{msg.title}</strong>
                        <small>{relativeTime(msg.created_at_ms, t, locale)}</small>
                      </div>
                      <p>{msg.body}</p>
                      {msg.items.length > 0 && (
                        <div className="sand-admin-badges">
                          {msg.items.map((item) => (
                            <span key={item.item_key}>
                              {item.project_id} · {item.state}
                            </span>
                          ))}
                        </div>
                      )}
                      <div className="sand-notification-actions">
                        <button
                          type="button"
                          className="sand-btn"
                          data-size="sm"
                          onClick={() => openProactiveChat(msg)}
                        >
                          {t('notifications.proactiveReplyAction')}
                        </button>
                        {msg.items
                          .filter((item) => item.state === 'pending')
                          .map((item) => (
                            <React.Fragment key={item.item_key}>
                              <button
                                type="button"
                                className="sand-btn"
                                data-size="sm"
                                data-testid={`proactive-qa-${msg.message_id}-${item.item_key}`}
                                onClick={() => void handleProactiveItemAction(msg, item.item_key, 'qa')}
                              >
                                {t('notifications.proactiveQaBtn')} · {item.project_id}
                              </button>
                              <button
                                type="button"
                                className="sand-btn"
                                data-size="sm"
                                data-testid={`proactive-defer-${msg.message_id}-${item.item_key}`}
                                onClick={() => void handleProactiveItemAction(msg, item.item_key, 'defer')}
                              >
                                {t('notifications.proactiveDeferBtn')} · {item.project_id}
                              </button>
                            </React.Fragment>
                          ))}
                      </div>
                    </article>
                  ))
                )}
              </>
            ) : notifications.length === 0 ? (
              <div className="sand-notification-empty">{t('notifications.empty')}</div>
            ) : (
              notifications.map((item) => {
                const copy = formatLocalizedNotification(item, t);
                return (
                  <article
                    key={item.id}
                    className="sand-notification-card"
                    data-unread={!item.read_at_ms}
                    data-priority={item.priority}
                  >
                    <div className="sand-notification-card__head">
                      <span className="sand-notification-kind">{kindLabel(item.kind, t)}</span>
                      <strong>{copy.title}</strong>
                      <small>{relativeTime(item.created_at_ms, t, locale)}</small>
                    </div>
                    {item.agent_name && (
                      <div className="sand-notification-source">@{item.agent_name}</div>
                    )}
                    <p>{copy.body}</p>
                    <div className="sand-notification-actions">
                      <button
                        type="button"
                        className="sand-btn"
                        data-size="sm"
                        onClick={() => void runtime.openNotification(item)}
                      >
                        {t('notifications.openChat')}
                      </button>
                      {item.report_session_id &&
                        item.report_session_id !== item.target_session_id && (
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
                );
              })
            )}
          </div>
        </div>
      )}

      <div className="sand-notification-toasts" aria-live="polite">
        {state.notificationToasts.map((toast) => {
          const copy = formatLocalizedNotification(toast, t);
          return (
            <article
              key={toast.id}
              className="sand-notification-toast"
              data-priority={toast.priority}
            >
              <div>
                <strong>{copy.title}</strong>
                <p>{copy.body}</p>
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
          );
        })}
      </div>
    </>
  );
};
