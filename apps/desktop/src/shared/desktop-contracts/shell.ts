/** Shell & local host daemon supervision RPC contracts. */
import { rpcMethod } from '../ipc/declaration.js';
import { rpcBoolean, rpcString } from '../ipc/schema.js';
import type { HostDaemonDiagnostics } from '../ea-types.js';
import { themePreferenceField } from './fields.js';

export function createShellMethods() {
  return {
    openExternal: rpcMethod<boolean>().args({
      url: rpcString(),
    }),
    pickWorkspaceDirectory: rpcMethod<string | null>().noArgs,
    getDefaultWorkspace: rpcMethod<string>().noArgs,
    getWindowState: rpcMethod<{ isMaximized: boolean; width: number; height: number }>().noArgs,
    minimizeWindow: rpcMethod<void>().noArgs,
    toggleMaximizeWindow: rpcMethod<boolean>().noArgs,
    closeWindow: rpcMethod<void>().noArgs,
    getThemePreference: rpcMethod<'dark' | 'light'>().noArgs,
    setThemePreference: rpcMethod<'dark' | 'light'>().args({
      theme: themePreferenceField,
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
