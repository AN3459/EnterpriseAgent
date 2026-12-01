/** Serves the `main` RPC edge using Electron `ipcMain` with top-frame trust verification. */
import type { IpcMain, WebContents } from 'electron';
import { serveEdge } from '../../shared/ipc/server.js';
import type { RpcEnvelope, RpcServer, ServedHandler } from '../../shared/ipc/server.js';
import type { RpcEdge } from '../../shared/ipc/declaration.js';
import { appSenderFacts, appWindowTrustPolicy } from './sender-trust.js';
import type { AppSenderFacts, ContentsBoundary, SenderEvent } from './sender-trust.js';

export interface MainEdgeHost {
  ipcMain: IpcMain;
  getTrustedContents(): WebContents | null | undefined;
  broadcast(channel: string, payload: unknown): void;
}

export function serveMainEdge(
  declaration: RpcEdge,
  host: MainEdgeHost,
  handlers: Record<string, ServedHandler<AppSenderFacts>>,
): RpcServer {
  return serveEdge<AppSenderFacts>(declaration, {
    handlers,
    trust: appWindowTrustPolicy(),
    transport: {
      handle(channel, listener) {
        host.ipcMain.handle(channel, (event, argument): Promise<RpcEnvelope> => {
          const facts = appSenderFacts({
            trustedContents: host.getTrustedContents() as unknown as ContentsBoundary | null,
            sender: event.sender,
            senderFrame: event.senderFrame as SenderEvent['senderFrame'],
          });
          return listener(facts, argument);
        });
      },
      removeHandler(channel) {
        host.ipcMain.removeHandler(channel);
      },
      broadcast(channel, payload) {
        host.broadcast(channel, payload);
      },
    },
  });
}
