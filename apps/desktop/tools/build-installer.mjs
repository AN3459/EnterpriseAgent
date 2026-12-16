import { spawn } from 'node:child_process';
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const desktop = fileURLToPath(new URL('..', import.meta.url));
const configPath = path.join(desktop, 'build', 'app', 'bundled-server-config.json');
const builder = path.join(desktop, 'node_modules', 'electron-builder', 'out', 'cli', 'cli.js');
const help =
  'Usage: build-client-installer --server URL [--token TOKEN | --token-file FILE] [--server-label LABEL] [--platform mac|win|all] [--electron-mirror URL] [--proxy URL] [--probe]';
const { values } = parseArgs({
  options: {
    server: { type: 'string' },
    token: { type: 'string' },
    'token-file': { type: 'string' },
    'server-label': { type: 'string' },
    platform: { type: 'string', default: process.platform === 'darwin' ? 'mac' : 'win' },
    'electron-mirror': { type: 'string' },
    proxy: { type: 'string' },
    probe: { type: 'boolean', default: false },
    help: { type: 'boolean', short: 'h' },
  },
});
if (values.help) {
  console.log(help);
  process.exit(0);
}
const fail = (message) => {
  console.error(message);
  process.exit(1);
};

let server;
try {
  server = new URL(values.server);
} catch {
  fail(help);
}
if (
  !['http:', 'https:'].includes(server.protocol) ||
  server.username ||
  server.password ||
  server.search ||
  server.hash
) {
  fail('Server must be an HTTP(S) base URL without embedded credentials, a query, or a fragment.');
}
if (!['mac', 'win', 'all'].includes(values.platform)) fail(help);
if (values.platform !== 'win' && process.platform !== 'darwin') {
  fail('Building macOS installers requires a macOS host. Use --platform win on Windows.');
}
if (values.token !== undefined && values['token-file']) fail('Choose --token or --token-file.');
let token = values.token ?? process.env.EA_AUTH_TOKEN ?? '';
if (values['token-file']) {
  const file = (await fs.readFile(values['token-file'], 'utf8')).trim();
  const tokenLine = file.split(/\r?\n/).find((line) => line.startsWith('EA_AUTH_TOKEN='));
  token = tokenLine ? tokenLine.slice('EA_AUTH_TOKEN='.length) : file;
}
if (/\r|\n/.test(token)) fail('The gateway token must be a single line.');

const defaultElectronMirror = 'https://cdn.npmmirror.com/binaries/electron/';
const defaultBuilderBinariesMirror = 'https://npmmirror.com/mirrors/electron-builder-binaries/';
if (values['electron-mirror']) {
  process.env.ELECTRON_MIRROR = values['electron-mirror'].trim();
} else if (!process.env.ELECTRON_MIRROR) {
  process.env.ELECTRON_MIRROR = defaultElectronMirror;
}
if (!process.env.ELECTRON_BUILDER_BINARIES_MIRROR) {
  process.env.ELECTRON_BUILDER_BINARIES_MIRROR = defaultBuilderBinariesMirror;
}

if (values.proxy) {
  process.env.HTTPS_PROXY = values.proxy;
  process.env.NO_PROXY = 'localhost,127.0.0.1';
  // @electron/get 只在 ELECTRON_GET_USE_PROXY 置位时才启用代理
  //（它内部用的 got 11 不会自动读 HTTPS_PROXY）。
  process.env.ELECTRON_GET_USE_PROXY = '1';
}

if (values.probe) {
  const baseUrl = server.href.replace(/\/+$/, '');
  const headers = token.trim() ? { Authorization: `Bearer ${token.trim()}` } : {};
  const healthRes = await fetch(`${baseUrl}/api/health`, { headers, signal: AbortSignal.timeout(4000) });
  if (!healthRes.ok) {
    fail(`Server health probe failed at ${baseUrl}/api/health (HTTP ${healthRes.status}).`);
  }
  const readyRes = await fetch(`${baseUrl}/api/readiness`, { headers, signal: AbortSignal.timeout(4000) });
  if (readyRes.status >= 500) {
    fail(`Server readiness probe reported maintenance/unhealthy at ${baseUrl}/api/readiness (HTTP ${readyRes.status}).`);
  }
}

let activeChild;
let interrupted = false;
function interrupt(signal) {
  interrupted = true;
  activeChild?.kill(signal);
}
const onTerminate = () => interrupt('SIGTERM');
const onInterrupt = () => interrupt('SIGINT');
process.on('SIGTERM', onTerminate);
process.on('SIGINT', onInterrupt);

function run(command, args, shell = false) {
  if (interrupted) throw new Error('Installer build interrupted.');
  const env = { ...process.env };
  delete env.EA_AUTH_TOKEN;
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd: desktop, env, stdio: 'inherit', shell });
    activeChild = child;
    child.once('error', reject);
    child.once('close', (code) => {
      activeChild = undefined;
      if (code === 0 && !interrupted) resolve();
      else
        reject(new Error(`${path.basename(command)} exited with status ${code ?? 'interrupted'}.`));
    });
  });
}

const windows = process.platform === 'win32';
const npm = (args) => run(windows ? 'npm.cmd' : 'npm', args, windows);
let injected = false;
try {
  const hasBuildTools = await Promise.all(
    [builder, path.join(desktop, 'node_modules', 'esbuild', 'lib', 'main.js')].map((file) =>
      fs.access(file),
    ),
  ).then(
    () => true,
    () => false,
  );
  if (!hasBuildTools) await npm(['ci']);
  await npm(['run', 'icon:gen']);
  await npm(['run', 'build']);

  const preset = {
    daemonUrl: server.href.replace(/\/+$/, ''),
    authToken: token.trim(),
    ...(values['server-label'] ? { serverLabel: values['server-label'].trim() } : {}),
  };
  // Use an exclusive create so concurrent builds can't mix their endpoint presets.
  const config = await fs.open(configPath, 'wx', 0o600);
  injected = true;
  try {
    await config.writeFile(JSON.stringify(preset, null, 2) + '\n');
  } finally {
    await config.close();
  }

  const targets = values.platform === 'all' ? ['--mac', '--win'] : [`--${values.platform}`];
  if (values.platform !== 'win' && process.env.EA_MAC_SIGNING_IDENTITY) {
    targets.push(
      `-c.mac.identity=${process.env.EA_MAC_SIGNING_IDENTITY}`,
      '-c.mac.hardenedRuntime=true',
    );
  }
  await run(process.execPath, [builder, ...targets]);
  const { version } = JSON.parse(await fs.readFile(path.join(desktop, 'package.json'), 'utf8'));
  const release = path.join(desktop, 'release');
  const installers = [];
  if (values.platform !== 'win')
    installers.push(`EnterpriseAgent-${version}-arm64.dmg`, `EnterpriseAgent-${version}-x64.dmg`);
  if (values.platform !== 'mac') installers.push(`EnterpriseAgent-Setup-${version}-x64.exe`);
  for (const installer of installers) {
    const fullPath = path.join(release, installer);
    await fs.access(fullPath);
    console.log(fullPath);
  }
} catch (error) {
  console.error(
    error.code === 'EEXIST'
      ? 'A bundled server config already exists. Remove it after the other installer build finishes.'
      : error.message,
  );
  process.exitCode = 1;
} finally {
  if (injected) await fs.rm(configPath, { force: true });
  process.off('SIGTERM', onTerminate);
  process.off('SIGINT', onInterrupt);
}
