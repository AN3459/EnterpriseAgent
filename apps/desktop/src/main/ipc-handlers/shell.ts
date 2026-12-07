import fs from 'node:fs/promises';
import path from 'node:path';
import { dialog, shell } from 'electron';
import type { MainArguments } from '../../shared/desktop-contracts/edges.js';
import type { AttachmentKind, EmployeeSheetResult, PickedAttachmentPayload } from '../../shared/ea-types.js';
import { translate } from '../../shared/i18n/index.js';
import type { Locale } from '../../shared/i18n/index.js';
import { EmployeeSheetParseError, MAX_EMPLOYEE_SHEET_BYTES, parseEmployeeSpreadsheet } from '../employee-spreadsheet-parser.js';
import { defaultWorkspaceForEndpoint } from '../settings/daemon-probe.js';
import type { MainHandlerHost } from './types.js';

const MAX_IMAGE_BYTES = 25 * 1024 * 1024;
const MAX_FILE_BYTES = 50 * 1024 * 1024;
const MAX_INLINE_PREVIEW_BYTES = 8 * 1024 * 1024;

function inferAttachmentMimeAndKind(filename: string): { mimeType: string; kind: AttachmentKind } {
  const ext = path.extname(filename).toLowerCase().replace(/^\./, '');
  switch (ext) {
    case 'png':
      return { mimeType: 'image/png', kind: 'image' };
    case 'jpg':
    case 'jpeg':
      return { mimeType: 'image/jpeg', kind: 'image' };
    case 'gif':
      return { mimeType: 'image/gif', kind: 'image' };
    case 'webp':
      return { mimeType: 'image/webp', kind: 'image' };
    case 'svg':
      return { mimeType: 'image/svg+xml', kind: 'image' };
    case 'bmp':
      return { mimeType: 'image/bmp', kind: 'image' };
    case 'pdf':
      return { mimeType: 'application/pdf', kind: 'pdf' };
    case 'md':
    case 'markdown':
      return { mimeType: 'text/markdown', kind: 'text' };
    case 'json':
      return { mimeType: 'application/json', kind: 'text' };
    case 'csv':
      return { mimeType: 'text/csv', kind: 'text' };
    case 'yaml':
    case 'yml':
    case 'toml':
    case 'txt':
    case 'log':
    case 'rs':
    case 'ts':
    case 'tsx':
    case 'js':
    case 'jsx':
    case 'py':
    case 'go':
    case 'java':
    case 'c':
    case 'cpp':
    case 'h':
    case 'css':
    case 'html':
    case 'sh':
    case 'sql':
    case 'xml':
      return { mimeType: 'text/plain; charset=utf-8', kind: 'text' };
    default:
      return { mimeType: 'application/octet-stream', kind: 'file' };
  }
}

async function readPickedLocalFile(
  filePath: string,
  locale: Locale,
): Promise<PickedAttachmentPayload | null> {
  const stat = await fs.stat(filePath).catch(() => null);
  if (!stat || !stat.isFile()) return null;
  const filename = path.basename(filePath);
  const { mimeType, kind } = inferAttachmentMimeAndKind(filename);
  const limit = kind === 'image' ? MAX_IMAGE_BYTES : MAX_FILE_BYTES;
  if (stat.size > limit) {
    throw new Error(
      translate(locale, 'dialogs.attachmentTooLarge', {
        name: filename,
        size: Math.round(limit / (1024 * 1024)),
      }),
    );
  }
  const buf = await fs.readFile(filePath);
  const bytesBase64 = buf.toString('base64');
  const previewDataUrl =
    kind === 'image' && buf.byteLength <= MAX_INLINE_PREVIEW_BYTES
      ? `data:${mimeType};base64,${bytesBase64}`
      : undefined;
  return {
    filename,
    mimeType,
    byteSize: buf.byteLength,
    kind,
    sourcePath: filePath,
    bytesBase64,
    previewDataUrl,
  };
}

export function createShellHandlers(host: MainHandlerHost) {
  const tr = (key: Parameters<typeof translate>[1], params?: Parameters<typeof translate>[2]) =>
    translate(host.settings.get().locale, key, params);

  const requireImportAdmin = () => {
    if (host.getCachedRole() !== 'system_admin' || !host.getSessionToken()) {
      throw new Error(tr('dialogs.adminConfigOnly'));
    }
  };

  const parseSheet = (filename: string, data: Uint8Array): EmployeeSheetResult => {
    try {
      return { ok: true, sheet: parseEmployeeSpreadsheet(path.basename(filename), data) };
    } catch (error) {
      return { ok: false, error: error instanceof EmployeeSheetParseError ? error.code : 'malformed_sheet' };
    }
  };

  return {
    openExternal: async ({ url }: MainArguments<'openExternal'>) => {
      const parsed = new URL(url);
      if (parsed.protocol !== 'https:' && parsed.protocol !== 'http:') {
        return false;
      }
      await shell.openExternal(url);
      return true;
    },

    pickAndParseEmployeeSheet: async (): Promise<EmployeeSheetResult | null> => {
      requireImportAdmin();
      const options: Electron.OpenDialogOptions = {
        title: translate(host.settings.get().locale, 'employeeImport.pick'),
        properties: ['openFile'],
        filters: [{ name: 'Excel / CSV / TSV', extensions: ['xlsx', 'csv', 'tsv', 'xls'] }],
      };
      const window = host.getWindow();
      const selected = window ? await dialog.showOpenDialog(window, options) : await dialog.showOpenDialog(options);
      const file = selected.filePaths[0];
      if (selected.canceled || !file) return null;
      requireImportAdmin();
      try {
        const stat = await fs.stat(file);
        if (!stat.isFile()) return { ok: false, error: 'file_io' };
        if (stat.size > MAX_EMPLOYEE_SHEET_BYTES) return { ok: false, error: 'file_too_large' };
        return parseSheet(file, await fs.readFile(file));
      } catch {
        return { ok: false, error: 'file_io' };
      }
    },

    parseDroppedEmployeeSheet: async ({ filename, base64 }: MainArguments<'parseDroppedEmployeeSheet'>): Promise<EmployeeSheetResult> => {
      requireImportAdmin();
      if (base64.length > Math.ceil(MAX_EMPLOYEE_SHEET_BYTES / 3) * 4) {
        return { ok: false, error: 'file_too_large' };
      }
      return parseSheet(filename, Buffer.from(base64, 'base64'));
    },

    saveEmployeeImportTemplate: async () => {
      requireImportAdmin();
      const options: Electron.SaveDialogOptions = {
        title: translate(host.settings.get().locale, 'employeeImport.downloadTemplate'),
        defaultPath: 'employee-import-template.csv',
        filters: [{ name: 'CSV', extensions: ['csv'] }],
      };
      const window = host.getWindow();
      const selected = window ? await dialog.showSaveDialog(window, options) : await dialog.showSaveDialog(options);
      if (selected.canceled || !selected.filePath) return { saved: false };
      requireImportAdmin();
      const template = [
        'employee_id,display_name,email,department,role_title,location,manager_name,system_role,password,id',
        'E2001,Sample Employee A,employee-a@example.com,Engineering,Engineer,Shanghai,,member,,',
        'E2002,Sample Employee B,employee-b@example.com,Operations,Analyst,Tokyo,,member,,',
        '',
      ].join('\r\n');
      await fs.writeFile(selected.filePath, `\uFEFF${template}`, 'utf8');
      return { saved: true };
    },

    pickWorkspaceDirectory: async () => {
      const win = host.getWindow();
      const res = win
        ? await dialog.showOpenDialog(win, {
            properties: ['openDirectory', 'createDirectory'],
            title: tr('dialogs.pickWorkspaceTitle'),
          })
        : await dialog.showOpenDialog({
            properties: ['openDirectory', 'createDirectory'],
            title: tr('dialogs.pickWorkspaceTitle'),
          });
      if (res.canceled || res.filePaths.length === 0) return null;
      return res.filePaths[0] ?? null;
    },

    pickAttachmentFiles: async () => {
      const win = host.getWindow();
      const options: Electron.OpenDialogOptions = {
        properties: ['openFile', 'multiSelections'],
        title: tr('dialogs.pickAttachmentsTitle'),
      };
      const res = win
        ? await dialog.showOpenDialog(win, options)
        : await dialog.showOpenDialog(options);
      if (res.canceled || res.filePaths.length === 0) return [];
      const out: PickedAttachmentPayload[] = [];
      for (const fp of res.filePaths) {
        const picked = await readPickedLocalFile(fp, host.settings.get().locale);
        if (picked) out.push(picked);
      }
      return out;
    },

    readLocalFileForAttachment: async ({
      filePath,
    }: MainArguments<'readLocalFileForAttachment'>) => {
      return readPickedLocalFile(filePath, host.settings.get().locale);
    },

    saveAttachmentToDisk: async ({
      sessionId,
      attachmentId,
      suggestedName,
    }: MainArguments<'saveAttachmentToDisk'>) => {
      const cfg = host.settings.get();
      const base = cfg.daemonUrl.replace(/\/+$/, '');
      const url = `${base}/api/sessions/${encodeURIComponent(sessionId)}/attachments/${encodeURIComponent(attachmentId)}`;
      const headers: Record<string, string> = {
        'X-EA-Principal': cfg.activePrincipalId || 'usr_alice',
      };
      const sessTok = host.getSessionToken().trim();
      if (sessTok) headers['X-EA-Session-Token'] = sessTok;
      if (cfg.authToken.trim()) headers['Authorization'] = `Bearer ${cfg.authToken.trim()}`;

      const resp = await fetch(url, { headers });
      if (!resp.ok) {
        throw new Error(tr('dialogs.downloadFailed', { status: resp.status }));
      }
      const bytes = Buffer.from(await resp.arrayBuffer());
      const defaultPath = suggestedName?.trim() || `${attachmentId}.bin`;
      const win = host.getWindow();
      const saveOpts: Electron.SaveDialogOptions = {
        title: tr('dialogs.saveAttachmentTitle'),
        defaultPath,
      };
      const res = win
        ? await dialog.showSaveDialog(win, saveOpts)
        : await dialog.showSaveDialog(saveOpts);
      if (res.canceled || !res.filePath) {
        return { saved: false };
      }
      await fs.writeFile(res.filePath, bytes);
      return { saved: true, savedPath: res.filePath };
    },

    getDefaultWorkspace: async () =>
      defaultWorkspaceForEndpoint(host.isPackaged ?? false, host.settings.get().daemonUrl, host.repoRoot),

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
      const win = host.getWindow();
      if (!win) return;
      if (!host.isSmokeTest && host.settings.get().minimizeToTray) {
        win.hide();
        return;
      }
      win.close();
    },

    quitApplication: async () => {
      host.quitApplication?.();
    },

    showNativeNotification: async (args: MainArguments<'showNativeNotification'>) =>
      (await host.getTray?.()?.dispatch({
        id: args.id,
        title: args.title,
        body: args.body,
        priority: args.priority as 'info' | 'success' | 'warning' | 'urgent',
        targetSessionId: args.targetSessionId ?? null,
        unreadCount: args.unreadCount,
      })) ?? { delivered: false, deliveredVia: 'blocked' as const },

    openSystemNotificationSettings: async () => {
      const url =
        process.platform === 'darwin'
          ? 'x-apple.systempreferences:com.apple.Notifications-Settings.extension'
          : process.platform === 'win32'
            ? 'ms-settings:notifications'
            : '';
      if (!url) return false;
      await shell.openExternal(url);
      return true;
    },

    setUnreadBadgeCount: async ({ count }: MainArguments<'setUnreadBadgeCount'>) => {
      host.getTray?.()?.setUnread(count);
    },

    getNotificationPreferences: async () =>
      host.getTray?.()?.preferences() ?? {
        minimizeToTray: host.settings.get().minimizeToTray,
        desktopNotifications: host.settings.get().desktopNotifications,
        notificationSound: host.settings.get().notificationSound,
        doNotDisturb: host.settings.get().doNotDisturb,
      },

    updateNotificationPreferences: async (
      patch: MainArguments<'updateNotificationPreferences'>,
    ) =>
      host.getTray?.()?.updatePreferences(patch) ??
      host.settings.update(patch).then(() => ({
        minimizeToTray: host.settings.get().minimizeToTray,
        desktopNotifications: host.settings.get().desktopNotifications,
        notificationSound: host.settings.get().notificationSound,
        doNotDisturb: host.settings.get().doNotDisturb,
      })),

    getThemePreference: async () => host.settings.get().theme,

    setThemePreference: async ({ theme }: MainArguments<'setThemePreference'>) => {
      await host.settings.update({ theme });
      return theme;
    },

    getLocalePreference: async () => host.settings.get().locale,

    setLocalePreference: async ({ locale }: MainArguments<'setLocalePreference'>) => {
      await host.settings.update({ locale });
      host.onLocaleChanged?.(locale);
      return locale;
    },

    getHostDaemonStatus: async () => host.supervisor.diagnosticsSnapshot(),

    restartHostDaemon: async () => {
      const role = host.getCachedRole();
      if (role && role !== 'system_admin') {
        throw new Error(tr('dialogs.adminRestartOnly'));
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
