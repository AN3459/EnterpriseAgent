export type NotificationDeliveryMode = 'native' | 'toast' | 'read' | 'none';

export interface NotificationDeliveryPlan {
  sendNativeOsNotification: boolean;
  showInAppToast: boolean;
  autoMarkReadInActiveChat: boolean;
}

/**
 * Decides the complete delivery plan. Reminders, routine reports, approvals and system notices
 * always reach the OS notification center when desktop notifications are enabled, including while
 * the app is foregrounded. Normal turn completions in the active chat stay quiet.
 */
export function planNotificationDelivery(input: {
  kind: string;
  isVisible: boolean;
  isFocused: boolean;
  activeSessionId: string | null;
  targetSessionId?: string | null;
  doNotDisturb: boolean;
  desktopNotifications: boolean;
}): NotificationDeliveryPlan {
  if (input.doNotDisturb) {
    return {
      sendNativeOsNotification: false,
      showInAppToast: false,
      autoMarkReadInActiveChat: false,
    };
  }
  const foreground = input.isVisible && input.isFocused;
  const sameActiveChat = Boolean(
    foreground && input.targetSessionId && input.activeSessionId === input.targetSessionId,
  );
  const alwaysSystemLevel =
    input.kind === 'reminder' ||
    input.kind === 'routine_report' ||
    input.kind === 'team_bot_task_status' ||
    input.kind === 'proactive_action_required' ||
    input.kind === 'approval_required' ||
    input.kind === 'system' ||
    input.kind === 'connector_approval_required';
  return {
    sendNativeOsNotification:
      input.desktopNotifications && (!foreground || alwaysSystemLevel),
    showInAppToast: foreground && !sameActiveChat,
    autoMarkReadInActiveChat: sameActiveChat && input.kind === 'turn_completed',
  };
}

/** Backward-compatible single-mode helper used by older tests/integrations. */
export function decideNotificationDelivery(input: {
  isVisible: boolean;
  isFocused: boolean;
  activeSessionId: string | null;
  targetSessionId?: string | null;
  doNotDisturb: boolean;
  desktopNotifications: boolean;
}): NotificationDeliveryMode {
  if (input.doNotDisturb) return 'none';
  const foreground = input.isVisible && input.isFocused;
  if (!foreground) return input.desktopNotifications ? 'native' : 'none';
  if (input.targetSessionId && input.activeSessionId === input.targetSessionId) return 'read';
  return 'toast';
}
