import test from 'node:test';
import assert from 'node:assert/strict';
import { createRpcClient, EdgeCallFailure } from '../src/shared/ipc/client.js';
import { declareRpcEdge, rpcMethod } from '../src/shared/ipc/declaration.js';
import { rpcNonBlankString, rpcObject, rpcString } from '../src/shared/ipc/schema.js';
import { RPC_FAILURE, probeRpcMethod, serveEdge } from '../src/shared/ipc/server.js';
import { appSenderFacts } from '../src/main/ipc/sender-trust.js';
import type { FrameBoundary, ContentsBoundary } from '../src/main/ipc/sender-trust.js';

function createMemoryIpcBus() {
  const invokeHandlers = new Map<string, (sender: unknown, args: unknown) => Promise<unknown>>();
  const eventListeners = new Map<string, Set<(payload: unknown) => void>>();

  return {
    transportServer: {
      handle(channel: string, listener: (sender: unknown, args: unknown) => Promise<unknown>) {
        invokeHandlers.set(
          channel,
          listener as (sender: unknown, args: unknown) => Promise<unknown>,
        );
      },
      removeHandler(channel: string) {
        invokeHandlers.delete(channel);
      },
      broadcast(channel: string, payload: unknown) {
        for (const fn of eventListeners.get(channel) ?? []) {
          fn(payload);
        }
      },
    },
    invokeAs(sender: unknown) {
      return {
        async invoke(channel: string, arg: unknown) {
          const handler = invokeHandlers.get(channel);
          if (!handler) throw new Error(`No handler for ${channel}`);
          return handler(sender, arg);
        },
        on(channel: string, listener: (...args: unknown[]) => void) {
          let set = eventListeners.get(channel);
          if (!set) {
            set = new Set();
            eventListeners.set(channel, set);
          }
          set.add(listener as (payload: unknown) => void);
          return () => {
            set?.delete(listener as (payload: unknown) => void);
          };
        },
      };
    },
  };
}

test('serveEdge & createRpcClient validate schemas, enforce trust, and emit events', async () => {
  const methods = {
    greet: rpcMethod<{ greeting: string }>().args({ name: rpcNonBlankString() }),
    ping: rpcMethod<{ ok: boolean }>().noArgs,
  };
  const edge = declareRpcEdge('test-main', {
    methods,
    hasEvents: true,
  });

  const bus = createMemoryIpcBus();
  const trustedSender = { id: 'trusted' };
  const untrustedSender = { id: 'untrusted' };

  const server = serveEdge(edge, {
    transport: bus.transportServer as never,
    trust: {
      appWindow: {
        kind: 'require',
        test: (sender) => sender === trustedSender,
        denial: 'Untrusted sender',
      },
    },
    handlers: {
      greet: {
        trust: 'appWindow',
        run: (args) => {
          const { name } = args as { name: string };
          return { greeting: `Hello, ${name}` };
        },
      },
      ping: {
        trust: 'appWindow',
        run: () => ({ ok: true }),
      },
    },
  });

  const client = createRpcClient(edge, bus.invokeAs(trustedSender));
  assert.deepEqual(await client.ping(), { ok: true });
  assert.deepEqual(await client.greet({ name: 'Alice' }), { greeting: 'Hello, Alice' });

  await assert.rejects(
    () => client.greet({ name: '   ' }),
    (err: unknown) => err instanceof EdgeCallFailure && err.code === RPC_FAILURE.invalidArguments,
  );

  const untrustedClient = createRpcClient(edge, bus.invokeAs(untrustedSender));
  await assert.rejects(
    () => untrustedClient.ping(),
    (err: unknown) => err instanceof EdgeCallFailure && err.code === RPC_FAILURE.untrustedSender,
  );

  const received: unknown[] = [];
  const unsub = client.subscribe?.({
    updated: (payload) => received.push(payload),
  });
  server.emit('updated', { count: 42 });
  assert.deepEqual(received, [{ count: 42 }]);
  unsub?.();
  server.emit('updated', { count: 99 });
  assert.equal(received.length, 1);

  assert.equal(probeRpcMethod('test-main', new Set(['ping']), 'missing').ok, false);

  const objSchema = rpcObject({ a: rpcString() });
  const bad = objSchema['~standard'].validate({ a: 123 });
  assert.ok('issues' in bad && bad.issues.length > 0);

  server.dispose();
});

test('appSenderFacts admits only matching live top-frame WebContents', () => {
  const mainFrame: FrameBoundary = {
    isDestroyed: () => false,
    url: 'file:///app/renderer/index.html',
    processId: 10,
    frameToken: 'frame-1',
  };
  const subframe: FrameBoundary = {
    isDestroyed: () => false,
    url: 'file:///app/renderer/index.html',
    processId: 10,
    frameToken: 'frame-2',
  };
  const trustedContents: ContentsBoundary = {
    mainFrame,
    isDestroyed: () => false,
  };

  assert.equal(
    appSenderFacts({
      trustedContents,
      sender: trustedContents,
      senderFrame: mainFrame,
    }).isAppWindowTopFrame,
    true,
  );

  assert.equal(
    appSenderFacts({
      trustedContents,
      sender: trustedContents,
      senderFrame: subframe,
    }).isAppWindowTopFrame,
    false,
  );

  assert.equal(
    appSenderFacts({
      trustedContents,
      sender: { other: true },
      senderFrame: mainFrame,
    }).isAppWindowTopFrame,
    false,
  );
});
