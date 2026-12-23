import { useSyncExternalStore } from 'react';

import type { EntityRef } from './model';

const KEY = 'quiddity:recents';
/** How many entities are kept for a graph, and how many graphs. */
const LIMIT = 10;
const GRAPHS = 20;

/** The entities last visited in each graph, by its ID, with the graph visited
 * last first. */
type Recents = [graph: string, visited: EntityRef[]][];

const listeners = new Set<() => void>();
const empty: EntityRef[] = [];
let snapshot: Recents | undefined;

function isRef(x: unknown): x is EntityRef {
  return (
    typeof x === 'object' &&
    x !== null &&
    typeof (x as EntityRef).id === 'string' &&
    typeof (x as EntityRef).title === 'string'
  );
}

/** What was kept, without anything that isn't in the form kept now: the list
 * from before they were kept by graph, say, which can't say whose it was. */
function read(): Recents {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(KEY) ?? '[]');
    if (!Array.isArray(parsed)) {
      return [];
    }
    return parsed.flatMap((entry: unknown): Recents => {
      if (!Array.isArray(entry)) {
        return [];
      }
      const [graph, visited] = entry as unknown[];
      return typeof graph === 'string' && Array.isArray(visited)
        ? [[graph, visited.filter((item) => isRef(item))]]
        : [];
    });
  } catch {
    return [];
  }
}

const visitedIn = (recents: Recents, graph: string) =>
  recents.find(([id]) => id === graph)?.[1] ?? empty;

export function recordVisit(graph: string, entity: EntityRef) {
  const here = { id: entity.id, title: entity.title };
  // Read again, since another window may have added to it.
  const all = read();
  const visited = visitedIn(all, graph).filter((x) => x.id !== here.id);
  const next: Recents = [
    [graph, [here, ...visited].slice(0, LIMIT)],
    ...all.filter(([id]) => id !== graph).slice(0, GRAPHS - 1),
  ];
  snapshot = next;
  try {
    localStorage.setItem(KEY, JSON.stringify(next));
  } catch {
    // Private mode or quota: recents just won't persist.
  }
  for (const l of listeners) {
    l();
  }
}

/** The entities last visited in the graph with this ID, latest first. */
export function useRecents(graph: string): EntityRef[] {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => visitedIn((snapshot ??= read()), graph),
    () => empty,
  );
}
