import { inApp } from './in-app';

import type { Backend } from './graph';

/** Where the graph lives: the app's shell, a published build, or memory. */
export async function chooseBackend(): Promise<Backend> {
  if (process.env.NEXT_PUBLIC_QUIDDITY_STATIC_GRAPH) {
    return (await import('./backend-static')).staticBackend;
  }
  if (inApp()) {
    return (await import('./backend-tauri')).tauriBackend;
  }
  return (await import('./backend-memory')).memoryBackend;
}
