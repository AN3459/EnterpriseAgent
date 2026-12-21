/** Persistent host settings store backed by atomic JSON storage under `app.getPath('userData')`. */
import path from 'node:path';
import { normalizeDaemonUrl } from '../../shared/daemon-endpoint.js';
import type { DaemonEndpointSettings } from '../../shared/daemon-endpoint.js';
import type { SidebarSectionConfig } from '../../shared/ea-types.js';
import { FALLBACK_LOCALE, isLocale, resolveLocaleFromLanguages } from '../../shared/i18n/index.js';
import type { Locale } from '../../shared/i18n/index.js';
import { readDurableJson, writeDurableJson } from '../durable-file/index.js';

export interface WindowBounds {
  width: number;
  height: number;
  x?: number;
  y?: number;
  isMaximized?: boolean;
}

export const FIXED_DAEMON_PORT = 9800;
export const FIXED_DAEMON_URL = `http://127.0.0.1:${FIXED_DAEMON_PORT}`;

export interface HostSettings {
  daemonUrl: string;
  authToken: string;
  serverLabel?: string;
  authSessionToken: string;
  activePrincipalId: string;
  theme: 'dark' | 'light';
  locale: Locale;
  sidebarCollapsed: boolean;
  pinnedAgentIds: string[];
  sidebarSections: SidebarSectionConfig[];
  windowBounds: WindowBounds;
  minimizeToTray: boolean;
  desktopNotifications: boolean;
  notificationSound: boolean;
  doNotDisturb: boolean;
}

export function defaultHostSettings(
  defaultPort = FIXED_DAEMON_PORT,
  locale: Locale = FALLBACK_LOCALE,
): HostSettings {
  return {
    daemonUrl: `http://127.0.0.1:${defaultPort}`,
    authToken: '',
    authSessionToken: '',
    activePrincipalId: 'usr_alice',
    theme: 'dark',
    locale,
    sidebarCollapsed: false,
    pinnedAgentIds: ['agt_personal_muse', 'agt_team_req_analyst', 'agt_team_dev_engineer'],
    sidebarSections: [],
    windowBounds: {
      width: 1440,
      height: 900,
    },
    minimizeToTray: true,
    desktopNotifications: true,
    notificationSound: true,
    doNotDisturb: false,
  };
}

export class HostSettingsStore {
  readonly #filePath: string;
  #current: HostSettings;
  #writeQueue = Promise.resolve();

  private constructor(filePath: string, initial: HostSettings) {
    this.#filePath = filePath;
    this.#current = initial;
  }

  static async load(
    userDataDir: string,
    defaultPort = FIXED_DAEMON_PORT,
    options?: {
      forceUrl?: string;
      bundledConfigPath?: string;
      systemLanguages?: readonly string[];
    },
  ): Promise<HostSettingsStore> {
    const filePath = path.join(userDataDir, 'enterprise-agent-settings.json');
    const defaults = defaultHostSettings(
      defaultPort,
      resolveLocaleFromLanguages(options?.systemLanguages),
    );
    const loaded = (await readDurableJson<Partial<HostSettings>>(filePath, {})) ?? {};
    const bundled = options?.bundledConfigPath
      ? ((await readDurableJson<Partial<DaemonEndpointSettings>>(options.bundledConfigPath, {})) ??
        {})
      : {};
    const savedUrl = typeof loaded.daemonUrl === 'string' ? loaded.daemonUrl.trim() : '';
    const bundledUrl =
      typeof bundled.daemonUrl === 'string' ? normalizeDaemonUrl(bundled.daemonUrl) : null;
    const overrideUrl = options?.forceUrl ?? process.env.EA_DAEMON_URL?.trim();
    const preferredUrl = savedUrl || bundledUrl || defaults.daemonUrl;
    const daemonUrl = overrideUrl || preferredUrl;
    const sameServer = normalizeDaemonUrl(daemonUrl) === normalizeDaemonUrl(preferredUrl);
    const preferences = savedUrl ? loaded : bundledUrl ? bundled : defaults;
    const overrideToken = overrideUrl && process.env.EA_AUTH_TOKEN;
    const authToken = options?.forceUrl
      ? ''
      : overrideToken ||
        (sameServer && typeof preferences.authToken === 'string' ? preferences.authToken : '');
    const merged: HostSettings = {
      ...defaults,
      ...loaded,
      daemonUrl,
      authToken,
      serverLabel:
        sameServer && typeof preferences.serverLabel === 'string'
          ? preferences.serverLabel
          : undefined,
      locale: isLocale(loaded.locale) ? loaded.locale : defaults.locale,
      authSessionToken:
        sameServer && !options?.forceUrl && typeof loaded.authSessionToken === 'string'
          ? loaded.authSessionToken
          : '',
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
    const snapshot = this.#current;
    const write = this.#writeQueue.then(() => writeDurableJson(this.#filePath, snapshot));
    this.#writeQueue = write.catch(() => {});
    await write;
    return snapshot;
  }
}
