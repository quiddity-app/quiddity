'use client';

import { useState, useSyncExternalStore } from 'react';

import { Region, Skeleton } from './boundary';
import { EntityLink } from './entity-link';
import { NetworkLog } from './network-log';
import { states, SyncFacts } from './sync-indicator';
import {
  Button,
  ErrorLine,
  linkClass,
  Page,
  pageTitle,
  sectionTitle,
  subsectionTitle,
} from './ui';

import type { Check, Outcome } from '@/lib/model';

import { bootProgress, subscribeBootProgress } from '@/lib/boot-progress';
import { subscribeSyncStatus, syncStatus } from '@/lib/sync-status';
import { useGraph, useRead } from '@/lib/use-graph';

/** What a check's problem count reads as: none, one, or several. */
function problemSummary(n: number): string {
  if (n === 0) {
    return 'Passed';
  }
  return n === 1 ? '1 problem' : `${n} problems`;
}

/** The verdict on the whole graph, from how many faults a check found. */
function faultSummary(faults: number): string {
  if (faults === 0) {
    return 'The graph agrees with itself.';
  }
  return `${faults} ${faults === 1 ? 'fault' : 'faults'} found.`;
}

function Outcomes({
  title,
  outcomes,
}: Readonly<{ title: string; outcomes: Outcome[] }>) {
  return (
    <section className="mb-4">
      <h3 className={subsectionTitle}>{title}</h3>
      <ul className="space-y-2">
        {outcomes.map((outcome) => {
          const n = outcome.problems.length;
          return (
            <li key={outcome.name}>
              <p>
                <span
                  className={
                    n === 0 ? 'text-ink-secondary' : 'font-medium text-danger'
                  }
                >
                  {problemSummary(n)}
                </span>
                {': '}
                {outcome.name}
              </p>
              {n > 0 ? (
                <ul className="ml-6 list-disc">
                  {outcome.problems.map((problem, i) => (
                    <li key={`${i}:${problem.message}`} className="break-words">
                      {problem.id ? (
                        <EntityLink id={problem.id} className={linkClass}>
                          {problem.message}
                        </EntityLink>
                      ) : (
                        problem.message
                      )}
                    </li>
                  ))}
                </ul>
              ) : null}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/**
 * The check reads the whole graph again, so it is run when asked and not on
 * every edit, and says when what it found is out of date.
 */
function RunCheck() {
  const graph = useGraph();
  const revision = useRead((g) => g.getRevision());
  const [ran, setRan] = useState<{ check: Check; revision: number } | null>(
    null,
  );
  const [failure, setFailure] = useState<string | null>(null);
  const faults =
    ran?.check.integrity.reduce((n, o) => n + o.problems.length, 0) ?? 0;
  return (
    <>
      <p className="mb-3 flex flex-wrap items-center gap-3">
        <Button
          onClick={() => {
            try {
              setRan({ check: graph.check(), revision: graph.getRevision() });
              setFailure(null);
            } catch (error) {
              setFailure(
                error instanceof Error ? error.message : String(error),
              );
            }
          }}
        >
          {ran ? 'Run again' : 'Run check'}
        </Button>
        {ran && ran.revision !== revision ? (
          <span className="text-ink-secondary">
            The graph has changed since this ran.
          </span>
        ) : null}
      </p>
      {failure ? <ErrorLine>{failure}</ErrorLine> : null}
      {ran ? (
        <div aria-live="polite">
          <p role="status" className="mb-3 font-medium">
            {faultSummary(faults)}
          </p>
          <Outcomes title="Integrity" outcomes={ran.check.integrity} />
          <Outcomes title="Content" outcomes={ran.check.content} />
        </div>
      ) : null}
    </>
  );
}

/** What the check is, which can be read before there is a graph to run it on. */
function Consistency() {
  const notYet = (
    <p className="mb-3">
      <Button disabled>Run check</Button>
    </p>
  );
  return (
    <section aria-labelledby="consistency" className="mb-8">
      <h2 id="consistency" className={sectionTitle}>
        Consistency check
      </h2>
      <p className="mb-2 text-ink-secondary">
        Compares what Quiddity keeps in step with the graph (its list of blocks,
        its index of names and links) against a fresh reading of it, and looks
        for what the text says that doesn’t add up. It reads the whole graph, so
        it runs when asked.
      </p>
      <Region
        pending={notYet}
        failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
      >
        <RunCheck />
      </Region>
    </section>
  );
}

/**
 * How this device stands with the others, spelt out: the indicator's state and
 * what it means, and the devices the graph lists. The published site's
 * backend can't say, and the page says so.
 */
function Sync() {
  const details = useSyncExternalStore(
    subscribeSyncStatus,
    syncStatus,
    () => undefined,
  );
  const { unopened } = useSyncExternalStore(
    subscribeBootProgress,
    bootProgress,
    bootProgress,
  );
  return (
    <section aria-labelledby="sync" className="mb-8">
      <h2 id="sync" className={sectionTitle}>
        Sync
      </h2>
      {details === undefined ? (
        <p className="text-ink-secondary">
          {unopened
            ? 'The graph couldn’t be opened, so nothing is syncing and there is no network log.'
            : 'Waiting to hear how this device stands.'}
        </p>
      ) : null}
      {details === null ? (
        <p className="text-ink-secondary">
          This build can’t sync, so it has no state to show.
        </p>
      ) : null}
      {details ? (
        <>
          <p className="mb-2 flex items-center gap-2">
            <span
              aria-hidden="true"
              className={`h-2.5 w-2.5 rounded-full ${states[details.state].dot}`}
            />
            <span data-state={details.state}>
              <span className="capitalize">{details.state}</span>:{' '}
              {states[details.state].label}
            </span>
          </p>
          <p className="mb-3 text-ink-secondary">
            {states[details.state].about}
          </p>
          {/* It names the graph's devices, so it waits for the graph; the
              log below doesn't. */}
          <Region
            pending={<Skeleton className="h-4 w-1/2" />}
            failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
          >
            <SyncFacts details={details} />
          </Region>
          <NetworkLog details={details} />
        </>
      ) : null}
    </section>
  );
}

/** How this device stands with the others, and what the network has done. */
export function SyncDebugging() {
  return (
    <Page width="table">
      <h1 className={pageTitle}>Sync</h1>
      <Sync />
    </Page>
  );
}

/** Whether what Quiddity derives from the graph agrees with the graph. */
export function ConsistencyCheck() {
  return (
    <Page width="table">
      <h1 className={pageTitle}>Consistency check</h1>
      <Consistency />
    </Page>
  );
}
