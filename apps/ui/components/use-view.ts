'use client';

import { useEffect, useMemo, useSyncExternalStore } from 'react';

import { usePathname, useSearchParams } from 'next/navigation';

import type { EntityId } from '@/lib/model';

import {
  parseView,
  viewHref,
  type Names,
  type Pane,
  type View,
} from '@/lib/nav';
import { useRead } from '@/lib/use-graph';

/**
 * A published site's names, as written by `quiddity-node names`. Empty in the
 * app, and in a site built without a list.
 */
const PAGES: ReadonlySet<string> = new Set(
  process.env.NEXT_PUBLIC_QUIDDITY_PAGE_NAMES
    ? (JSON.parse(process.env.NEXT_PUBLIC_QUIDDITY_PAGE_NAMES) as string[])
    : [],
);

/**
 * Entities that have a page of their own by name. It is chosen when the site
 * is built, so which hook this is never changes.
 */
function usePublishedNames(): Names {
  const entities = useRead((g) => g.entities());
  return useMemo(() => {
    const byId = new Map<EntityId, string>();
    const byName = new Map<string, EntityId>();
    // A virtual entity (`~name`) has a title but no page, and one made since
    // the build has a page only once the site is built again.
    for (const { id, title } of entities) {
      if (PAGES.has(title) && !id.startsWith('~') && !byName.has(title)) {
        byId.set(id, title);
        byName.set(title, id);
      }
    }
    return { name: (id) => byId.get(id), id: (name) => byName.get(name) };
  }, [entities]);
}

const useNames: () => Names | null = process.env.NEXT_PUBLIC_QUIDDITY_PAGE_NAMES
  ? usePublishedNames
  : () => null;

/**
 * A search written to the address that the router hasn't caught up with: it
 * takes on a change made to the history in its own time, and until then a link
 * drawn from what it says, clicked straight after typing, would put the search
 * back as it was. `from` is what the router still says, and `to` what was
 * written.
 */
let written: { from: string | null; to: string } | null = null;
const listeners = new Set<() => void>();

function setWritten(next: typeof written) {
  written = next;
  for (const listener of listeners) {
    listener();
  }
}

/**
 * Puts what is being searched for at the side in the address, without
 * navigating: it is part of where the person is, but typing isn't a step to go
 * back over.
 */
export function writeSearch(query: string) {
  const url = new URL(window.location.href);
  const from = url.searchParams.get('search');
  // Closed since, or on the way out.
  if (from !== null) {
    url.searchParams.set('search', query);
    window.history.replaceState(null, '', url);
    setWritten({ from: written ? written.from : from, to: query });
  }
}

/** Forgets what was written once the router has moved on, to it or elsewhere. */
export function useWrittenSettles() {
  const search = useSearchParams().get('search');
  useEffect(() => {
    if (written && search !== written.from) {
      setWritten(null);
    }
  }, [search]);
  useEffect(
    () => () => {
      setWritten(null);
    },
    [],
  );
}

const subscribeWritten = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

const NO_PARAMS = new URLSearchParams();
const subscribe = () => () => {};

/**
 * The query string. A page exported on a server has none to read, and
 * `useSearchParams` would give up rendering it there, so it is read only in
 * the browser, and only once that has hydrated: until then the page is what
 * the export drew, with no side pane open.
 */
const useQuery: () => URLSearchParams =
  typeof window === 'undefined'
    ? () => NO_PARAMS
    : () => {
        const params = useSearchParams();
        const hydrated = useSyncExternalStore(
          subscribe,
          () => true,
          () => false,
        );
        const ahead = useSyncExternalStore(
          subscribeWritten,
          () => written,
          () => null,
        );
        return useMemo(() => {
          if (!hydrated) {
            return NO_PARAMS;
          }
          if (ahead === null) {
            return params;
          }
          if (params.get('search') !== ahead.from) {
            return params;
          }
          const next = new URLSearchParams(params);
          next.set('search', ahead.to);
          return next;
        }, [hydrated, params, ahead]);
      };

/** The current view, and hrefs derived from it that keep the rest of it. */
export function useView() {
  const pathname = usePathname();
  const params = useQuery();
  const names = useNames();
  const view = useMemo(
    () => parseView(pathname, params, names),
    [pathname, params, names],
  );
  const href = (v: View) => viewHref(v, names);
  return {
    ...view,
    /** The address of any view: the page's name when it has one, else its ID. */
    href,
    toMain: (id: EntityId) => href({ ...view, main: id }),
    toSide: (id: EntityId): string =>
      href({
        ...view,
        open: view.open.includes(id) ? view.open : [...view.open, id],
      }),
    toClosed: (id: EntityId) =>
      href({ ...view, open: view.open.filter((o) => o !== id) }),
    /** With a search for `query` at the side in place of any there, or none if null. */
    toSearch: (query: string | null) => href({ ...view, search: query }),
    toAllClosed: () => href({ ...view, open: [] }),
    togglePane: (pane: Pane) =>
      href({
        ...view,
        panes: view.panes.includes(pane)
          ? view.panes.filter((p) => p !== pane)
          : [...view.panes, pane],
      }),
    toMainFromSide: (id: EntityId) =>
      href({ ...view, main: id, open: view.open.filter((o) => o !== id) }),
  } satisfies View & Record<string, unknown>;
}
