export type NotificationDeliveryMode = 'native' | 'toast' | 'read' | 'none';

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
  if (!foreground) {
    return input.desktopNotifications ? 'native' : 'none';
  }
  if (input.targetSessionId && input.activeSessionId === input.targetSessionId) {
    return 'read';
  }
  return 'toast';
}
