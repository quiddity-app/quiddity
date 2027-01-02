import init from './wasm/quiddity_wasm';

let ready: Promise<unknown> | undefined;
let loaded = false;

/**
 * Starts compiling the WASM, once, and resolves when it is ready. Anything
 * that makes a `Replica` has to wait for it; the rest of starting up (choosing
 * the backend, fetching the snapshot) needn't, so it can happen meanwhile.
 */
export function wasmReady(): Promise<unknown> {
  ready ??= init().then((exports) => {
    loaded = true;
    return exports;
  });
  return ready;
}

/** Whether what needs the WASM can be called yet, for the few things drawn
 * without waiting for the graph. */
export const isWasmReady = () => loaded;

/** For `useSyncExternalStore`, with `isWasmReady`. */
export function subscribeWasm(listener: () => void): () => void {
  let stopped = false;
  wasmReady().then(
    () => {
      if (!stopped) {
        listener();
      }
    },
    // The start says what went wrong (`lib/boot-progress`).
    () => {},
  );
  return () => {
    stopped = true;
  };
}
