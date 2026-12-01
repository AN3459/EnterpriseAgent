/**
 * Reactive observable store & React `useSyncExternalStore` adapter
 * modeled on `src/renderer/reactive-store/store.ts`.
 */
import { useSyncExternalStore } from 'react';

export type Listener = () => void;

export interface ReadableStore<Value> {
  readonly name: string;
  get(): Value;
  version(): number;
  subscribe(listener: Listener): () => void;
}

export interface MutableStore<Value> extends ReadableStore<Value> {
  set(next: Value): void;
  update(updater: (prev: Value) => Value): void;
}

export function createNamedStore<Value>(initialValue: Value, name: string): MutableStore<Value> {
  let value = initialValue;
  let version = 0;
  const listeners = new Set<Listener>();
  let pending = false;

  const flush = () => {
    pending = false;
    for (const listener of [...listeners]) {
      listener();
    }
  };

  const scheduleNotify = () => {
    if (pending) return;
    pending = true;
    queueMicrotask(flush);
  };

  return {
    name,
    get: () => value,
    version: () => version,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    set(next) {
      if (Object.is(value, next)) return;
      value = next;
      version += 1;
      scheduleNotify();
    },
    update(updater) {
      this.set(updater(value));
    },
  };
}

export function useStore<Value>(store: ReadableStore<Value>): Value {
  return useSyncExternalStore(
    store.subscribe,
    () => store.get(),
    () => store.get(),
  );
}
