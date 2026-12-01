/**
 * Main-process Coordinator `MessageChannelMain` owner modeled on `src/main/coordinator-data/owner.ts`.
 * Issues `port2` only to the verified top-frame BrowserWindow contents and binds `port1` to CoordinatorRuntime.
 */
import { MessageChannelMain } from 'electron';
import type { IpcMain, MessagePortMain, WebContents } from 'electron';
import type { CoordinatorRuntime } from '../../coordinator/orchestration/index.js';
import { parseWireFrame } from '../../shared/coordinator-wire/frames.js';
import { appSenderFacts } from '../ipc/sender-trust.js';
import type { ContentsBoundary, SenderEvent } from '../ipc/sender-trust.js';

export class CoordinatorDataOwner {
  readonly #runtime: CoordinatorRuntime;
  #activePort: MessagePortMain | null = null;

  constructor(runtime: CoordinatorRuntime) {
    this.#runtime = runtime;
  }

  register(ipcMain: IpcMain, getTrustedContents: () => WebContents | null | undefined): void {
    ipcMain.on('dune:request-coordinator-port', (event) => {
      const contents = getTrustedContents();
      const facts = appSenderFacts({
        trustedContents: contents as unknown as ContentsBoundary | null,
        sender: event.sender,
        senderFrame: event.senderFrame as SenderEvent['senderFrame'],
      });
      if (!facts.isAppWindowTopFrame || !contents || contents.isDestroyed()) {
        return;
      }

      this.revoke();

      const { port1, port2 } = new MessageChannelMain();
      const endpoint = this.#runtime.attachPort({
        post: (frame) => {
          port1.postMessage(frame);
        },
        close: () => {
          try {
            port1.close();
          } catch {
            // Ignore closed port errors
          }
        },
      });

      this.#activePort = port1;

      port1.on('message', (msgEvent) => {
        const parsed = parseWireFrame(msgEvent.data);
        if (parsed.accepted) {
          endpoint.handleMessage(parsed.frame);
        } else {
          endpoint.handleMessage(msgEvent.data);
        }
      });
      port1.on('close', () => {
        endpoint.handlePortClosed();
      });
      port1.start();

      contents.postMessage('dune:coordinator-port', null, [port2]);
    });
  }

  revoke(): void {
    try {
      this.#activePort?.close();
    } catch {
      // Ignore
    }
    this.#activePort = null;
  }

  dispose(): void {
    this.revoke();
    this.#runtime.dispose();
  }
}
