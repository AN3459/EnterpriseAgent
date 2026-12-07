/** Base URLs are shared by settings, routing and the login form. */
export function normalizeDaemonUrl(raw: string): string | null {
  try {
    const url = new URL(raw.trim());
    if (
      (url.protocol !== 'http:' && url.protocol !== 'https:') ||
      url.username ||
      url.password ||
      url.search ||
      url.hash
    )
      return null;
    return url.href.replace(/\/+$/, '');
  } catch {
    return null;
  }
}

export function isLoopbackDaemonUrl(raw: string): boolean {
  const url = normalizeDaemonUrl(raw);
  if (!url) return false;
  return ['127.0.0.1', 'localhost', '[::1]'].includes(new URL(url).hostname);
}

export interface DaemonEndpointSettings {
  daemonUrl: string;
  authToken: string;
  serverLabel?: string;
  allowDemoAccounts?: boolean;
}

export interface DaemonEndpointProbe {
  reachable: boolean;
  latencyMs: number;
  version?: string;
  authRequired?: boolean;
  error?: 'invalid_url' | 'unreachable' | 'invalid_response' | 'unauthorized';
}
