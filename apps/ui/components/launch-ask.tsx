'use client';

import { useEffect } from 'react';

import type { Graph } from '@/lib/graph';

import { useGraph } from '@/lib/use-graph';

/** The system gets the question once a launch, however often this mounts. */
let asked = false;

async function ask(graph: Graph) {
  if ((await graph.localNetwork()) !== 'askable') {
    return;
  }
  const mine = await graph.deviceId();
  if (graph.devices().some((device) => device.id !== mine)) {
    await graph.allowLocalNetwork();
  }
}

/**
 * Asks for the local network as the app starts, if there is another device to
 * find on it: one paired before the permission existed has no other reason to
 * visit the Devices page.
 */
export function AskAtLaunch() {
  const graph = useGraph();
  useEffect(() => {
    if (asked || !graph.can('pairing')) {
      return;
    }
    asked = true;
    // A shell that doesn't answer is no reason to trouble anyone at launch:
    // the Devices page still offers.
    ask(graph).catch(() => {
      asked = false;
    });
  }, [graph]);
  return null;
}
