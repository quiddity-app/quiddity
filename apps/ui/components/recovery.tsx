'use client';

import { useEffect, useRef, useState } from 'react';

import { useRouter } from 'next/navigation';

import { Button, ErrorLine, pageTitle, sectionTitle } from './ui';

import type { Problem, Recovery as How } from '@/lib/recovery';
import type { Backend } from '@/lib/graph';

import { chooseBackend } from '@/lib/backend';
import { SETTINGS_PATH } from '@/lib/nav';

/**
 * Stands in for the graph when the app couldn't open the one on this device,
 * rather than the app exiting with no window to say why. It covers the page:
 * nothing behind it can work. Nothing it offers deletes anything: starting
 * again sets the damaged files aside first.
 *
 * It draws nothing when the graph opened, or outside the app.
 */
export function Recovery() {
  const [problem, setProblem] = useState<Problem | null>(null);
  const [backend, setBackend] = useState<Backend | null>(null);
  const [working, setWorking] = useState<How | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const dialog = useRef<HTMLDivElement>(null);
  // Put away to look at settings and debugging, with a bar left to come back.
  const [aside, setAside] = useState(false);
  const router = useRouter();

  useEffect(() => {
    let current = true;
    void (async () => {
      try {
        const chosen = await chooseBackend();
        const found = (await chosen.startupProblem?.()) ?? null;
        if (current && found) {
          setBackend(chosen);
          setProblem(found);
        }
      } catch (error) {
        // Not being able to ask is not a reason to cover the page.
        console.info("Couldn't ask whether the graph opened", error);
      }
    })();
    return () => {
      current = false;
    };
  }, []);

  useEffect(() => {
    // The safest choice is first, so it is the one a stray Enter takes.
    if (problem && !aside) {
      dialog.current?.querySelector<HTMLButtonElement>('button')?.focus();
    }
  }, [problem, aside]);
  // Room under the page for the bar, by the variable the editing toolbar uses,
  // which has no use for it while there is no graph to edit.
  useEffect(() => {
    if (!aside) {
      return;
    }
    const { style } = document.documentElement;
    style.setProperty('--edit-toolbar-space', '6rem');
    return () => {
      style.removeProperty('--edit-toolbar-space');
    };
  }, [aside]);

  if (!problem || !backend) {
    return null;
  }
  const go = (how: How) => {
    setWorking(how);
    setFailure(null);
    // What the page already tried to load is gone with it: start the page over.
    backend
      .recover?.(how)
      .then(() => {
        window.location.reload();
      })
      .catch((error) => {
        setFailure(String(error instanceof Error ? error.message : error));
        setWorking(null);
      });
  };
  if (aside) {
    return (
      <div
        role="region"
        aria-label="Graph not open"
        className="fixed inset-x-0 bottom-0 z-40 mx-auto max-w-2xl rounded-t border border-border bg-surface p-3 pb-[max(0.75rem,env(safe-area-inset-bottom))] text-sm text-ink shadow-lg"
      >
        <p className="mb-2 max-h-16 overflow-y-auto break-words">
          Quiddity can’t open this device’s graph:{' '}
          <span className="font-mono">{problem.message}</span>
        </p>
        <Button
          onClick={() => {
            setAside(false);
          }}
        >
          Recovery options
        </Button>
      </div>
    );
  }
  return (
    <div
      ref={dialog}
      role="alertdialog"
      aria-modal="true"
      aria-labelledby="recovery-title"
      aria-describedby="recovery-what"
      className="fixed inset-0 z-50 overflow-auto bg-surface p-8 pt-[max(2rem,env(safe-area-inset-top))] pb-[max(2rem,env(safe-area-inset-bottom))] text-ink"
    >
      <div className="mx-auto max-w-2xl">
        <h1 id="recovery-title" className={pageTitle}>
          Quiddity can’t open this device’s graph
        </h1>
        <div id="recovery-what" className="mb-6 space-y-2">
          <p>
            The graph in{' '}
            <code className="break-all font-mono text-sm">{problem.dir}</code>{' '}
            couldn’t be read:
          </p>
          <p className="font-mono text-sm break-words">{problem.message}</p>
          <p>Nothing has been deleted, and nothing below deletes it.</p>
        </div>
        {failure ? <ErrorLine className="mb-4">{failure}</ErrorLine> : null}
        <section aria-labelledby="recovery-retry" className="mb-6">
          <h2 id="recovery-retry" className={sectionTitle}>
            Look again
          </h2>
          <p className="mb-2">
            If you have put the file right yourself, or moved a backup into
            place.
          </p>
          <Button
            onClick={() => {
              go('retry');
            }}
            disabled={working !== null}
          >
            {working === 'retry' ? 'Looking…' : 'Try again'}
          </Button>
        </section>
        <section aria-labelledby="recovery-blank" className="mb-6">
          <h2 id="recovery-blank" className={sectionTitle}>
            Get the graph back from another device
          </h2>
          <p className="mb-2">
            Sets the damaged files aside and starts empty. Let this device in
            from another one that has the graph (the Devices page shows this
            device’s ID), and the graph syncs back.
          </p>
          <Button
            onClick={() => {
              go('blank');
            }}
            disabled={working !== null}
          >
            {working === 'blank' ? 'Starting…' : 'Start empty and sync'}
          </Button>
        </section>
        <section aria-labelledby="recovery-fresh" className="mb-6">
          <h2 id="recovery-fresh" className={sectionTitle}>
            Start a new graph
          </h2>
          <p className="mb-2">
            Sets the damaged files aside and starts a graph of its own. It is
            not the same graph as your other devices’, and won’t merge with
            theirs.
          </p>
          <Button
            variant="danger"
            onClick={() => {
              go('fresh');
            }}
            disabled={working !== null}
          >
            {working === 'fresh' ? 'Starting…' : 'Start a new graph'}
          </Button>
        </section>
        <section aria-labelledby="recovery-look" className="mb-6">
          <h2 id="recovery-look" className={sectionTitle}>
            Look around first
          </h2>
          <p className="mb-2">
            Settings and the debugging pages, as far as they work without a
            graph. Changes nothing on disk.
          </p>
          <Button
            disabled={working !== null}
            onClick={() => {
              setAside(true);
              router.push(SETTINGS_PATH);
            }}
          >
            Settings and debugging
          </Button>
        </section>
      </div>
    </div>
  );
}
