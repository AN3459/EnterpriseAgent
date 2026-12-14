/** Deep-link and internal navigation route codec (`enterprise-agent://v1/...`). */

export type BotConfigurationTab =
  'overview' | 'tools' | 'skills' | 'memories' | 'automations' | 'secrets' | 'access' | 'channels' | 'checkpoints' | 'connectors';

export type AppRoute =
  | { kind: 'agent'; agentId: string; sessionId?: string; tab?: BotConfigurationTab }
  | { kind: 'settings' }
  | { kind: 'infra' };

const ALLOWED_TABS = new Set<BotConfigurationTab>([
  'overview',
  'tools',
  'skills',
  'memories',
  'automations',
  'secrets',
  'access',
  'channels',
  'checkpoints',
  'connectors',
]);

export function parseAppRoute(rawUrl: string): AppRoute | null {
  try {
    const u = new URL(rawUrl);
    if (u.protocol !== 'enterprise-agent:' && u.protocol !== 'grokbot:') return null;
    const parts = u.pathname.replace(/^\/+/, '').split('/').filter(Boolean);
    if (parts[0] === 'settings') return { kind: 'settings' };
    if (parts[0] === 'infra') return { kind: 'infra' };
    if (parts[0] === 'agent' && parts[1]) {
      const tabParam = u.searchParams.get('tab') as BotConfigurationTab | null;
      const sessionParam = u.searchParams.get('sessionId') ?? undefined;
      return {
        kind: 'agent',
        agentId: decodeURIComponent(parts[1]),
        ...(sessionParam ? { sessionId: sessionParam } : {}),
        ...(tabParam && ALLOWED_TABS.has(tabParam) ? { tab: tabParam } : {}),
      };
    }
    return null;
  } catch {
    return null;
  }
}

export function formatAppRoute(route: AppRoute): string {
  switch (route.kind) {
    case 'settings':
      return 'enterprise-agent://v1/settings';
    case 'infra':
      return 'enterprise-agent://v1/infra';
    case 'agent': {
      const params = new URLSearchParams();
      if (route.sessionId) params.set('sessionId', route.sessionId);
      if (route.tab) params.set('tab', route.tab);
      const q = params.toString();
      return `enterprise-agent://v1/agent/${encodeURIComponent(route.agentId)}${q ? `?${q}` : ''}`;
    }
  }
}
