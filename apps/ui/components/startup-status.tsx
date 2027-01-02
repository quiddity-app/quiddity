'use client';

import { useEffect, useState, useSyncExternalStore } from 'react';

import { Button } from './ui';

import {
  bootProgress,
  subscribeBootProgress,
  type BootProgress,
} from '@/lib/boot-progress';

/** A start this quick needs no word about it. */
const SHOW_AFTER_MS = 1500;

const server: BootProgress = {
  waiting: [],
  failed: null,
  since: 0,
  unopened: false,
};

/**
 * Says what the page is waiting for once it has waited a moment, and what went
 * wrong if the start fails, with a way to try again. It reads `lib/boot-progress`
 * rather than the graph, so it still has something to say when the graph
 * never arrives.
 */
export function StartupStatus() {
  const { waiting, failed, since, unopened } = useSyncExternalStore(
    subscribeBootProgress,
    bootProgress,
    () => server,
  );
  const [now, setNow] = useState(() => performance.now());
  useEffect(() => {
    if (waiting.length === 0) {
      return;
    }
    const timer = setInterval(() => {
      setNow(performance.now());
    }, 500);
    return () => {
      clearInterval(timer);
    };
  }, [waiting.length]);

  // A failure can be put away, to read what is under it (the network log, say).
  const [dismissed, setDismissed] = useState(false);

  const elapsed = now - since;
  const quiet = failed
    ? dismissed
    : waiting.length === 0 || elapsed < SHOW_AFTER_MS;
  if (unopened || quiet) {
    return null;
  }
  return (
    <div
      role={failed ? 'alert' : 'status'}
      className="fixed inset-x-0 bottom-0 z-40 mx-auto max-w-md rounded-t border border-border bg-surface p-4 pb-[max(1rem,env(safe-area-inset-bottom))] text-sm shadow-lg"
    >
      {failed ? (
        <>
          <p className="font-semibold">Quiddity didn’t start</p>
          <p className="mt-1">
            {failed.what} failed:{' '}
            <span className="font-mono break-words">{failed.message}</span>
          </p>
          <p className="mt-3 flex gap-3">
            <Button
              onClick={() => {
                window.location.reload();
              }}
            >
              Try again
            </Button>
            <Button
              onClick={() => {
                setDismissed(true);
              }}
            >
              Dismiss
            </Button>
          </p>
        </>
      ) : (
        <>
          <p className="font-semibold">Still starting…</p>
          <ul className="mt-1">
            {waiting.map((what) => (
              <li key={what}>
                {what} ({String(Math.floor(elapsed / 1000))}s)
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}
