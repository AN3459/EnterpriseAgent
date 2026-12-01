export interface PortConsumer<Port> {
  onPort(port: Port): void;
}

export interface PortLease {
  request(): void;
  release(): void;
}

export interface CoordinatorPortBridge<Port> {
  bridge: { claim(consumer: PortConsumer<Port>): PortLease | null };
  deliver(port: Port): void;
}

/** Single-owner Coordinator MessagePort lease manager modeled on `preload/port-lease.ts`. */
export function createCoordinatorPortLease<Port>(transport: {
  invokeRequest(): unknown;
}): CoordinatorPortBridge<Port> {
  let owner: PortConsumer<Port> | null = null;
  return {
    bridge: {
      claim(consumer) {
        if (owner !== null) return null;
        owner = consumer;
        return {
          request: () => {
            if (owner === consumer) transport.invokeRequest();
          },
          release: () => {
            if (owner === consumer) owner = null;
          },
        };
      },
    },
    deliver(port) {
      owner?.onPort(port);
    },
  };
}
