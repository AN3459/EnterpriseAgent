export interface PortEvent {
  data?: unknown;
}

export interface RawMessagePort {
  postMessage(message: unknown): void;
  close(): void;
  start(): void;
  addEventListener(type: 'message' | 'close', listener: (event: PortEvent) => void): void;
}

export interface BridgedMessagePort {
  postMessage(message: unknown): void;
  close(): void;
  start(): void;
  addEventListener(type: string, listener: (event: PortEvent) => void): void;
}

/** Exposes a contextBridge-safe closure around a raw DOM `MessagePort`. */
export function adaptMessagePort(port: RawMessagePort): BridgedMessagePort {
  return {
    postMessage: (message) => {
      port.postMessage(message);
    },
    close: () => {
      port.close();
    },
    start: () => {
      port.start();
    },
    addEventListener: (type, listener) => {
      if (type === 'message') {
        port.addEventListener('message', (event) => {
          listener({ data: event.data });
        });
        return;
      }
      port.addEventListener('close', () => {
        listener({});
      });
    },
  };
}
