import type { Graph } from '@/lib/graph';

import { forgetPlace } from '@/lib/last-place';

/**
 * Saves what has been typed, asks the shell for a change of the graph shown,
 * and starts the page over: what it holds is the old graph, and its address may
 * name a page the new one lacks, nor is where it was a place to return to.
 * Resolves to the reason if the shell said no.
 */
export async function changeGraph(
  graph: Graph,
  ask: () => Promise<unknown> | undefined,
): Promise<string | null> {
  try {
    await graph.flush();
    await ask();
  } catch (error) {
    return reasonFor(error);
  }
  forgetPlace();
  window.location.replace('/');
  return null;
}

/** What went wrong, in words. */
export const reasonFor = (error: unknown) =>
  String(error instanceof Error ? error.message : error);
