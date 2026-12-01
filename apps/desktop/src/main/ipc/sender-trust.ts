/**
 * Main-process sender trust & navigation confinement modeled on `src/main/ipc/sender-trust.ts`.
 */
import { fileURLToPath } from 'node:url';

export interface FrameBoundary {
  isDestroyed(): boolean;
  url: string;
  processId: number;
  frameToken: string;
}

export interface ContentsBoundary {
  mainFrame: FrameBoundary | null;
  isDestroyed(): boolean;
}

export interface SenderEvent {
  sender: unknown;
  senderFrame: FrameBoundary | null | undefined;
}

export type DocumentLocation = { file: string } | { url: string };

export interface AppSenderFacts {
  isAppWindowTopFrame: boolean;
  senderDocumentKey?: string;
}

export function localFilePath(url: URL): string | null {
  if (url.protocol !== 'file:' || url.host !== '') return null;
  try {
    return fileURLToPath(url);
  } catch {
    return null;
  }
}

export function matchesDocument(url: string, expected: DocumentLocation): boolean {
  try {
    const parsed = new URL(url);
    if ('file' in expected) return localFilePath(parsed) === expected.file;
    const destination = new URL(expected.url);
    return parsed.origin === destination.origin && parsed.pathname === destination.pathname;
  } catch {
    return false;
  }
}

export interface NavigationBoundary {
  setWindowOpenHandler(handler: () => { action: 'deny' }): void;
  on(
    name: 'will-navigate',
    handler: (event: { preventDefault(): void }, url: string) => void,
  ): void;
  on(
    name: 'will-frame-navigate',
    handler: (event: { isMainFrame: boolean; url: string; preventDefault(): void }) => void,
  ): void;
}

export function restrictWindowNavigation(
  contents: NavigationBoundary,
  expected: DocumentLocation,
): void {
  contents.setWindowOpenHandler(() => ({ action: 'deny' }));
  contents.on('will-navigate', (event, url) => {
    if (!matchesDocument(url, expected)) event.preventDefault();
  });
  contents.on('will-frame-navigate', (event) => {
    if (!event.isMainFrame || !matchesDocument(event.url, expected)) event.preventDefault();
  });
}

export function appSenderFacts(
  input: SenderEvent & { trustedContents: ContentsBoundary | null | undefined },
): AppSenderFacts {
  const { trustedContents, sender, senderFrame } = input;
  const trusted =
    trustedContents != null &&
    !trustedContents.isDestroyed() &&
    sender === trustedContents &&
    senderFrame != null &&
    !senderFrame.isDestroyed() &&
    senderFrame === trustedContents.mainFrame;

  return trusted && senderFrame
    ? {
        isAppWindowTopFrame: true,
        senderDocumentKey: `${senderFrame.processId}:${senderFrame.frameToken}`,
      }
    : { isAppWindowTopFrame: false };
}

export function appWindowTrustPolicy() {
  return {
    appWindow: {
      kind: 'require' as const,
      test: (facts: AppSenderFacts) => facts.isAppWindowTopFrame,
      denial: "The main edge is only accessible from the EnterpriseAgent app window's top frame.",
    },
  };
}
