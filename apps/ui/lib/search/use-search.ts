'use client';

import {
  useDeferredValue,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';

import { useGraph } from '../use-graph';

import type { Picked } from '../model';
import type { Facet, Hit } from './facet';

/** How many hits a section starts with, and how many more each time it is asked. */
const FIRST = 8;
const MORE = 20;

/** What a facet found. */
interface Answer {
  hits: Hit[];
  /** Whether there are hits beyond these. */
  more: boolean;
}

export interface Section extends Answer {
  facet: Facet;
}

const NOTHING: Answer = { hits: [], more: false };

/**
 * One facet's best `limit` hits, or none if it fails: one broken facet mustn't
 * blank the rest. It is asked for one more than is shown, which says whether
 * there are more.
 */
async function searchFacet(
  facet: Facet,
  query: string,
  graph: ReturnType<typeof useGraph>,
  limit: number,
  ranking: Picked,
): Promise<Answer> {
  try {
    const hits = await facet.search(query, graph, limit + 1, ranking);
    return { hits: hits.slice(0, limit), more: hits.length > limit };
  } catch (error: unknown) {
    console.error(`Search of ${facet.id} failed`, error);
    return NOTHING;
  }
}

/**
 * Runs every facet on `query` and keeps each one's latest answer, so the
 * panel fills in as facets finish and an old answer stays up (rather than
 * flickering empty) until its replacement arrives. Searches again when the
 * graph changes. Empty sections are kept; the panel decides what to show.
 * `loadMore` lengthens one facet's section, until the query changes.
 *
 * What is typed goes into the box at once: the searching is for the deferred
 * query, which React gets to once the keystroke has been drawn and drops for
 * a newer one if more has been typed since. Each facet then runs in a task of
 * its own, so a fast one is drawn before a slow one starts, and a query that
 * has been replaced by then never starts the slow ones at all. Searching is
 * the replica's, in this thread, so what it saves is the work not done.
 */
export function useSearch(
  facets: Facet[],
  query: string,
): { sections: Section[]; loadMore: (facet: Facet) => void } {
  const graph = useGraph();
  const revision = useSyncExternalStore(
    graph.subscribe,
    graph.getRevision,
    graph.getRevision,
  );
  const [answers, setAnswers] = useState<Record<string, Answer>>({});
  const trimmed = query.trim();
  const deferred = useDeferredValue(trimmed);
  // How long each section has been made, for the query it was made so for: a
  // new query starts short again without anything having to reset it.
  const [asked, setAsked] = useState<{
    query: string;
    limits: Record<string, number>;
  }>({ query: '', limits: {} });
  const limits = asked.query === deferred ? asked.limits : undefined;

  // What the lists for a query are ranked by, for as long as they are up: more
  // may be picked meanwhile, but only another query is ranked by it.
  const ranking = useRef<{ query: string; picked: Picked }>(undefined);

  useEffect(() => {
    if (ranking.current?.query !== deferred) {
      ranking.current = { query: deferred, picked: graph.getRanking() };
    }
    const { picked } = ranking.current;
    if (!deferred) {
      setAnswers({});
      return;
    }
    // Set when the query or the graph has moved on: an answer that arrives
    // then is for a question nobody is asking.
    let stale = false;
    const timers = facets.map((facet) =>
      setTimeout(() => {
        const limit = limits?.[facet.id] ?? FIRST;
        void searchFacet(facet, deferred, graph, limit, picked).then(
          (answer) => {
            if (!stale) {
              setAnswers((old) => ({ ...old, [facet.id]: answer }));
            }
          },
        );
      }, 0),
    );
    return () => {
      stale = true;
      for (const timer of timers) {
        clearTimeout(timer);
      }
    };
  }, [facets, deferred, graph, revision, limits]);

  const loadMore = (facet: Facet) => {
    // From what is shown, so asking twice before the answer asks for no more.
    const shown = answers[facet.id]?.hits.length ?? 0;
    setAsked({
      query: deferred,
      limits: { ...limits, [facet.id]: shown + MORE },
    });
  };

  return {
    sections: facets.map((facet) => ({
      facet,
      ...(trimmed ? (answers[facet.id] ?? NOTHING) : NOTHING),
    })),
    loadMore,
  };
}
