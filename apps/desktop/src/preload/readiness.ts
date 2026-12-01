export type ReadyListener = (value?: unknown) => void;

export interface PreloadTransport {
  invoke(channel: string, argument: unknown): Promise<unknown>;
  on(channel: string, listener: (...args: unknown[]) => void): () => void;
}

/** Ensures `invoke` calls wait for the main edge readiness signal while subscriptions attach eagerly. */
export function createReadinessGate(
  state: string,
  subscribeOnce: (ready: ReadyListener) => void,
): Promise<unknown> {
  return state === 'served'
    ? Promise.resolve()
    : new Promise((resolve) => {
        subscribeOnce(resolve);
      });
}

export function gateTransportInvocations(
  ready: Promise<unknown>,
  transport: PreloadTransport,
): PreloadTransport {
  return {
    invoke: (channel, argument) => ready.then(() => transport.invoke(channel, argument)),
    on: (channel, listener) => transport.on(channel, listener),
  };
}
