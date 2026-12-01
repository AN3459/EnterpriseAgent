/** Persistent host settings store backed by atomic JSON storage under `app.getPath('userData')`. */
import path from 'node:path';
import type { SidebarSectionConfig } from '../../shared/ea-types.js';
import { readDurableJson, writeDurableJson } from '../durable-file/index.js';

export interface WindowBounds {
  width: number;
  height: number;
  x?: number;
  y?: number;
  isMaximized?: boolean;
}

export interface HostSettings {
  daemonUrl: string;
  authToken: string;
  activePrincipalId: string;
  theme: 'dark' | 'light';
  sidebarCollapsed: boolean;
  pinnedAgentIds: string[];
  sidebarSections: SidebarSectionConfig[];
  windowBounds: WindowBounds;
}

export function defaultHostSettings(defaultPort = 9800): HostSettings {
  return {
    daemonUrl: `http://127.0.0.1:${defaultPort}`,
    authToken: '',
    activePrincipalId: 'usr_alice',
    theme: 'dark',
    sidebarCollapsed: false,
    pinnedAgentIds: ['agt_personal_muse', 'agt_team_sec_fixer'],
    sidebarSections: [],
    windowBounds: {
      width: 1440,
      height: 900,
    },
  };
}

export class HostSettingsStore {
  readonly #filePath: string;
  #current: HostSettings;

  private constructor(filePath: string, initial: HostSettings) {
    this.#filePath = filePath;
    this.#current = initial;
  }

  static async load(userDataDir: string, defaultPort = 9800): Promise<HostSettingsStore> {
    const filePath = path.join(userDataDir, 'enterprise-agent-settings.json');
    const defaults = defaultHostSettings(defaultPort);
    const loaded = await readDurableJson<Partial<HostSettings>>(filePath, {});
    const merged: HostSettings = {
      ...defaults,
      ...loaded,
      windowBounds: {
        ...defaults.windowBounds,
        ...(loaded.windowBounds ?? {}),
      },
      pinnedAgentIds: Array.isArray(loaded.pinnedAgentIds)
        ? loaded.pinnedAgentIds
        : defaults.pinnedAgentIds,
      sidebarSections: Array.isArray(loaded.sidebarSections)
        ? loaded.sidebarSections
        : defaults.sidebarSections,
    };
    return new HostSettingsStore(filePath, merged);
  }

  get(): HostSettings {
    return this.#current;
  }

  async update(patch: Partial<HostSettings>): Promise<HostSettings> {
    this.#current = {
      ...this.#current,
      ...patch,
      windowBounds: patch.windowBounds
        ? { ...this.#current.windowBounds, ...patch.windowBounds }
        : this.#current.windowBounds,
    };
    await writeDurableJson(this.#filePath, this.#current);
    return this.#current;
  }
}
