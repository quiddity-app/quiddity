/**
 * How this device stands with the others, as the shell says it. It is kept
 * here and not only in the graph, so that the Sync page has something to show
 * while the graph is still loading, which is when it may be wanted. The shell
 * keeps one subscriber, so everything on the page hears it from here.
 */
import { chooseBackend } from './backend';

import type { SyncDetails } from './model';

/** Undefined until the shell has said, and null where there is nothing to say. */
let status: SyncDetails | null | undefined;
let subscribed: Promise<void> | undefined;
const listeners = new Set<() => void>();

function set(next: SyncDetails | null) {
  // The shell repeats itself.
  if (JSON.stringify(next) === JSON.stringify(status)) {
    return;
  }
  status = next;
  for (const listener of listeners) {
    listener();
  }
}

async function subscribe() {
  try {
    const backend = await chooseBackend();
    if (backend.subscribeStatus) {
      await backend.subscribeStatus(set);
    } else {
      set(null);
    }
  } catch (error) {
    console.error("Couldn't listen for the sync status", error);
    // The next to ask tries again.
    subscribed = undefined;
  }
}

/** For `useSyncExternalStore`, with `syncStatus`. */
export function subscribeSyncStatus(listener: () => void): () => void {
  listeners.add(listener);
  subscribed ??= subscribe();
  return () => {
    listeners.delete(listener);
  };
}

export const syncStatus = () => status;
