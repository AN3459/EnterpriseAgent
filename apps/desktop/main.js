const { app, BrowserWindow, ipcMain, dialog } = require('electron');
const path = require('path');
const fs = require('fs');
const http = require('http');
const { spawn } = require('child_process');

const isSmokeTest = process.argv.includes('--smoke-test');
const DEFAULT_PORT = 9800;
const REPO_ROOT = path.resolve(__dirname, '../..');

let daemonProc = null;
let mainWindow = null;

function checkHealth(port = DEFAULT_PORT) {
  return new Promise((resolve) => {
    const req = http.get(`http://127.0.0.1:${port}/api/health`, { timeout: 1000 }, (res) => {
      let data = '';
      res.on('data', (c) => (data += c));
      res.on('end', () => {
        try {
          resolve({ ok: res.statusCode === 200, data: JSON.parse(data) });
        } catch {
          resolve({ ok: false });
        }
      });
    });
    req.on('error', () => resolve({ ok: false }));
    req.on('timeout', () => {
      req.destroy();
      resolve({ ok: false });
    });
  });
}

function findDaemonBinary() {
  const candidates = [
    path.join(REPO_ROOT, 'target/release/ea-daemon'),
    path.join(REPO_ROOT, 'target/debug/ea-daemon'),
  ];
  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  return null;
}

async function ensureLocalDaemon() {
  const existing = await checkHealth(DEFAULT_PORT);
  if (existing.ok) {
    return { startedByApp: false, port: DEFAULT_PORT };
  }

  const bin = findDaemonBinary();
  if (!bin) {
    return { startedByApp: false, error: 'ea-daemon binary not built yet' };
  }

  const args = ['serve', '--host', '127.0.0.1', '--port', String(DEFAULT_PORT)];
  if (isSmokeTest) {
    const smokeDataDir = path.join(app.getPath('temp'), `ea-smoke-${Date.now()}`);
    fs.mkdirSync(smokeDataDir, { recursive: true });
    args.push('--data-dir', smokeDataDir);
  }

  daemonProc = spawn(bin, args, {
    cwd: REPO_ROOT,
    stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env },
  });

  daemonProc.stdout.on('data', (chunk) => {
    if (!isSmokeTest) process.stdout.write(`[ea-daemon] ${chunk}`);
  });
  daemonProc.stderr.on('data', (chunk) => {
    if (!isSmokeTest) process.stderr.write(`[ea-daemon] ${chunk}`);
  });

  for (let i = 0; i < 30; i++) {
    const h = await checkHealth(DEFAULT_PORT);
    if (h.ok) {
      return { startedByApp: true, port: DEFAULT_PORT };
    }
    await new Promise((r) => setTimeout(r, 150));
  }

  return { startedByApp: true, error: 'ea-daemon healthcheck timed out' };
}

function createWindow() {
  mainWindow = new BrowserWindow({
    width: 1400,
    height: 880,
    minWidth: 1080,
    minHeight: 700,
    show: !isSmokeTest,
    titleBarStyle: 'hiddenInset',
    backgroundColor: '#141414',
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      additionalArguments: isSmokeTest ? ['--ea-smoke-test'] : [],
    },
  });

  if (isSmokeTest) {
    mainWindow.webContents.on('console-message', (details) => {
      if (details.level >= 2) {
        console.error(`[renderer:${details.level}] ${details.message}`);
      }
    });
    mainWindow.webContents.on('did-fail-load', (_e, code, desc) => {
      console.error('ELECTRON_SMOKE_LOAD_FAIL', code, desc);
      cleanupDaemon();
      app.exit(1);
    });
  }

  mainWindow.loadFile(path.join(__dirname, 'renderer/index.html'));
}

ipcMain.handle('ea:pick-directory', async () => {
  const res = await dialog.showOpenDialog(mainWindow, {
    properties: ['openDirectory', 'createDirectory'],
    title: 'Select Workspace Directory',
  });
  if (res.canceled || res.filePaths.length === 0) return null;
  return res.filePaths[0];
});

ipcMain.handle('ea:default-workspace', async () => {
  return REPO_ROOT;
});

ipcMain.handle('ea:daemon-status', async () => {
  return await checkHealth(DEFAULT_PORT);
});

ipcMain.on('ea:smoke-ready', (_event, payload) => {
  if (isSmokeTest) {
    if (payload && payload.ok) {
      console.log('ELECTRON_SMOKE_OK');
      cleanupDaemon();
      app.exit(0);
    } else {
      console.error('ELECTRON_SMOKE_FAILED', payload);
      cleanupDaemon();
      app.exit(1);
    }
  }
});

function cleanupDaemon() {
  if (daemonProc && !daemonProc.killed) {
    daemonProc.kill('SIGTERM');
    daemonProc = null;
  }
}

app.whenReady().then(async () => {
  const daemonInfo = await ensureLocalDaemon();
  if (daemonInfo.error && isSmokeTest) {
    console.error('ELECTRON_SMOKE_FAILED', daemonInfo.error);
    cleanupDaemon();
    app.exit(1);
    return;
  }
  createWindow();

  if (isSmokeTest) {
    setTimeout(() => {
      console.error('ELECTRON_SMOKE_TIMEOUT');
      cleanupDaemon();
      app.exit(1);
    }, 12000);
  }
});

app.on('before-quit', cleanupDaemon);
app.on('window-all-closed', () => {
  cleanupDaemon();
  app.quit();
});
