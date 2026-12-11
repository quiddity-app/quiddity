'use client';

import { Button, pageTitle } from './ui';

/**
 * Stands in for a page that threw while rendering, in place of the framework's
 * "This page couldn't load", which says nothing about why. A start that fails
 * is cached by the page, so trying again means loading it afresh. The shell's
 * commands reject with plain strings, so `error` may not be an `Error`.
 */
export function FailurePage({ error }: Readonly<{ error: unknown }>) {
  return (
    <div className="p-8 pt-[max(2rem,env(safe-area-inset-top))] text-ink">
      <h1 className={pageTitle}>Something went wrong</h1>
      <p className="mb-4 font-mono text-sm break-words">
        {error instanceof Error ? error.message : String(error)}
      </p>
      <Button
        onClick={() => {
          window.location.reload();
        }}
      >
        Try again
      </Button>
    </div>
  );
}
