/** Shell & local host daemon supervision RPC contracts. */
import { rpcMethod } from '../ipc/declaration.js';
import { rpcBoolean, rpcNumber, rpcOptional, rpcString } from '../ipc/schema.js';
import type {
  HostDaemonDiagnostics,
  NativeNotificationDelivery,
  NotificationPreferences,
  PickedAttachmentPayload,
} from '../ea-types.js';
import type { Locale } from '../i18n/index.js';
import { localePreferenceField, nonBlankString, themePreferenceField } from './fields.js';

export function createShellMethods() {
  return {
    openExternal: rpcMethod<boolean>().args({
      url: rpcString(),
    }),
    pickWorkspaceDirectory: rpcMethod<string | null>().noArgs,
    pickAttachmentFiles: rpcMethod<PickedAttachmentPayload[]>().noArgs,
    readLocalFileForAttachment: rpcMethod<PickedAttachmentPayload | null>().args({
      filePath: nonBlankString,
    }),
    saveAttachmentToDisk: rpcMethod<{ saved: boolean; savedPath?: string }>().args({
      sessionId: nonBlankString,
      attachmentId: nonBlankString,
      suggestedName: rpcOptional(rpcString()),
    }),
    getDefaultWorkspace: rpcMethod<string>().noArgs,
    getWindowState: rpcMethod<{ isMaximized: boolean; width: number; height: number }>().noArgs,
    minimizeWindow: rpcMethod<void>().noArgs,
    toggleMaximizeWindow: rpcMethod<boolean>().noArgs,
    closeWindow: rpcMethod<void>().noArgs,
    quitApplication: rpcMethod<void>().noArgs,
    showNativeNotification: rpcMethod<NativeNotificationDelivery>().args({
      id: nonBlankString,
      title: nonBlankString,
      body: nonBlankString,
      priority: rpcString(),
      targetSessionId: rpcOptional(rpcString()),
      unreadCount: rpcOptional(rpcNumber()),
    }),
    setUnreadBadgeCount: rpcMethod<void>().args({
      count: rpcNumber(),
    }),
    openSystemNotificationSettings: rpcMethod<boolean>().noArgs,
    getNotificationPreferences: rpcMethod<NotificationPreferences>().noArgs,
    updateNotificationPreferences: rpcMethod<NotificationPreferences>().args({
      minimizeToTray: rpcOptional(rpcBoolean()),
      desktopNotifications: rpcOptional(rpcBoolean()),
      notificationSound: rpcOptional(rpcBoolean()),
      doNotDisturb: rpcOptional(rpcBoolean()),
    }),
    getThemePreference: rpcMethod<'dark' | 'light'>().noArgs,
    setThemePreference: rpcMethod<'dark' | 'light'>().args({
      theme: themePreferenceField,
    }),
    getLocalePreference: rpcMethod<Locale>().noArgs,
    setLocalePreference: rpcMethod<Locale>().args({
      locale: localePreferenceField,
    }),
    getHostDaemonStatus: rpcMethod<HostDaemonDiagnostics>().noArgs,
    restartHostDaemon: rpcMethod<HostDaemonDiagnostics>().noArgs,
    getHostDaemonLogs: rpcMethod<string[]>().noArgs,
    pingMainEdge: rpcMethod<{ ok: boolean; pid: number }>().noArgs,
    setSidebarCollapsedPref: rpcMethod<boolean>().args({
      collapsed: rpcBoolean(),
    }),
    getSidebarCollapsedPref: rpcMethod<boolean>().noArgs,
  };
}

export type ShellMethods = ReturnType<typeof createShellMethods>;
