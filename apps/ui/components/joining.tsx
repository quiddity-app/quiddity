'use client';

import { Suspense, useEffect, useState, useSyncExternalStore } from 'react';

import { Region, Skeleton } from './boundary';
import { AddAndFind, ThisDevice } from './devices';
import { RemoveGraph } from './graph-removal';
import { NetworkLog } from './network-log';
import { states } from './sync-indicator';
import { Button, ErrorLine, pageTitle, sectionTitle } from './ui';

import type { Backend } from '@/lib/graph';
import type { GraphOffer } from '@/lib/model';

import { chooseBackend } from '@/lib/backend';
import { shortId } from '@/lib/device-id';
import { useGraph, useRead, useSyncDetails } from '@/lib/use-graph';

/** What the device is doing while it waits, from the sync details. */
function Progress() {
  const graph = useGraph();
  const details = useSyncExternalStore(
    graph.subscribeToStatus,
    graph.getStatus,
    graph.getStatus,
  );
  if (details === undefined) {
    return null;
  }
  const { label, dot } = states[details.state];
  return (
    <section aria-labelledby="joining-progress" className="mb-6">
      <h2 id="joining-progress" className={sectionTitle}>
        What this device is doing
      </h2>
      <p className="flex items-center gap-2">
        <span
          aria-hidden="true"
          className={`h-2.5 w-2.5 rounded-full ${dot}`}
        />
        {label}
      </p>
      <NetworkLog details={details} showDevice={false} />
    </section>
  );
}

/** A graph that a device has sent, and whether to take it. */
function Offered({ offer }: Readonly<{ offer: GraphOffer }>) {
  const graph = useGraph();
  const [answered, setAnswered] = useState(false);
  const answer = (which: 'accept' | 'decline') => {
    setAnswered(true);
    graph.answerOffer(offer.device, which).catch(() => {
      setAnswered(false);
    });
  };
  const id = offer.graph;
  return (
    <li>
      <p className="mb-2">
        Device{' '}
        <code className="font-mono text-sm">{shortId(offer.device)}</code> has
        sent a graph of{' '}
        {offer.pages === 1 ? '1 page' : `${offer.pages.toLocaleString()} pages`}
        {offer.names.length === 0
          ? '.'
          : `, kept on ${new Intl.ListFormat().format(offer.names)}.`}
      </p>
      <p className="mb-2">
        {id === null ? (
          'It was made before graphs had IDs, so there is none to check.'
        ) : (
          <>
            Its ID, which that device shows on its Devices page, is{' '}
            <code className="break-all font-mono text-sm">{id}</code>
          </>
        )}
      </p>
      <p className="flex flex-wrap gap-3">
        <Button
          disabled={answered}
          onClick={() => {
            answer('accept');
          }}
        >
          Join this graph
        </Button>
        <Button
          disabled={answered}
          onClick={() => {
            answer('decline');
          }}
        >
          Don’t join
        </Button>
      </p>
    </li>
  );
}

/** What there is to join, once a device that has a graph is connected. */
function Offers() {
  const offers = useSyncDetails()?.offers ?? [];
  return (
    <div aria-live="polite">
      {offers.length === 0 ? null : (
        <section aria-labelledby="joining-offers" className="mb-8">
          <h2 id="joining-offers" className={sectionTitle}>
            Is this your graph?
          </h2>
          <p className="mb-2">
            Nothing has been added to this device yet. Once it has joined a
            graph it can’t join another in its place.
          </p>
          <ul className="space-y-4">
            {offers.map((offer) => (
              <Offered key={offer.device} offer={offer} />
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}

/** The way out for a graph made to sync by mistake: the screen covers the
 * graph menu, so it offers the removal itself, where there is another graph. */
function Unwanted() {
  const [found, setFound] = useState<{
    backend: Backend;
    name: string;
  } | null>(null);
  const [asking, setAsking] = useState(false);
  useEffect(() => {
    let current = true;
    void (async () => {
      try {
        const backend = await chooseBackend();
        const graphs = await backend.graphs?.();
        if (current && graphs?.switchable && graphs.all.length > 1) {
          setFound({ backend, name: graphs.current });
        }
      } catch (error) {
        console.info("Couldn't list the graphs", error);
      }
    })();
    return () => {
      current = false;
    };
  }, []);
  if (!found) {
    return null;
  }
  return (
    <>
      <Button
        onClick={() => {
          setAsking(true);
        }}
      >
        Remove “{found.name}”…
      </Button>
      {asking && (
        <RemoveGraph
          backend={found.backend}
          name={found.name}
          onCancel={() => {
            setAsking(false);
          }}
        />
      )}
    </>
  );
}

/** The screen itself, which goes when a graph arrives. */
function Waiting() {
  const blank = useRead((g) => g.isBlank());
  if (!blank) {
    return null;
  }
  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-labelledby="joining-title"
      className="fixed inset-0 z-50 overflow-auto bg-surface p-8 text-ink"
    >
      <div className="mx-auto max-w-2xl">
        <h1 id="joining-title" className={pageTitle}>
          Waiting for a graph
        </h1>
        <p className="mb-6">
          This device has no graph yet. It will take one from another device
          that has it, once the two are let in to each other and you have said
          that it is the right one. This goes when the graph arrives.
        </p>
        <Region
          pending={<Skeleton className="h-4 w-1/2" />}
          failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
        >
          <Offers />
          <ThisDevice />
          <AddAndFind />
          <Progress />
          <Unwanted />
        </Region>
      </div>
    </div>
  );
}

/**
 * Stands in for the graph on a device that chose to join one and has not been
 * given it: the page has nothing to show, and the way on is to let the other
 * device in. It draws nothing once the graph arrives, on a device that has one,
 * or outside the app.
 *
 * This device is let in for now, not for good: if the app closes before the
 * graph arrives, the other device has to be added again.
 */
export function Joining() {
  const [joining, setJoining] = useState(false);

  useEffect(() => {
    let current = true;
    void (async () => {
      try {
        const chosen = await chooseBackend();
        if (current && (await chosen.joining?.())) {
          setJoining(true);
        }
      } catch (error) {
        console.info("Couldn't ask whether this device is joining", error);
      }
    })();
    return () => {
      current = false;
    };
  }, []);

  if (!joining) {
    return null;
  }
  return (
    <Suspense fallback={null}>
      <Waiting />
    </Suspense>
  );
}
