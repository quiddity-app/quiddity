'use client';

import { useEffect } from 'react';

import { useRead } from '@/lib/use-graph';

/**
 * Says that what has been changed won't be kept, where nothing keeps it: a
 * published graph, or the UI run in a browser. Shown from the first change,
 * so that someone who came to read isn't told about writing, and from then on
 * the browser asks before the page is left.
 */
export function UnsavedNotice() {
  const losing = useRead((g) => g.losesEdits());
  useEffect(() => {
    if (!losing) {
      return;
    }
    const ask = (event: BeforeUnloadEvent) => {
      event.preventDefault();
    };
    window.addEventListener('beforeunload', ask);
    return () => window.removeEventListener('beforeunload', ask);
  }, [losing]);
  if (!losing) {
    return null;
  }
  return (
    <span
      role="note"
      title="This page has nowhere to keep a graph: what you change is lost when it is closed or loaded again. The app keeps it."
      className="text-sm text-ink-secondary"
    >
      Changes aren’t saved
    </span>
  );
}
