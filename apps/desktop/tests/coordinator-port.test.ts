import test from 'node:test';
import assert from 'node:assert/strict';
import { createDataEndpoint } from '../src/coordinator/data-endpoint/index.js';
import type { BridgedMessagePort, PortEvent } from '../src/preload/port-adapter.js';
import { createPortSession } from '../src/renderer/source-transport/index.js';

function createPairedPorts() {
  const serverListeners: Array<(frame: unknown) => void> = [];
  const clientMsgListeners: Array<(ev: PortEvent) => void> = [];
  const clientCloseListeners: Array<() => void> = [];
  let closed = false;

  const clientPort: BridgedMessagePort = {
    postMessage(msg) {
      if (closed) return;
      queueMicrotask(() => {
        for (const fn of serverListeners) fn(msg);
      });
    },
    start() {},
    close() {
      if (closed) return;
      closed = true;
      for (const fn of clientCloseListeners) fn();
    },
    addEventListener(type, listener) {
      if (type === 'message') clientMsgListeners.push(listener);
      else if (type === 'close') clientCloseListeners.push(() => listener({}));
    },
  };

  const serverPort = {
    post(frame: unknown) {
      if (closed) return;
      queueMicrotask(() => {
        for (const fn of clientMsgListeners) fn({ data: frame });
      });
    },
    close() {
      if (closed) return;
      closed = true;
      for (const fn of clientCloseListeners) fn();
    },
    onClientMessage(fn: (frame: unknown) => void) {
      serverListeners.push(fn);
    },
  };

  return { clientPort, serverPort };
}

test('WireFrame v3 handshake, RPC calls, AbortSignal cancellation, and server events', async () => {
  const { clientPort, serverPort } = createPairedPorts();
  let abortedObserved = false;

  const endpoint = createDataEndpoint(serverPort, {
    dispatchRequest: async (method, args, signal) => {
      if (method === 'echo') {
        return { status: 'ok', value: { echoed: args } };
      }
      if (method === 'waitAbort') {
        await new Promise<void>((resolve) => {
          signal.addEventListener('abort', () => {
            abortedObserved = true;
            resolve();
          });
        });
        return {
          status: 'failed',
          failure: { code: 'coordinator/aborted', message: 'aborted by signal' },
        };
      }
      return {
        status: 'failed',
        failure: { code: 'coordinator/unknown-method', message: method },
      };
    },
  });
  serverPort.onClientMessage((frame) => endpoint.handleMessage(frame));

  const session = createPortSession(clientPort);
  await session.ready();
  assert.equal(endpoint.isServing(), true);

  const states: string[] = [];
  const transcripts: unknown[] = [];
  const unsub = session.subscribe({
    'coordinator-transport-state': ({ state }) => states.push(state),
    'transcript-event': (payload) => transcripts.push(payload),
  });

  const echoed = await session.call<{ echoed: { hello: string } }>('echo', { hello: 'world' });
  assert.deepEqual(echoed, { echoed: { hello: 'world' } });

  endpoint.postEvent('coordinator-transport-state', { state: 'connected' });
  endpoint.postEvent('transcript-event', { sessionId: 'ses_1', event: { seq: 1 } });
  await new Promise((r) => setTimeout(r, 10));
  assert.deepEqual(states, ['connected']);
  assert.equal(transcripts.length, 1);

  const ac = new AbortController();
  const pending = session.call('waitAbort', {}, { signal: ac.signal });
  setTimeout(() => ac.abort(), 5);
  await assert.rejects(() => pending, /cancelled/i);
  await new Promise((r) => setTimeout(r, 15));
  assert.equal(abortedObserved, true);

  unsub();
  session.dispose();
});
