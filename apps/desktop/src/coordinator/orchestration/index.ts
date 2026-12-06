/**
 * Coordinator Orchestration Runtime: binds a Chromium `MessagePort` (port1) to `DataEndpoint`,
 * bridges commands to `ea-daemon`, streams WebSocket events, and publishes `coordinator-transport-state`.
 */
import type { Event } from '../../shared/ea-types.js';
import { createCoordinatorHandlers } from '../agent-dispatch/index.js';
import { createCoordinatorDispatcher, createDataEndpoint } from '../data-endpoint/index.js';
import type { DataEndpoint, DataPort } from '../data-endpoint/index.js';
import { GatewayHttpClient } from '../transport/gateway-http.js';
import type { GatewayConnectionContext } from '../transport/gateway-http.js';
import { GatewayWsManager } from '../transport/gateway-ws.js';

export interface CoordinatorRuntimeOptions {
  connection: GatewayConnectionContext;
}

export interface CoordinatorRuntime {
  http: GatewayHttpClient;
  ws: GatewayWsManager;
  attachPort(port: DataPort): DataEndpoint;
  refreshTransportHealth(): Promise<'connected' | 'down'>;
  notifyEndpointChanged(): void;
  /** Drops every live session stream without touching the endpoint or HTTP client. */
  resetSessionStreams(): void;
  dispose(): void;
}

export function createCoordinatorRuntime(options: CoordinatorRuntimeOptions): CoordinatorRuntime {
  const http = new GatewayHttpClient(options.connection);
  let activeEndpoint: DataEndpoint | null = null;
  let lastTransportState: 'connected' | 'down' = 'down';

  const ws = new GatewayWsManager(options.connection, (sessionId, ev: Event) => {
    activeEndpoint?.postEvent('transcript-event', { sessionId, event: ev });
  });

  const dispatchRequest = createCoordinatorDispatcher(
    createCoordinatorHandlers({
      http,
      ws,
      getPrincipalId: () => options.connection.getPrincipalId(),
    }),
  );

  const refreshTransportHealth = async (): Promise<'connected' | 'down'> => {
    try {
      await http.get('/api/health');
      lastTransportState = 'connected';
    } catch {
      lastTransportState = 'down';
    }
    activeEndpoint?.postEvent('coordinator-transport-state', { state: lastTransportState });
    return lastTransportState;
  };

  const healthTimer = setInterval(() => {
    void refreshTransportHealth();
  }, 5000);

  return {
    http,
    ws,
    attachPort(port) {
      const endpoint = createDataEndpoint(port, {
        dispatchRequest,
        onServing: () => {
          void refreshTransportHealth();
        },
      });
      activeEndpoint = endpoint;
      return endpoint;
    },
    refreshTransportHealth,
    notifyEndpointChanged() {
      ws.reconnectAll();
      void refreshTransportHealth();
    },
    resetSessionStreams() {
      ws.closeAllStreams();
    },
    dispose() {
      clearInterval(healthTimer);
      ws.dispose();
      activeEndpoint = null;
    },
  };
}
