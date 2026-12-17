/**
 * Electron Main Process Entrypoint (`build/app/main/index.cjs`).
 *
 * Orchestrates:
 * - Single-instance lock (disabled under isolated `--smoke-test` harnesses)
 * - Persistent atomic host settings (`HostSettingsStore`)
 * - Managed local `ea-daemon` sidecar (`LocalDaemonSupervisor`)
 * - Coordinator Runtime (`MessageChannelMain` v3 wire bridge via `CoordinatorDataOwner`)
 * - Verified `main` RPC edge (`serveMainEdge` + `appWindow` sender trust)
 * - Strict BrowserWindow navigation confinement & window bounds persistence
 */
import fs from 'node:fs';
import path from 'node:path';
import { BrowserWindow, app, ipcMain, shell } from 'electron';
import { createCoordinatorRuntime } from '../coordinator/orchestration/index.js';
import { mainEdgeDeclaration } from '../shared/desktop-contracts/edges.js';
import { rpcEventChannel } from '../shared/ipc/client.js';
import { parseAppRoute } from '../shared/link-registry/index.js';
import { applyApplicationMenu } from './app-menu.js';
import { CoordinatorDataOwner } from './coordinator-data/owner.js';
import { serveMainEdge } from './ipc/main-edge.js';
import { restrictWindowNavigation } from './ipc/sender-trust.js';
import { buildMainEdgeHandlers } from './ipc-handlers/index.js';
import { LocalDaemonSupervisor } from './local-exec-health/index.js';
import { FIXED_DAEMON_PORT, HostSettingsStore } from './settings/index.js';
import { APP_USER_MODEL_ID, SystemTrayController } from './tray-and-notifications.js';
import type { SystemRole } from '../shared/ea-types.js';
import { translate } from '../shared/i18n/index.js';

const isSmokeTest = process.argv.includes('--smoke-test');
app.setName('EnterpriseAgent');

function ensureWindowsNotificationAumid(desktopRootPath: string): void {
  if (process.platform !== 'win32') return;
  if (app.isPackaged) {
    app.setAppUserModelId(APP_USER_MODEL_ID);
    return;
  }
  try {
    const startMenuPrograms = path.join(
      app.getPath('appData'),
      'Microsoft',
      'Windows',
      'Start Menu',
      'Programs',
    );
    fs.mkdirSync(startMenuPrograms, { recursive: true });
    const lnkPath = path.join(startMenuPrograms, 'EnterpriseAgent.lnk');
    const ok = shell.writeShortcutLink(lnkPath, 'create', {
      target: process.execPath,
      args: `"${desktopRootPath}"`,
      cwd: desktopRootPath,
      description: 'EnterpriseAgent AI Workspace',
      appUserModelId: APP_USER_MODEL_ID,
    });
    app.setAppUserModelId(ok ? APP_USER_MODEL_ID : process.execPath);
  } catch {
    app.setAppUserModelId(process.execPath);
  }
}
const appBuildRoot = path.resolve(__dirname, '..');
const desktopRoot = path.resolve(appBuildRoot, '../..');
const repoRoot = path.resolve(desktopRoot, '../..');
const rendererEntryFile = path.join(appBuildRoot, 'renderer', 'index.html');
const preloadEntryFile = path.join(appBuildRoot, 'preload', 'index.cjs');

let mainWindow: BrowserWindow | null = null;
let isQuitting = false;
let trayController: SystemTrayController | null = null;

if (!isSmokeTest) {
  const gotLock = app.requestSingleInstanceLock();
  if (!gotLock) {
    app.quit();
  }
}

async function bootstrap(): Promise<void> {
  await app.whenReady();
  ensureWindowsNotificationAumid(desktopRoot);

  const smokePort = Number(process.env.EA_SMOKE_PORT || '19800');
  const settings = await HostSettingsStore.load(
    app.getPath('userData'),
    isSmokeTest ? smokePort : FIXED_DAEMON_PORT,
    {
      forceUrl: isSmokeTest ? `http://127.0.0.1:${smokePort}` : undefined,
      bundledConfigPath: path.join(appBuildRoot, 'bundled-server-config.json'),
      systemLanguages: app.getPreferredSystemLanguages(),
    },
  );
  applyApplicationMenu(settings.get().locale);

  if (isSmokeTest) {
    await settings.update({
      daemonUrl: `http://127.0.0.1:${smokePort}`,
      authToken: process.env.EA_AUTH_TOKEN?.trim() || '',
      authSessionToken: '',
      activePrincipalId: 'usr_alice',
    });
  }

  let activeSessionToken = isSmokeTest ? '' : settings.get().authSessionToken;
  let cachedRole: SystemRole | null = null;

  const supervisor = new LocalDaemonSupervisor({
    repoRoot: app.isPackaged ? app.getPath('userData') : repoRoot,
    dataDirOverride: process.env.EA_DATA_DIR || undefined,
    daemonUrl: settings.get().daemonUrl,
    authToken: settings.get().authToken,
    getLocale: () => settings.get().locale,
  });

  const diag = await supervisor.ensureStarted();
  if (isSmokeTest) {
    // Only report the supervisor's timing fields. Raw daemon logs may contain user data.
    const startup = diag.logs.at(-1)?.match(
      /^daemon (?:ready in|startup failed after) (\d+)ms \(.*?last_phase=([a-z0-9_]+)[,)]/i,
    );
    if (startup) console.info(`[smoke] startup_ms=${startup[1]} phase=${startup[2]}`);
  }
  if (isSmokeTest && !diag.reachable) {
    console.error('ELECTRON_SMOKE_FAILED', diag.lastError ?? 'ea-daemon unreachable');
    supervisor.stop();
    app.exit(1);
    return;
  }

  const coordinator = createCoordinatorRuntime({
    connection: {
      getBaseUrl: () => settings.get().daemonUrl,
      getAuthToken: () => settings.get().authToken,
      getPrincipalId: () => settings.get().activePrincipalId,
      getSessionToken: () => activeSessionToken,
    },
  });

  const owner = new CoordinatorDataOwner(coordinator);
  owner.register(ipcMain, () => mainWindow?.webContents);

  const server = serveMainEdge(
    mainEdgeDeclaration,
    {
      ipcMain,
      getTrustedContents: () => mainWindow?.webContents,
      broadcast: (channel, payload) => {
        if (mainWindow && !mainWindow.isDestroyed()) {
          mainWindow.webContents.send(channel, payload);
        }
      },
    },
    buildMainEdgeHandlers({
      repoRoot,
      isPackaged: app.isPackaged,
      settings,
      supervisor,
      coordinator,
      getWindow: () => mainWindow,
      getTray: () => trayController,
      isSmokeTest,
      quitApplication: () => {
        isQuitting = true;
        app.quit();
      },
      showMainWindow: () => {
        if (!mainWindow) mainWindow = createMainWindow();
        if (mainWindow.isMinimized()) mainWindow.restore();
        mainWindow.show();
        mainWindow.focus();
      },
      emitMainEvent: (event, payload) => {
        if (mainWindow && !mainWindow.isDestroyed()) {
          mainWindow.webContents.send(rpcEventChannel(mainEdgeDeclaration.edge, event), payload);
        }
      },
      getSessionToken: () => activeSessionToken,
      setSessionToken: async (token, persist, principalId) => {
        activeSessionToken = token;
        await settings.update({
          authSessionToken: persist ? token : '',
          ...(principalId ? { activePrincipalId: principalId } : {}),
        });
      },
      getCachedRole: () => cachedRole,
      setCachedRole: (role) => {
        cachedRole = role;
      },
      onLocaleChanged: (locale) => applyApplicationMenu(locale),
    }),
  );

  const createMainWindow = (): BrowserWindow => {
    const bounds = settings.get().windowBounds;
    const win = new BrowserWindow({
      width: bounds.width,
      height: bounds.height,
      ...(bounds.x !== undefined && bounds.y !== undefined ? { x: bounds.x, y: bounds.y } : {}),
      minWidth: 1080,
      minHeight: 700,
      show: !isSmokeTest,
      title: translate(settings.get().locale, 'app.windowTitle'),
      ...(process.platform === 'darwin'
        ? { titleBarStyle: 'hiddenInset' as const, trafficLightPosition: { x: 18, y: 18 } }
        : {}),
      backgroundColor: settings.get().theme === 'light' ? '#fcfcfc' : '#121212',
      webPreferences: {
        preload: preloadEntryFile,
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
        additionalArguments: isSmokeTest ? ['--ea-smoke-test'] : [],
        backgroundThrottling: false,
      },
    });

    if (bounds.isMaximized && !isSmokeTest) {
      win.maximize();
    }

    restrictWindowNavigation(win.webContents, { file: rendererEntryFile });

    win.on('resized', () => {
      if (!win.isMaximized()) {
        const [width, height] = win.getSize();
        void settings.update({ windowBounds: { width, height, isMaximized: false } });
      }
    });
    win.on('moved', () => {
      if (!win.isMaximized()) {
        const [x, y] = win.getPosition();
        const [width, height] = win.getSize();
        void settings.update({ windowBounds: { width, height, x, y } });
      }
    });
    win.on('close', (event) => {
      if (!isQuitting && !isSmokeTest && settings.get().minimizeToTray) {
        event.preventDefault();
        win.hide();
      }
    });

    win.on('closed', () => {
      owner.revoke();
      if (mainWindow === win) mainWindow = null;
    });

    if (isSmokeTest) {
      win.webContents.on('console-message', (details) => {
        if (details.level === 'warning' || details.level === 'error') {
          console.error(`[renderer:${details.level}] ${details.message}`);
        }
      });
      win.webContents.on('did-fail-load', (_e, code, desc) => {
        console.error('ELECTRON_SMOKE_LOAD_FAIL', code, desc);
        owner.dispose();
        server.dispose();
        supervisor.stop();
        app.exit(1);
      });
    }

    void win.loadFile(rendererEntryFile);
    return win;
  };

  mainWindow = createMainWindow();
  const showMainWindow = () => {
    if (!mainWindow) mainWindow = createMainWindow();
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  };
  trayController = new SystemTrayController({
    settings,
    getWindow: () => mainWindow,
    showWindow: showMainWindow,
    emit: (event, payload) => {
      if (mainWindow && !mainWindow.isDestroyed()) {
        mainWindow.webContents.send(rpcEventChannel(mainEdgeDeclaration.edge, event), payload);
      }
    },
    quit: () => {
      isQuitting = true;
      app.quit();
    },
    isSmokeTest,
  });
  trayController.create();
  trayController.setUnread(0);

  app.on('second-instance', (_event, argv) => {
    if (mainWindow) {
      if (mainWindow.isMinimized()) mainWindow.restore();
      mainWindow.show();
      mainWindow.focus();
      const deepLink = argv.find(
        (a) => a.startsWith('enterprise-agent://') || a.startsWith('grokbot://'),
      );
      if (deepLink) {
        const parsed = parseAppRoute(deepLink);
        if (parsed) {
          mainWindow.webContents.send(
            rpcEventChannel(mainEdgeDeclaration.edge, 'deep-link'),
            parsed,
          );
        }
      }
    }
  });

  app.on('activate', () => {
    if (BrowserWindow.getAllWindows().length === 0) {
      showMainWindow();
    } else if (mainWindow) {
      mainWindow.show();
      mainWindow.focus();
    }
  });

  ipcMain.on('ea:smoke-ready', (_event, payload: { ok: boolean; error?: string } | undefined) => {
    if (!isSmokeTest) return;
    if (payload?.ok) {
      console.log('ELECTRON_SMOKE_OK');
      owner.dispose();
      server.dispose();
      supervisor.stop();
      app.exit(0);
    } else {
      console.error('ELECTRON_SMOKE_FAILED', payload);
      owner.dispose();
      server.dispose();
      supervisor.stop();
      app.exit(1);
    }
  });

  if (isSmokeTest) {
    setTimeout(() => {
      console.error('ELECTRON_SMOKE_TIMEOUT');
      owner.dispose();
      server.dispose();
      supervisor.stop();
      app.exit(1);
    }, 15000);
  }

  app.on('before-quit', () => {
    isQuitting = true;
    trayController?.destroy();
    trayController = null;
    owner.dispose();
    server.dispose();
    supervisor.stop();
  });

  app.on('window-all-closed', () => {
    if (isSmokeTest || isQuitting) {
      app.quit();
      return;
    }
    if (!settings.get().minimizeToTray) {
      app.quit();
    }
  });
}

void bootstrap().catch((err) => {
  console.error('[main] Fatal bootstrap error:', err);
  process.exit(1);
});
