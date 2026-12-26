/** Typed HTTP gateway client communicating with `ea-daemon` REST endpoints. */

export class GatewayHttpError extends Error {
  readonly httpStatus: number;
  constructor(status: number, message: string) {
    super(`HTTP ${status}: ${message}`);
    this.name = 'GatewayHttpError';
    this.httpStatus = status;
  }
}

export interface GatewayConnectionContext {
  getBaseUrl(): string;
  getAuthToken(): string;
  getPrincipalId(): string;
  getSessionToken?(): string;
}

export class GatewayHttpClient {
  readonly #ctx: GatewayConnectionContext;

  constructor(ctx: GatewayConnectionContext) {
    this.#ctx = ctx;
  }

  async request<T>(path: string, init: RequestInit = {}, signal?: AbortSignal): Promise<T> {
    return (await this.requestWithHeaders<T>(path, init, signal)).body;
  }

  async requestWithHeaders<T>(path: string, init: RequestInit, signal?: AbortSignal) {
    const base = this.#ctx.getBaseUrl().replace(/\/+$/, '');
    const sessionToken = this.#ctx.getSessionToken?.().trim() ?? '';
    const headers: Record<string, string> = {
      'Content-Type': 'application/json',
      'X-EA-Principal': this.#ctx.getPrincipalId() || 'usr_alice',
      ...(sessionToken ? { 'X-EA-Session-Token': sessionToken } : {}),
      ...(typeof init.headers === 'object' && init.headers !== null
        ? (init.headers as Record<string, string>)
        : {}),
    };
    const token = this.#ctx.getAuthToken().trim();
    if (token) headers['Authorization'] = `Bearer ${token}`;

    const res = await fetch(`${base}${path}`, {
      ...init,
      headers,
      signal,
    });
    if (!res.ok) {
      const text = await res.text().catch(() => res.statusText);
      throw new GatewayHttpError(res.status, text);
    }
    return { body: (await res.json()) as T, headers: res.headers };
  }

  get<T>(path: string, signal?: AbortSignal): Promise<T> {
    return this.request<T>(path, { method: 'GET' }, signal);
  }

  post<T>(path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
    return this.request<T>(
      path,
      { method: 'POST', body: body === undefined ? undefined : JSON.stringify(body) },
      signal,
    );
  }

  put<T>(path: string, body: unknown, signal?: AbortSignal): Promise<T> {
    return this.request<T>(path, { method: 'PUT', body: JSON.stringify(body) }, signal);
  }

  patch<T>(path: string, body: unknown, signal?: AbortSignal): Promise<T> {
    return this.request<T>(path, { method: 'PATCH', body: JSON.stringify(body) }, signal);
  }

  delete<T>(path: string, signal?: AbortSignal): Promise<T> {
    return this.request<T>(path, { method: 'DELETE' }, signal);
  }
}
