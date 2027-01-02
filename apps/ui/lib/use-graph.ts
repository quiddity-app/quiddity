'use client';

import {
  startTransition,
  use,
  useDeferredValue,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from 'react';

import { bootGraph, type Graph } from './graph';

import type { Entity, EntityId, SyncDetails } from './model';
import type { Answer, Query, Value } from './watch';

/** In a published site, whose pages are drawn when it is built. The first
 * answer is read at once there, in the export and again as the browser takes
 * the page over, so that the two draw the same. */
const exported = Boolean(process.env.NEXT_PUBLIC_QUIDDITY_STATIC_GRAPH);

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

/**
 * The answer to `query`, kept up to date (`Graph.watch`): undefined until there
 * is one, and never the answer to another question. Like `useDeferredRead`, it
 * is for what can lag behind an edit, and is drawn as a transition, which what
 * the person does next interrupts.
 */
export function useWatch<Q extends Query>(query: Q): Value<Q> | undefined {
  const graph = useGraph();
  const key = JSON.stringify(query);
  const [last, setLast] = useState<{ key: string; answer: Answer<Value<Q>> }>();
  useEffect(
    () =>
      graph.watch(JSON.parse(key) as Q, (answer) => {
        startTransition(() => {
          setLast((before) =>
            before?.key === key && sameAnswer(before.answer, answer)
              ? before
              : { key, answer },
          );
        });
      }),
    [graph, key],
  );
  if (last?.key !== key) {
    return exported ? graph.now(query) : undefined;
  }
  if ('error' in last.answer) {
    throw last.answer.error;
  }
  return last.answer.value;
}

/**
 * An entity's outline, with the page's edits drawn as they are made
 * (`Graph.watchOutline`), or undefined until the store first answers. Not a
 * transition, since what is typed and done in it must be drawn at once.
 */
export function useOutline(id: EntityId): Entity | undefined {
  const graph = useGraph();
  const [last, setLast] = useState<{ id: EntityId; answer: Answer<Entity> }>();
  useEffect(
    () =>
      graph.watchOutline(id, (answer) => {
        setLast({ id, answer });
      }),
    [graph, id],
  );
  if (last?.id !== id) {
    return exported ? graph.now({ read: 'entity', id }) : undefined;
  }
  if ('error' in last.answer) {
    throw last.answer.error;
  }
  return last.answer.value;
}

/** Whether there is nothing new to draw, whatever the answers rest on. */
const sameAnswer = <T>(a: Answer<T>, b: Answer<T>) =>
  'value' in a && 'value' in b && Object.is(a.value, b.value);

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
