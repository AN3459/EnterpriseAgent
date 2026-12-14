/**
 * End-to-end Electron smoke runner:
 * Launches the compiled desktop app in `--smoke-test` mode against an isolated temp profile
 * and verifies that `ea-daemon`, the `main` RPC edge, the Coordinator `MessagePort` v3 session,
 * and the React UI mount & roundtrip cleanly.
 */
import { spawn } from 'node:child_process';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const electronBin = require('electron');
const desktopRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

async function runProfile(profileKind) {
  // Some CI shells export ELECTRON_RUN_AS_NODE=1; the smoke runner must still launch a real
  // Electron main process so BrowserWindow/Tray/Notification are available.
  const electronEnv = { ...process.env };
  delete electronEnv.ELECTRON_RUN_AS_NODE;
  const tempRoot = await fs.mkdtemp(path.join(os.tmpdir(), 'ea-desktop-smoke-'));
  const userDataDir = path.join(tempRoot, 'user-data');
  const dataDir = path.join(tempRoot, 'daemon-data');
  await fs.mkdir(userDataDir, { recursive: true });
  await fs.mkdir(dataDir, { recursive: true });

  const envExtra = {};
  if (profileKind === 'personal_off') {
    const example = await fs.readFile(path.resolve(desktopRoot, '../../deploy/enterprise.example.toml'), 'utf8');
    await fs.writeFile(path.join(dataDir, 'config.toml'), example.replace('mode = "enterprise"', 'mode = "legacy"'));
    envExtra.EA_SMOKE_PORT = '19801';
  } else if (profileKind === 'enterprise') {
    const example = await fs.readFile(path.resolve(desktopRoot, '../../deploy/enterprise.example.toml'), 'utf8');
    await fs.writeFile(path.join(dataDir, 'config.toml'), example);
    envExtra.EA_SMOKE_PORT = '19802';
    envExtra.EA_AUTH_TOKEN = 'stage-a-smoke-token';
  } else {
    envExtra.EA_SMOKE_PORT = '19800';
  }
  const child = spawn(
    electronBin,
    [desktopRoot, '--smoke-test', `--user-data-dir=${userDataDir}`],
    {
      cwd: desktopRoot,
      env: {
        ...electronEnv,
        EA_DATA_DIR: dataDir,
        ...envExtra,
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    },
  );

  let stdout = '';
  let stderr = '';
  child.stdout.on('data', (chunk) => {
    const s = chunk.toString();
    stdout += s;
    process.stdout.write(s);
  });
  child.stderr.on('data', (chunk) => {
    const s = chunk.toString();
    stderr += s;
    process.stderr.write(s);
  });

  const code = await new Promise((resolve) => {
    const timer = setTimeout(() => {
      child.kill('SIGKILL');
      resolve(124);
    }, 20000);
    child.on('exit', (exitCode) => {
      clearTimeout(timer);
      resolve(exitCode ?? 1);
    });
  });

  await fs.rm(tempRoot, { recursive: true, force: true, maxRetries: 6, retryDelay: 120 });

  if (code !== 0 || !stdout.includes('ELECTRON_SMOKE_OK')) {
    console.error(`[smoke] Failed (${profileKind}, exit=${code})\n${stderr}`);
    process.exit(code === 0 ? 1 : code);
  }
}

runProfile('default')
  .then(() => runProfile('personal_off'))
  .then(() => runProfile('enterprise'))
  .catch((error) => {
    console.error('[smoke] Error:', error);
    process.exit(1);
  });
