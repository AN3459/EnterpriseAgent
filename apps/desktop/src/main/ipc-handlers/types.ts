/** Shared Main IPC handler host context passed to all handler modules. */
import type { BrowserWindow } from 'electron';
import type { CoordinatorRuntime } from '../../coordinator/orchestration/index.js';
import type { SystemRole } from '../../shared/ea-types.js';
import type { LocalDaemonSupervisor } from '../local-exec-health/index.js';
import type { HostSettingsStore } from '../settings/index.js';
import type { Locale } from '../../shared/i18n/index.js';

export interface MainHandlerHost {
  repoRoot: string;
  settings: HostSettingsStore;
  supervisor: LocalDaemonSupervisor;
  coordinator: CoordinatorRuntime;
  getWindow(): BrowserWindow | null;
  emitMainEvent(event: string, payload: unknown): void;
  getSessionToken(): string;
  setSessionToken(token: string, persist: boolean, principalId?: string): Promise<void>;
  getCachedRole(): SystemRole | null;
  setCachedRole(role: SystemRole | null): void;
  /** Re-localizes native surfaces (application menu) after a language change. */
  onLocaleChanged?(locale: Locale): void;
}
