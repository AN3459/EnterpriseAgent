import { describe, expect, it, vi } from 'vitest';
import { planNotificationDelivery } from '../notification-delivery.js';
import { fallbackMacOsNotification } from '../../main/mac-notification-fallback.js';

describe('routine main-chat OS notification delivery', () => {
  it('always plans a native OS banner for reminders even in the focused main chat', () => {
    const plan = planNotificationDelivery({
      kind: 'reminder',
      isVisible: true,
      isFocused: true,
      activeSessionId: 'sess_main',
      targetSessionId: 'sess_main',
      doNotDisturb: false,
      desktopNotifications: true,
    });
    expect(plan.sendNativeOsNotification).toBe(true);
    expect(plan.showInAppToast).toBe(false);
  });

  it('keeps normal foreground turn completions quiet and read', () => {
    const plan = planNotificationDelivery({
      kind: 'turn_completed',
      isVisible: true,
      isFocused: true,
      activeSessionId: 'sess_main',
      targetSessionId: 'sess_main',
      doNotDisturb: false,
      desktopNotifications: true,
    });
    expect(plan.sendNativeOsNotification).toBe(false);
    expect(plan.autoMarkReadInActiveChat).toBe(true);
  });

  it('uses safe argv for the macOS osascript fallback', async () => {
    const runner = vi.fn((_file, _args, _options, callback) => callback(null));
    const ok = await fallbackMacOsNotification('Title', 'Body with "quotes"', true, runner);
    expect(ok).toBe(true);
    const [file, args, options] = runner.mock.calls[0] as [
      string,
      string[],
      { timeout: number },
      (error: Error | null) => void,
    ];
    expect(file).toBe('/usr/bin/osascript');
    expect(args[2]).toBe('Title');
    expect(args[3]).toBe('Body with "quotes"');
    expect(args[4]).toBe('1');
    expect(options.timeout).toBe(4000);
  });
});
