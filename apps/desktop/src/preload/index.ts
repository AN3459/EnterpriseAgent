/**
 * Context-isolated Electron preload script.
 * Bridges the typed `main` RPC edge (`dune-rpc:main:*`) and the `MessageChannelMain`
 * Coordinator port lease into `window.grokDesktop` without exposing raw Node or Electron primitives.
 */
import { contextBridge, ipcRenderer, webUtils } from 'electron';
import { createRpcClient } from '../shared/ipc/client.js';
import { mainEdgeDeclaration } from '../shared/desktop-contracts/edges.js';
import type { MainRpcClient } from '../shared/desktop-contracts/edges.js';
import { adaptMessagePort } from './port-adapter.js';
import type { BridgedMessagePort, RawMessagePort } from './port-adapter.js';
import { createCoordinatorPortLease } from './port-lease.js';
import type { PortConsumer, PortLease } from './port-lease.js';

export interface GrokDesktopGlobal {
  readonly mainRpc: MainRpcClient;
  readonly coordinatorBridge: {
    claim(consumer: PortConsumer<BridgedMessagePort>): PortLease | null;
  };
  readonly isSmokeTest: boolean;
  getPathForFile(file: File): string;
  notifySmokeReady(payload: { ok: boolean; error?: string }): void;
}

const mainRpc = createRpcClient(mainEdgeDeclaration, {
  invoke: (channel, argument) => ipcRenderer.invoke(channel, argument),
  on: (channel, listener) => {
    const wrapped = (_event: Electron.IpcRendererEvent, payload: unknown) => {
      listener(payload);
    };
    ipcRenderer.on(channel, wrapped);
    return () => {
      ipcRenderer.removeListener(channel, wrapped);
    };
  },
});

const lease = createCoordinatorPortLease<BridgedMessagePort>({
  invokeRequest: () => ipcRenderer.send('dune:request-coordinator-port'),
});

ipcRenderer.on('dune:coordinator-port', (event) => {
  const [rawPort] = event.ports;
  if (rawPort) {
    lease.deliver(adaptMessagePort(rawPort as unknown as RawMessagePort));
  }
});

const api: GrokDesktopGlobal = {
  mainRpc,
  coordinatorBridge: lease.bridge,
  isSmokeTest: process.argv.includes('--ea-smoke-test') || process.argv.includes('--smoke-test'),
  getPathForFile: (file: File) => {
    try {
      return typeof webUtils?.getPathForFile === 'function' ? webUtils.getPathForFile(file) : '';
    } catch {
      return '';
    }
  },
  notifySmokeReady: (payload) => ipcRenderer.send('ea:smoke-ready', payload),
};

contextBridge.exposeInMainWorld('grokDesktop', api);
