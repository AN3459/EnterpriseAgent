/** Shared Main IPC handler host context passed to all handler modules. */
import type { BrowserWindow } from 'electron';
import type { CoordinatorRuntime } from '../../coordinator/orchestration/index.js';
import type { LocalDaemonSupervisor } from '../local-exec-health/index.js';
import type { HostSettingsStore } from '../settings/index.js';

export interface MainHandlerHost {
  repoRoot: string;
  settings: HostSettingsStore;
  supervisor: LocalDaemonSupervisor;
  coordinator: CoordinatorRuntime;
  getWindow(): BrowserWindow | null;
  emitMainEvent(event: string, payload: unknown): void;
}
