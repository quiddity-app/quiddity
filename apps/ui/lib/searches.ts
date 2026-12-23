import { useSyncExternalStore } from 'react';

const KEY = 'quiddity:searches';
const LIMIT = 20;
const listeners = new Set<() => void>();
const empty: string[] = [];
let snapshot: string[] | undefined;

/** `searches`, newest first, with `query` now the newest. Blank ones aren't kept. */
export function withSearch(searches: string[], query: string): string[] {
  const made = query.trim();
  return made === ''
    ? searches
    : [made, ...searches.filter((s) => s !== made)].slice(0, LIMIT);
}

function read(): string[] {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(KEY) ?? '[]');
    return Array.isArray(parsed)
      ? parsed.filter((item) => typeof item === 'string')
      : empty;
  } catch {
    return empty;
  }
}

function keep(next: string[]) {
  snapshot = next;
  try {
    localStorage.setItem(KEY, JSON.stringify(next));
  } catch {
    // Private mode or quota: they last until the page is loaded again.
  }
  for (const l of listeners) {
    l();
  }
}

/** Remembers a search on this device. Like Recents, it is not in the graph. */
export function recordSearch(query: string) {
  keep(withSearch((snapshot ??= read()), query));
}

export function clearSearches() {
  keep(empty);
}

/** What has been searched for on this device, newest first. */
export function useSearches(): string[] {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => (snapshot ??= read()),
    () => empty,
  );
}
