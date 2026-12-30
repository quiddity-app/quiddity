'use client';

import {
  use,
  useDeferredValue,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from 'react';

import { bootGraph, type Graph } from './graph';

import type { SyncDetails } from './model';

/** The graph; suspends until it has loaded. */
export function useGraph(): Graph {
  return use(bootGraph());
}

/**
 * Reads from the graph, and re-renders when it changes. The graph keeps each
 * answer until the next edit, so what this returns is stable between them.
 */
export function useRead<T>(read: (graph: Graph) => T): T {
  const graph = useGraph();
  useSyncExternalStore(graph.subscribe, graph.getRevision, graph.getRevision);
  return read(graph);
}

/**
 * `useRead` for what can lag behind an edit: the sidebar, the references under
 * a page. The read is made in a deferred render, which React does once what
 * the person did has been drawn and gives up on if they do something more, so
 * a read that takes a while (every entity's title, every block that mentions
 * this one) is never what a keystroke waits for. React doesn't defer for ever:
 * a render left that long is done regardless.
 *
 * The answer comes as a promise (`Graph.answer`). Until it does, this gives
 * the last answer for the same `deps`, or undefined if there is none yet.
 *
 * `read` is made again when `deps` change as well as when the graph does, as
 * for `useMemo`: list whatever it uses that isn't the graph.
 */
export function useDeferredRead<T>(
  read: (graph: Graph) => T,
  deps: readonly unknown[],
): T | undefined {
  const graph = useGraph();
  const revision = useSyncExternalStore(
    graph.subscribe,
    graph.getRevision,
    graph.getRevision,
  );
  const deferred = useDeferredValue(revision);
  const ask = () => graph.answer(() => read(graph));
  // `read` is the caller's, and made afresh each render: `deps` stand for it.
  // eslint-disable-next-line react-hooks/exhaustive-deps, react-hooks/use-memo
  const answer = useMemo(ask, [graph, deferred, ...deps]);
  return useLatest(answer, deps);
}

/** What was last answered, and for which `deps`. */
type Answered<T> = { deps: readonly unknown[] } & (
  { value: T } | { error: unknown }
);

const same = (a: readonly unknown[], b: readonly unknown[]) =>
  a.length === b.length && a.every((x, i) => Object.is(x, b[i]));

/**
 * The answer, or while it is on its way the last one for the same `deps`: what
 * was asked about something else is never shown. An answer overtaken by a
 * newer question is still shown when it comes, or a graph that keeps changing
 * would never be drawn. The store answers in the order it is asked.
 */
function useLatest<T>(
  answer: Promise<T>,
  deps: readonly unknown[],
): T | undefined {
  const [last, setLast] = useState<Answered<T>>();
  useEffect(() => {
    answer.then(
      (value) => setLast({ deps, value }),
      (error: unknown) => setLast({ deps, error }),
    );
    // `deps` are those `answer` was asked with: it is made again with them.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [answer]);
  if (last === undefined || !same(last.deps, deps)) {
    return undefined;
  }
  if ('error' in last) {
    throw last.error;
  }
  return last.value;
}

/**
 * How this device stands with the others, kept up to date: undefined where
 * the build has nothing to sync with (the published site), or before the
 * shell has said.
 */
export function useSyncDetails(): SyncDetails | undefined {
  const graph = useGraph();
  return useSyncExternalStore(
    graph.subscribeToStatus,
    graph.getStatus,
    graph.getStatus,
  );
}
