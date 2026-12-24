'use client';

import { useEffect, useId, useState } from 'react';
import { createPortal } from 'react-dom';

import { Button, ErrorLine } from './ui';
import { useBack } from './use-back';

import type { Rejoined } from '@/lib/model';

import { chooseBackend } from '@/lib/backend';
import { forgetPlace } from '@/lib/last-place';
import { useGraph } from '@/lib/use-graph';

/** "1 block", "2 blocks". */
function blocks(count: number) {
  return `${count} ${count === 1 ? 'block' : 'blocks'}`;
}

/** Starts the page over: what it holds is the graph that was replaced, and its
 * address may name a page the new one lacks. */
function startOver() {
  forgetPlace();
  window.location.replace('/');
}

/** What was done, and where the copy is, which is said nowhere else. */
function Done({ done }: Readonly<{ done: Rejoined }>) {
  return (
    <div className="mb-3 space-y-2 text-sm">
      <p>
        This device has the other&rsquo;s graph.{' '}
        {done.made === 0
          ? 'It had made no blocks that the others lacked.'
          : `${blocks(done.made)} made here ${done.made === 1 ? 'was' : 'were'} added to it.`}
        {done.merged > 0 &&
          ` Text in ${blocks(done.merged)} had changed in both places, and was merged.`}
        {done.unplaced > 0 &&
          ` ${blocks(done.unplaced)} moved here ${done.unplaced === 1 ? 'is' : 'are'} where the others have ${done.unplaced === 1 ? 'it' : 'them'}.`}
      </p>
      {done.uncertain && (
        <p className="text-danger">
          This looks like a restored backup, so edits made since it was restored
          may be missing. Compare it with the copy.
        </p>
      )}
      <p>
        The graph as it was is here, as Markdown:{' '}
        <code className="break-all font-mono">{done.copy}</code>
      </p>
    </div>
  );
}

/**
 * Asks whether to start again from the graph that `device` holds, for a device
 * that the others have left behind, does it, and says what came of it. The page
 * can't be used meanwhile: an edit to the graph being replaced would be lost.
 */
export function Rejoin({
  device,
  onClose,
}: Readonly<{ device: string; onClose: () => void }>) {
  const graph = useGraph();
  const [working, setWorking] = useState(false);
  const [done, setDone] = useState<Rejoined | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const heading = useId();

  // Once it is done there is nothing to go back to but the old graph.
  const leave = () => {
    if (done) {
      startOver();
    } else if (!working) {
      onClose();
    }
  };
  useBack(true, leave);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        leave();
      }
    };
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('keydown', onKey);
    };
  });

  const start = async () => {
    setWorking(true);
    setFailure(null);
    try {
      await graph.flush();
      const backend = await chooseBackend();
      setDone((await backend.rejoin?.(device)) ?? null);
    } catch (error) {
      setFailure(String(error instanceof Error ? error.message : error));
    }
    setWorking(false);
  };

  // In the body, as the sync details it is opened from close behind it.
  return createPortal(
    <div className="fixed inset-0 z-(--z-overlay) flex items-start justify-center p-4 pt-[12vh]">
      <div aria-hidden="true" className="absolute inset-0 bg-scrim" />
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={heading}
        aria-busy={working}
        className="relative max-h-full w-full max-w-md overflow-y-auto rounded-lg border border-border bg-surface p-4 text-base shadow-overlay"
      >
        <h2 id={heading} className="mb-2 font-semibold">
          {done ? 'Started again' : 'Start again from the other device?'}
        </h2>
        {done ? (
          <Done done={done} />
        ) : (
          <div className="mb-3 space-y-2 text-sm text-ink-muted">
            <p>
              This device takes the other&rsquo;s graph, and adds what was
              changed here that the others never received.
            </p>
            <p>
              Some changes can&rsquo;t be carried over, such as text typed into
              a block the others have since deleted. So a copy of the graph as
              it is now is kept on this device first, as Markdown.
            </p>
          </div>
        )}
        {failure && (
          <ErrorLine className="mb-3 text-sm">
            Nothing was changed: {failure}
          </ErrorLine>
        )}
        <div className="flex justify-end gap-2">
          {done ? (
            <Button autoFocus onClick={startOver}>
              Continue
            </Button>
          ) : (
            <>
              <Button autoFocus disabled={working} onClick={onClose}>
                Cancel
              </Button>
              <Button disabled={working} onClick={() => void start()}>
                {working ? 'Starting again…' : 'Start again'}
              </Button>
            </>
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}
