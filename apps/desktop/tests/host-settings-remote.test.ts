import assert from 'node:assert/strict';
import { mkdtemp, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { createAccountHandlers } from '../src/main/ipc-handlers/account.js';
import type { MainHandlerHost } from '../src/main/ipc-handlers/types.js';
import { LocalDaemonSupervisor } from '../src/main/local-exec-health/index.js';
import {
  defaultWorkspaceForEndpoint,
  probeDaemonEndpoint,
} from '../src/main/settings/daemon-probe.js';
import { HostSettingsStore } from '../src/main/settings/index.js';

test('first launch uses the installer preset and a pre-login change survives restarts', async (t) => {
  const root = await mkdtemp(path.join(tmpdir(), 'ea-remote-settings-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const oldUrl = process.env.EA_DAEMON_URL;
  const oldToken = process.env.EA_AUTH_TOKEN;
  delete process.env.EA_DAEMON_URL;
  delete process.env.EA_AUTH_TOKEN;
  t.after(() => {
    if (oldUrl === undefined) delete process.env.EA_DAEMON_URL;
    else process.env.EA_DAEMON_URL = oldUrl;
    if (oldToken === undefined) delete process.env.EA_AUTH_TOKEN;
    else process.env.EA_AUTH_TOKEN = oldToken;
  });
  const bundledConfigPath = path.join(root, 'bundled-server-config.json');
  await writeFile(
    bundledConfigPath,
    JSON.stringify({
      daemonUrl: 'http://mac-mini.local:9800',
      authToken: 'bundled-token',
      serverLabel: 'Team workspace',
    }),
  );
  const store = await HostSettingsStore.load(root, 9800, { bundledConfigPath });
  assert.equal(store.get().daemonUrl, 'http://mac-mini.local:9800');
  assert.equal(store.get().authToken, 'bundled-token');
  assert.equal(store.get().serverLabel, 'Team workspace');

  let sessionToken = 'saved-employee-session';
  let streamResets = 0;
  const host = {
    settings: store,
    isPackaged: true,
    coordinator: {
      http: { put: () => assert.fail('No admin write before sign-in') },
      resetSessionStreams: () => {
        streamResets++;
      },
      notifyEndpointChanged: () => {},
    },
    supervisor: { setEndpoint() {}, async ensureStarted() {} },
    getCachedRole: () => null,
    setCachedRole: () => {},
    setSessionToken: async (token: string) => {
      sessionToken = token;
    },
  } as unknown as MainHandlerHost;
  const account = createAccountHandlers(host);
  const switched = await account.setEndpointSettings({
    daemonUrl: 'http://192.168.1.88:9800/',
    authToken: 'employee-gateway-token',
  });
  assert.equal(switched.serverChanged, true);
  assert.equal(switched.allowDemoAccounts, false);
  assert.equal(sessionToken, '');
  assert.equal(streamResets, 1);
  await assert.rejects(() => account.updateDaemonConfig({} as never));

  const restarted = await HostSettingsStore.load(root, 9800, { bundledConfigPath });
  assert.equal(restarted.get().daemonUrl, 'http://192.168.1.88:9800');
  assert.equal(restarted.get().authToken, 'employee-gateway-token');
  assert.equal(restarted.get().serverLabel, undefined);

  process.env.EA_DAEMON_URL = 'https://override.example.test';
  await restarted.update({ authSessionToken: 'remote-session' });
  const overridden = await HostSettingsStore.load(root, 9800, { bundledConfigPath });
  assert.equal(overridden.get().daemonUrl, 'https://override.example.test');
  assert.equal(overridden.get().authSessionToken, '');
  assert.equal(overridden.get().authToken, '');
  process.env.EA_AUTH_TOKEN = 'override-token';
  assert.equal(
    (await HostSettingsStore.load(root, 9800, { bundledConfigPath })).get().authToken,
    'override-token',
  );
  const forced = await HostSettingsStore.load(root, 9800, {
    bundledConfigPath,
    forceUrl: 'http://127.0.0.1:19800',
  });
  assert.equal(forced.get().daemonUrl, 'http://127.0.0.1:19800');
  assert.equal(forced.get().authToken, '');
});

test('installed and remote clients use the server workspace', () => {
  assert.equal(defaultWorkspaceForEndpoint(false, 'http://192.168.1.88:9800', '/local/repo'), '');
  assert.equal(defaultWorkspaceForEndpoint(true, 'http://127.0.0.1:9800', '/app.asar'), '');
  assert.equal(
    defaultWorkspaceForEndpoint(false, 'http://[::1]:9800', '/local/repo'),
    '/local/repo',
  );
});

test('endpoint probing verifies the protocol and the gateway token independently', async (t) => {
  const server = createServer((req, res) => {
    if (req.url === '/api/health') {
      res.setHeader('Content-Type', 'application/json');
      res.end(
        JSON.stringify({
          status: 'ok',
          version: '0.1.0',
          auth_required: true,
          shell_sandbox: 'windows-mxc-processcontainer',
        }),
      );
    } else if (req.url === '/api/config') {
      res.statusCode = req.headers.authorization === 'Bearer expected-token' ? 200 : 401;
      res.end('{}');
    } else {
      res.end('Not a daemon health endpoint');
    }
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  t.after(() => new Promise<void>((resolve) => server.close(() => resolve())));
  const address = server.address();
  assert(address && typeof address !== 'string');
  const url = `http://127.0.0.1:${address.port}`;
  const wrong = await probeDaemonEndpoint(url, 'wrong-token');
  assert.equal(wrong.reachable, true);
  assert.equal(wrong.authRequired, true);
  assert.equal(wrong.error, 'unauthorized');
  const valid = await probeDaemonEndpoint(url, 'expected-token');
  assert.equal(valid.reachable, true);
  assert.equal(valid.version, '0.1.0');
  assert.equal(valid.error, undefined);
  assert.equal((await probeDaemonEndpoint(`${url}/anything`)).error, 'invalid_response');
  assert.equal((await probeDaemonEndpoint('file:///private')).error, 'invalid_url');
});

test('remote supervision does not try to launch an available binary', async () => {
  const supervisor = new LocalDaemonSupervisor({
    repoRoot: '/fake/repo',
    daemonUrl: 'https://remote.example.test',
  });
  supervisor.checkHealth = async () => null;
  supervisor.findBinary = () => '/available/ea-daemon';
  const status = await supervisor.ensureStarted();
  assert.equal(status.reachable, false);
  assert.equal(status.managedByApp, false);
  assert.deepEqual(supervisor.getLogs(), []);
});

test('login negotiates with the new employee token and only falls back on a legacy 404', async () => {
  let saved = '';
  let response = 426;
  const account = createAccountHandlers({
    settings: { get: () => ({ locale: 'en-US' }) },
    coordinator: {
      http: {
        post: async () => ({ session_token: 'new-token', principal: { id: 'employee' } }),
        request: async (url: string, init: { headers: Record<string, string> }) => {
          assert.equal(url, '/api/capabilities');
          assert.equal(init.headers['X-EA-Session-Token'], 'new-token');
          assert.equal(init.headers['X-EA-Protocol-Version'], '2');
          throw Object.assign(new Error('negotiation failed'), { httpStatus: response });
        },
      },
      resetSessionStreams() {},
      notifyEndpointChanged() {},
    },
    setSessionToken: async (token: string) => { saved = token; },
    setCachedRole() {},
    emitMainEvent() {},
  } as unknown as MainHandlerHost);
  const login = () => account.loginWithEmployeeId({ employee_id: 'employee', password: 'test' });
  await assert.rejects(login(), /Update the desktop app/);
  response = 403;
  await assert.rejects(login(), /negotiation failed/);
  assert.equal(saved, '');
  response = 404;
  assert.equal((await login()).server, undefined);
  assert.equal(saved, 'new-token');
});
