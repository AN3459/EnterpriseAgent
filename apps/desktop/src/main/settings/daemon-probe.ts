import { performance } from 'node:perf_hooks';
import { isLoopbackDaemonUrl, normalizeDaemonUrl } from '../../shared/daemon-endpoint.js';
import type { DaemonEndpointProbe } from '../../shared/daemon-endpoint.js';

export async function probeDaemonEndpoint(
  daemonUrl: string,
  authToken = '',
): Promise<DaemonEndpointProbe> {
  const started = performance.now();
  const base = normalizeDaemonUrl(daemonUrl);
  const elapsed = () => Math.round(performance.now() - started);
  if (!base) return { reachable: false, latencyMs: 0, error: 'invalid_url' };

  try {
    const options: RequestInit = {
      redirect: 'error',
      signal: AbortSignal.timeout(3000),
      headers: authToken.trim() ? { Authorization: `Bearer ${authToken.trim()}` } : {},
    };
    const response = await fetch(`${base}/api/health`, options);
    if (response.status === 401 || response.status === 403) {
      await response.body?.cancel();
      return { reachable: true, latencyMs: elapsed(), authRequired: true, error: 'unauthorized' };
    }
    const health: unknown = await response.json().catch(() => null);
    if (
      !response.ok ||
      !health ||
      typeof health !== 'object' ||
      !('status' in health) ||
      health.status !== 'ok' ||
      !('version' in health) ||
      typeof health.version !== 'string'
    )
      return { reachable: false, latencyMs: elapsed(), error: 'invalid_response' };

    const authRequired = 'auth_required' in health && health.auth_required === true;
    if (authRequired) {
      // Health is deliberately public. Validate the token with an authenticated read.
      const authProbe = await fetch(`${base}/api/config`, options);
      await authProbe.body?.cancel();
      if (!authProbe.ok) {
        return {
          reachable: true,
          latencyMs: elapsed(),
          version: health.version,
          authRequired,
          error:
            authProbe.status === 401 || authProbe.status === 403
              ? 'unauthorized'
              : 'invalid_response',
        };
      }
    }
    return { reachable: true, latencyMs: elapsed(), version: health.version, authRequired };
  } catch {
    return { reachable: false, latencyMs: elapsed(), error: 'unreachable' };
  }
}

export function defaultWorkspaceForEndpoint(
  isPackaged: boolean,
  daemonUrl: string,
  repoRoot: string,
): string {
  return !isPackaged && isLoopbackDaemonUrl(daemonUrl) ? repoRoot : '';
}
