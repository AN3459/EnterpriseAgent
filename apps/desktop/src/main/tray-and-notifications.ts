/** Cross-platform system tray + native notification controller (Windows 10/11 + macOS). */
import { BrowserWindow, Menu, Notification, Tray, app, nativeImage } from 'electron';
import { fallbackMacOsNotification } from './mac-notification-fallback.js';

export { fallbackMacOsNotification };
export type { OsascriptRunner } from './mac-notification-fallback.js';
import type { NotificationPriority } from '../shared/ea-types.js';
import type { HostSettingsStore } from './settings/index.js';

export const APP_USER_MODEL_ID = 'com.enterprise.agent.desktop';

const NORMAL_ICON =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAArklEQVR4nO2X0Q2AIAxEy8URdARZTMfSxXAE3UF/CbFYiaWJ+j5Jc3eWEpDoxxgnKeqHdS81WOYu6+G0jKVBUMM8p4ca5jld1DLn9EHGoObXn/mAjMHnAzTSDoSpvd0sP27/Fjy3BV7QzvefgjC1l8MoqSkKECJRzkBSUxxAC5QMITeQkpoUZ3EZxS8kkDG484B8itgHZAzSBe0upPqQFGmZswE0QnB6zvrPiD7PAdEQRtVYaeTQAAAAAElFTkSuQmCC';
const BADGE_ICON =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAYAAABzenr0AAAA70lEQVR4nNWVwQ3CMAxF468OwAFGKJt0EhgLJukmZQQ4sEFQD0QmxMENcaP+U2S5fj+O0zjXWGQN8N77LyhR4GJteBwnTaH+dE8Wymm67MP6OQxhvRvHj05QbXAOnjKB2nCuFDyOwwquFVrCkwZqip+1FIfF7o/nh2giewv6yu3ntyHWmw1nKN4JKd5ZGsiZWGxgyrSzFD7L9Ag0QmsDXc12brIDWJI8D+KvYdTkFBmYWFEJoMkpNmAllAyh5g+nHVpq9RTfrgf7t0AjpFxZi3PgGgtxwLoLcX1okqzgogELE1I90nz8z/Vca7DdZvUCW1hh7fRGCS4AAAAASUVORK5CYII=';

function trayImage(unread: number) {
  const img = nativeImage.createFromDataURL(unread > 0 ? BADGE_ICON : NORMAL_ICON);
  if (process.platform === 'darwin') img.setTemplateImage(true);
  return img;
}

export type NativeDeliveryChannel = 'electron' | 'macos_osascript' | 'win_balloon' | 'blocked';

export interface NativeNotificationDelivery {
  delivered: boolean;
  deliveredVia: NativeDeliveryChannel;
}

export interface NativeNotificationInput {
  id: string;
  title: string;
  body: string;
  priority: NotificationPriority;
  targetSessionId?: string | null;
  unreadCount?: number;
}

export class SystemTrayController {
  readonly #settings: HostSettingsStore;
  readonly #getWindow: () => BrowserWindow | null;
  readonly #showWindow: () => void;
  readonly #emit: (event: string, payload: unknown) => void;
  readonly #quit: () => void;
  readonly #isSmokeTest: boolean;
  #tray: Tray | null = null;
  #unread = 0;
  #lastClicked: { id: string; targetSessionId: string | null } | null = null;

  constructor(options: {
    settings: HostSettingsStore;
    getWindow: () => BrowserWindow | null;
    showWindow: () => void;
    emit: (event: string, payload: unknown) => void;
    quit: () => void;
    isSmokeTest: boolean;
  }) {
    this.#settings = options.settings;
    this.#getWindow = options.getWindow;
    this.#showWindow = options.showWindow;
    this.#emit = options.emit;
    this.#quit = options.quit;
    this.#isSmokeTest = options.isSmokeTest;
  }

  create(): void {
    if (this.#tray) return;
    try {
      this.#tray = new Tray(trayImage(this.#unread));
      this.#tray.setToolTip('EnterpriseAgent');
      this.#tray.on('click', () => this.#showWindow());
      this.#tray.on('balloon-click', () => {
        this.#showWindow();
        if (this.#lastClicked) {
          this.#emit('notification-clicked', this.#lastClicked);
        }
      });
      this.#rebuildMenu();
    } catch (err) {
      console.error('[tray] unable to create system tray', err);
    }
  }

  #rebuildMenu(): void {
    if (!this.#tray) return;
    this.#tray.setImage(trayImage(this.#unread));
    this.#tray.setToolTip(
      this.#unread > 0 ? `EnterpriseAgent · ${this.#unread} unread` : 'EnterpriseAgent',
    );
    if (process.platform === 'darwin') {
      this.#tray.setTitle(this.#unread > 0 ? String(this.#unread) : '');
    }
    const menu = Menu.buildFromTemplate([
      { label: '打开 EnterpriseAgent 工作台', click: () => this.#showWindow() },
      {
        label: `未读通知 (${this.#unread})`,
        click: () => {
          this.#showWindow();
          this.#emit('open-notification-center', {});
        },
      },
      {
        label: '免打扰模式 (Do Not Disturb)',
        type: 'checkbox',
        checked: this.#settings.get().doNotDisturb,
        click: (item) => {
          void this.#settings.update({ doNotDisturb: item.checked }).then(() => {
            this.#rebuildMenu();
            this.#emit('notification-preferences-changed', this.preferences());
          });
        },
      },
      { type: 'separator' },
      { label: '彻底退出 EnterpriseAgent', click: () => this.#quit() },
    ]);
    this.#tray.setContextMenu(menu);
  }

  setUnread(count: number): void {
    this.#unread = Math.max(0, count);
    if (process.platform === 'darwin') {
      app.dock?.setBadge(
        this.#unread > 99 ? '99+' : this.#unread > 0 ? String(this.#unread) : '',
      );
    }
    this.#rebuildMenu();
  }

  preferences() {
    const s = this.#settings.get();
    return {
      minimizeToTray: s.minimizeToTray,
      desktopNotifications: s.desktopNotifications,
      notificationSound: s.notificationSound,
      doNotDisturb: s.doNotDisturb,
    };
  }

  async updatePreferences(patch: Partial<ReturnType<typeof this.preferences>>) {
    await this.#settings.update(patch);
    this.#rebuildMenu();
    return this.preferences();
  }

  async dispatch(input: NativeNotificationInput): Promise<NativeNotificationDelivery> {
    const settings = this.#settings.get();
    this.setUnread(input.unreadCount ?? this.#unread);
    if (
      this.#isSmokeTest ||
      !settings.desktopNotifications ||
      settings.doNotDisturb
    ) {
      return { delivered: false, deliveredVia: 'blocked' };
    }
    this.#lastClicked = { id: input.id, targetSessionId: input.targetSessionId ?? null };
    if (!Notification.isSupported()) {
      if (process.platform === 'darwin') {
        const ok = await fallbackMacOsNotification(
          input.title,
          input.body,
          settings.notificationSound,
        );
        return { delivered: ok, deliveredVia: ok ? 'macos_osascript' : 'blocked' };
      }
      if (process.platform === 'win32' && this.#tray) {
        try {
          this.#tray.displayBalloon({
            title: input.title,
            content: input.body,
            iconType: input.priority === 'urgent' ? 'warning' : 'info',
            noSound: !settings.notificationSound,
          });
          return { delivered: true, deliveredVia: 'win_balloon' };
        } catch {
          // fall through to blocked
        }
      }
      return { delivered: false, deliveredVia: 'blocked' };
    }
    let shownByElectron = false;
    let failed = false;
    try {
      const notification = new Notification({
        title: input.title,
        body: input.body,
        silent: !settings.notificationSound,
        urgency: input.priority === 'urgent' ? 'critical' : 'normal',
      });
      notification.on('show', () => {
        shownByElectron = true;
      });
      notification.on('failed', () => {
        failed = true;
      });
      notification.on('click', () => {
        this.#showWindow();
        this.#emit('notification-clicked', {
          id: input.id,
          targetSessionId: input.targetSessionId ?? null,
        });
      });
      notification.show();

      if (process.platform === 'darwin') {
        app.dock?.bounce(input.priority === 'urgent' ? 'critical' : 'informational');
        await new Promise((resolve) => setTimeout(resolve, 350));
        if (!shownByElectron || failed) {
          const ok = await fallbackMacOsNotification(
            input.title,
            input.body,
            settings.notificationSound,
          );
          return { delivered: ok, deliveredVia: ok ? 'macos_osascript' : 'blocked' };
        }
        return { delivered: true, deliveredVia: 'electron' };
      }

      if (process.platform === 'win32') {
        const win = this.#getWindow();
        if (win && !win.isFocused()) {
          win.flashFrame(true);
          win.once('focus', () => win.flashFrame(false));
        }
        await new Promise((resolve) => setTimeout(resolve, 400));
        if (!shownByElectron || failed) {
          if (!this.#tray) return { delivered: false, deliveredVia: 'blocked' };
          try {
            this.#tray.displayBalloon({
              title: input.title,
              content: input.body,
              iconType: input.priority === 'urgent' ? 'warning' : 'info',
              noSound: !settings.notificationSound,
            });
            return { delivered: true, deliveredVia: 'win_balloon' };
          } catch {
            return { delivered: false, deliveredVia: 'blocked' };
          }
        }
        return { delivered: true, deliveredVia: 'electron' };
      }
      return { delivered: true, deliveredVia: 'electron' };
    } catch (err) {
      console.error('[native-notification] dispatch failed', err);
      if (process.platform === 'darwin') {
        const ok = await fallbackMacOsNotification(
          input.title,
          input.body,
          settings.notificationSound,
        );
        return { delivered: ok, deliveredVia: ok ? 'macos_osascript' : 'blocked' };
      }
      if (process.platform === 'win32' && this.#tray) {
        try {
          this.#tray.displayBalloon({
            title: input.title,
            content: input.body,
            iconType: input.priority === 'urgent' ? 'warning' : 'info',
            noSound: !settings.notificationSound,
          });
          return { delivered: true, deliveredVia: 'win_balloon' };
        } catch {
          // fall through
        }
      }
      return { delivered: false, deliveredVia: 'blocked' };
    }
  }

  destroy(): void {
    this.#tray?.destroy();
    this.#tray = null;
  }
}
