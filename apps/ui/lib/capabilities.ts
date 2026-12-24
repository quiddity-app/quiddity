import { useSyncExternalStore } from 'react';

import { chooseBackend } from './backend';

/**
 * Something that is offered in some places the page runs and not in others.
 * The app's shell names the same ones (`apps/app/src-tauri/src/capabilities.rs`).
 *
 * - `pairing`: this is a device, with an ID, that can let others in.
 * - `files`: the bytes of files are kept, and can be read back.
 * - `audit-log`: the history this device holds is shown, and what each change did.
 * - `commit-contents`: what a commit changed can be read after compaction.
 * - `rejoin`: a device the others have left behind can start again from their
 *   graph and keep its edits.
 * - `updates`: the app can replace itself with a newer version.
 * - `mcp-server`: the app can serve the graph to an assistant.
 * - `contacts`: the system has contacts, which a graph's can be kept in.
 */
export type Capability =
  | 'pairing'
  | 'files'
  | 'audit-log'
  | 'commit-contents'
  | 'rejoin'
  | 'updates'
  | 'mcp-server'
  | 'contacts';

export type Capabilities = ReadonlySet<Capability>;

/** Something that is offered only where a capability is, if it names one. */
export interface Needs {
  needs?: Capability;
}

/** Those of `things` that can be offered with `capabilities`. */
export function offered<T extends Needs>(
  things: readonly T[],
  capabilities: Capabilities,
): T[] {
  return things.filter(
    ({ needs }) => needs === undefined || capabilities.has(needs),
  );
}

/** What can be done before the backend has said, and if it can't be asked. */
export const noCapabilities: Capabilities = new Set();

let known = noCapabilities;
let asked: Promise<Capabilities> | undefined;
const listeners = new Set<() => void>();

async function ask(): Promise<Capabilities> {
  try {
    known = await (await chooseBackend()).capabilities();
  } catch (error) {
    console.error("Couldn't ask what can be done here", error);
  }
  for (const listener of listeners) {
    listener();
  }
  return known;
}

/** What can be done here. The backend is asked once: it doesn't change while
 * the page lives. Never rejects. */
export function loadCapabilities(): Promise<Capabilities> {
  asked ??= ask();
  return asked;
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  void loadCapabilities();
  return () => {
    listeners.delete(listener);
  };
}

/**
 * What can be done here, for a component that doesn't need the graph: nothing
 * until the backend has said. One that has the graph asks `Graph.can`, which
 * has known from the start.
 */
export function useCapabilities(): Capabilities {
  return useSyncExternalStore(
    subscribe,
    () => known,
    () => noCapabilities,
  );
}

/** Those of `things` that are offered here. */
export function useOffered<T extends Needs>(things: readonly T[]): T[] {
  return offered(things, useCapabilities());
}
