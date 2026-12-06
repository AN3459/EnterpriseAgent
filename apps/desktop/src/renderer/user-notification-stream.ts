import type { UserPushEvent } from '../shared/ea-types.js';

export interface UserStreamConnection {
  baseUrl: string;
  authToken: string;
  sessionToken: string;
  principalId: string;
}

/** Authenticated `/ws/user` stream with simple bounded reconnect for laptop sleep/wake. */
export class UserNotificationStream {
  #socket: WebSocket | null = null;
  #timer: ReturnType<typeof setTimeout> | null = null;
  #closed = true;
  #connection: UserStreamConnection | null = null;
  readonly #onEvent: (event: UserPushEvent) => void;
  readonly #onOpen: () => void;

  constructor(onEvent: (event: UserPushEvent) => void, onOpen: () => void) {
    this.#onEvent = onEvent;
    this.#onOpen = onOpen;
  }

  connect(connection: UserStreamConnection): void {
    this.close();
    this.#closed = false;
    this.#connection = connection;
    this.#open();
  }

  close(): void {
    this.#closed = true;
    if (this.#timer) {
      clearTimeout(this.#timer);
      this.#timer = null;
    }
    try {
      this.#socket?.close();
    } catch {
      // already closed
    }
    this.#socket = null;
  }

  #open(): void {
    if (this.#closed || !this.#connection) return;
    const { baseUrl, authToken, sessionToken, principalId } = this.#connection;
    const wsBase = baseUrl.replace(/\/+$/, '').replace(/^http/, 'ws');
    const query = new URLSearchParams({ principal_id: principalId });
    if (authToken.trim()) query.set('token', authToken.trim());
    if (sessionToken.trim()) query.set('session_token', sessionToken.trim());
    let socket: WebSocket;
    try {
      socket = new WebSocket(`${wsBase}/ws/user?${query.toString()}`);
    } catch {
      this.#scheduleReconnect();
      return;
    }
    this.#socket = socket;
    socket.addEventListener('open', () => {
      if (!this.#closed) this.#onOpen();
    });
    socket.addEventListener('message', (event) => {
      try {
        this.#onEvent(JSON.parse(String(event.data)) as UserPushEvent);
      } catch {
        // ignore malformed frame
      }
    });
    socket.addEventListener('close', () => {
      if (this.#socket === socket) this.#socket = null;
      this.#scheduleReconnect();
    });
    socket.addEventListener('error', () => {
      try {
        socket.close();
      } catch {
        // ignore
      }
    });
  }

  #scheduleReconnect(): void {
    if (this.#closed || this.#timer) return;
    this.#timer = setTimeout(() => {
      this.#timer = null;
      this.#open();
    }, 1500);
  }
}
