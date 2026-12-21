/**
 * Coordinator WebSocket stream manager:
 * Maintains authenticated `/ws` subscriptions to `ea-daemon` with monotonic `after_seq`
 * incremental rollout replay, reconnect backoff, and live event emission onto the Coordinator DataEndpoint.
 */
import type { Event, EventMsg, Submission } from '../../shared/ea-types.js';
import type { GatewayConnectionContext } from './gateway-http.js';

type ReceiptMsg =
  | Extract<EventMsg, { type: 'input_accepted' }>
  | Extract<EventMsg, { type: 'input_rejected' }>;

interface ReceiptWaiter {
  resolve: (msg: ReceiptMsg | null) => void;
  timer: ReturnType<typeof setTimeout>;
}

interface ActiveSubscription {
  sessionId: string;
  lastSeq: number;
  socket: WebSocket | null;
  reconnectTimer: ReturnType<typeof setTimeout> | null;
  closed: boolean;
}

export class GatewayWsManager {
  readonly #ctx: GatewayConnectionContext;
  readonly #onEvent: (sessionId: string, ev: Event) => void;
  readonly #subs = new Map<string, ActiveSubscription>();
  readonly #receiptWaiters = new Map<string, ReceiptWaiter>();

  constructor(ctx: GatewayConnectionContext, onEvent: (sessionId: string, ev: Event) => void) {
    this.#ctx = ctx;
    this.#onEvent = onEvent;
  }

  async openSessionStream(sessionId: string, afterSeq = 0): Promise<void> {
    const existing = this.#subs.get(sessionId);
    if (existing && !existing.closed) {
      if (
        existing.socket &&
        existing.socket.readyState === WebSocket.OPEN &&
        afterSeq >= existing.lastSeq
      ) {
        return;
      }
      this.closeSessionStream(sessionId);
    }

    const sub: ActiveSubscription = {
      sessionId,
      lastSeq: afterSeq,
      socket: null,
      reconnectTimer: null,
      closed: false,
    };
    this.#subs.set(sessionId, sub);
    await this.#connect(sub);
  }

  closeSessionStream(sessionId: string): void {
    const sub = this.#subs.get(sessionId);
    if (!sub) return;
    sub.closed = true;
    if (sub.reconnectTimer) {
      clearTimeout(sub.reconnectTimer);
      sub.reconnectTimer = null;
    }
    try {
      sub.socket?.close();
    } catch {
      // Ignore already-closed WebSocket
    }
    sub.socket = null;
    this.#subs.delete(sessionId);
  }

  reconnectAll(): void {
    for (const sub of this.#subs.values()) {
      if (sub.closed) continue;
      if (sub.reconnectTimer) {
        clearTimeout(sub.reconnectTimer);
        sub.reconnectTimer = null;
      }
      try {
        sub.socket?.close();
      } catch {
        // Ignore
      }
      void this.#connect(sub);
    }
  }

  sendSubmission(sessionId: string, submission: Submission): boolean {
    const sub = this.#subs.get(sessionId);
    if (!sub?.socket || sub.socket.readyState !== WebSocket.OPEN) return false;
    sub.socket.send(JSON.stringify(submission));
    return true;
  }

  waitForInputReceipt(
    sessionId: string,
    clientTurnId: string,
    timeoutMs = 2500,
  ): Promise<ReceiptMsg | null> {
    const key = `${sessionId}::${clientTurnId}`;
    const existing = this.#receiptWaiters.get(key);
    if (existing) {
      clearTimeout(existing.timer);
      existing.resolve(null);
      this.#receiptWaiters.delete(key);
    }
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        if (this.#receiptWaiters.get(key)?.timer === timer) {
          this.#receiptWaiters.delete(key);
          resolve(null);
        }
      }, timeoutMs);
      this.#receiptWaiters.set(key, { resolve, timer });
    });
  }

  /** Closes every live subscription and cancels all pending reconnect timers. */
  closeAllStreams(): void {
    for (const waiter of this.#receiptWaiters.values()) {
      clearTimeout(waiter.timer);
      waiter.resolve(null);
    }
    this.#receiptWaiters.clear();
    for (const sid of [...this.#subs.keys()]) {
      this.closeSessionStream(sid);
    }
  }

  dispose(): void {
    this.closeAllStreams();
  }

  #connect(sub: ActiveSubscription): Promise<void> {
    return new Promise((resolve) => {
      if (sub.closed) {
        resolve();
        return;
      }
      const wsBase = this.#ctx.getBaseUrl().replace(/\/+$/, '').replace(/^http/, 'ws');
      const query = new URLSearchParams({
        session_id: sub.sessionId,
        after_seq: String(sub.lastSeq),
        principal_id: this.#ctx.getPrincipalId() || 'usr_alice',
      });
      const token = this.#ctx.getAuthToken().trim();
      if (token) query.set('token', token);
      const sessionToken = this.#ctx.getSessionToken?.().trim() ?? '';
      if (sessionToken) query.set('session_token', sessionToken);

      let settled = false;
      const finish = () => {
        if (!settled) {
          settled = true;
          resolve();
        }
      };

      const sock = new WebSocket(`${wsBase}/ws?${query.toString()}`);
      sub.socket = sock;

      sock.addEventListener('open', () => finish(), { once: true });
      sock.addEventListener('message', (msg) => {
        try {
          const raw = typeof msg.data === 'string' ? msg.data : String(msg.data);
          const ev = JSON.parse(raw) as Event;
          if (ev.session_id !== 'global' && ev.seq > sub.lastSeq) {
            sub.lastSeq = ev.seq;
          }
          if (ev.msg.type === 'input_accepted' || ev.msg.type === 'input_rejected') {
            const key = `${sub.sessionId}::${ev.msg.client_turn_id}`;
            const waiter = this.#receiptWaiters.get(key);
            if (waiter) {
              clearTimeout(waiter.timer);
              this.#receiptWaiters.delete(key);
              waiter.resolve(ev.msg);
            }
          }
          this.#onEvent(sub.sessionId, ev);
        } catch {
          // Drop unparseable WS frames cleanly
        }
      });
      sock.addEventListener('error', () => finish(), { once: true });
      sock.addEventListener('close', () => {
        finish();
        if (!sub.closed && this.#subs.get(sub.sessionId) === sub) {
          sub.reconnectTimer = setTimeout(() => {
            void this.#connect(sub);
          }, 1500);
        }
      });

      setTimeout(finish, 2500);
    });
  }
}
