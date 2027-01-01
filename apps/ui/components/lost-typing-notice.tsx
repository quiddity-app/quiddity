'use client';

import { Button } from './ui';

import { useGraph, useRead } from '@/lib/use-graph';

/**
 * Keeps on screen what was typed in a block that another device deleted before
 * the store had it, so that it can be copied somewhere else.
 */
export function LostTypingNotice() {
  const graph = useGraph();
  const lost = useRead((g) => g.lostTyping());
  if (lost.length === 0) {
    return null;
  }
  return (
    <div
      role="alert"
      className="fixed inset-x-0 bottom-0 z-(--z-overlay) mx-auto max-h-[50dvh] max-w-md overflow-y-auto rounded-t border border-border bg-surface p-4 pb-[max(1rem,env(safe-area-inset-bottom))] text-sm shadow-overlay"
    >
      {lost.map((entry) => (
        <div key={entry.key} className="not-first:mt-4">
          <p className="text-danger">
            A block you were typing in was deleted on another device. It said:
          </p>
          <p className="my-2 whitespace-pre-wrap select-text">{entry.text}</p>
          <Button compact onClick={() => graph.dismissLostTyping(entry)}>
            Dismiss
          </Button>
        </div>
      ))}
    </div>
  );
}
