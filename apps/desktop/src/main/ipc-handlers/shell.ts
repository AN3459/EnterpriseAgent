import { dialog, shell } from 'electron';
import type { MainArguments } from '../../shared/desktop-contracts/edges.js';
import type { MainHandlerHost } from './types.js';

export function createShellHandlers(host: MainHandlerHost) {
  return {
    openExternal: async ({ url }: MainArguments<'openExternal'>) => {
      const parsed = new URL(url);
      if (parsed.protocol !== 'https:' && parsed.protocol !== 'http:') {
        return false;
      }
      await shell.openExternal(url);
      return true;
    },

    pickWorkspaceDirectory: async () => {
      const win = host.getWindow();
      const res = win
        ? await dialog.showOpenDialog(win, {
            properties: ['openDirectory', 'createDirectory'],
            title: 'Select Enterprise Workspace Folder',
          })
        : await dialog.showOpenDialog({
            properties: ['openDirectory', 'createDirectory'],
            title: 'Select Enterprise Workspace Folder',
          });
      if (res.canceled || res.filePaths.length === 0) return null;
      return res.filePaths[0] ?? null;
    },

    getDefaultWorkspace: async () => host.repoRoot,

    getWindowState: async () => {
      const win = host.getWindow();
      if (!win || win.isDestroyed()) {
        return { isMaximized: false, width: 1440, height: 900 };
      }
      const [width, height] = win.getSize();
      return { isMaximized: win.isMaximized(), width: width ?? 1440, height: height ?? 900 };
    },

    minimizeWindow: async () => {
      host.getWindow()?.minimize();
    },

    toggleMaximizeWindow: async () => {
      const win = host.getWindow();
      if (!win) return false;
      if (win.isMaximized()) {
        win.unmaximize();
        return false;
      }
      win.maximize();
      return true;
    },

    closeWindow: async () => {
      host.getWindow()?.close();
    },

    getThemePreference: async () => host.settings.get().theme,

    setThemePreference: async ({ theme }: MainArguments<'setThemePreference'>) => {
      await host.settings.update({ theme });
      return theme;
    },

    getHostDaemonStatus: async () => host.supervisor.diagnosticsSnapshot(),

    restartHostDaemon: async () => {
      const role = host.getCachedRole();
      if (role && role !== 'system_admin') {
        throw new Error('仅系统管理员（System Admin）可重启守护进程');
      }
      const diag = await host.supervisor.restart();
      host.coordinator.notifyEndpointChanged();
      return diag;
    },

    getHostDaemonLogs: async () => host.supervisor.getLogs(),

    pingMainEdge: async () => ({ ok: true, pid: process.pid }),

    getSidebarCollapsedPref: async () => host.settings.get().sidebarCollapsed,

    setSidebarCollapsedPref: async ({ collapsed }: MainArguments<'setSidebarCollapsedPref'>) => {
      await host.settings.update({ sidebarCollapsed: collapsed });
      return collapsed;
    },
  };
}
