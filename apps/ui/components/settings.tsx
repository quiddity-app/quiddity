'use client';

import Link from 'next/link';

import { DayFormat } from './day-format';
import { McpServer } from './mcp-server';
import { RoundTrip } from './round-trip';
import { Button, linkClass, Page, pageTitle, sectionTitle } from './ui';
import { UpdateChannel } from './update-channel';

import { useCapabilities, useOffered } from '@/lib/capabilities';
import { pages } from '@/lib/nav';
import { checkForUpdateNow, useUpdates } from '@/lib/updates';

/** The headings the pages behind Settings are under, in the order they are drawn. */
const sections = [
  { id: 'settings-app', title: 'The app', holds: 'settings' },
  { id: 'settings-stats', title: 'Stats', holds: 'stats' },
  { id: 'settings-debugging', title: 'Debugging', holds: 'debugging' },
] as const;

/**
 * The way to everything about the app itself rather than the graph: the one
 * place the More menu leads, so the menu doesn't grow a line for each such
 * page. Needs no graph, so like About it is drawn at export time.
 */
export function Settings() {
  const offered = useOffered(pages);
  return (
    <Page width="text">
      <h1 className={pageTitle}>Settings</h1>
      <UpdateChannel />
      <DayFormat />
      <McpServer />
      {sections.map(({ id, title, holds }) => (
        <section key={id} aria-labelledby={id} className="mb-8">
          <h2 id={id} className={sectionTitle}>
            {title}
          </h2>
          <ul>
            {offered.map((page) =>
              page.in === holds ? (
                <li key={page.href} className="border-b border-border py-2">
                  <Link href={page.href} className={linkClass}>
                    {page.title}
                  </Link>
                  <p className="text-sm text-ink-secondary">{page.purpose}</p>
                </li>
              ) : null,
            )}
            {id === 'settings-app' ? <CheckForUpdates /> : null}
            {id === 'settings-debugging' ? <RoundTrip /> : null}
          </ul>
        </section>
      ))}
    </Page>
  );
}

/**
 * Asks for a new version. The desktop app only: it is drawn once the shell
 * has said it can update itself, and the notice in the header says what the
 * check found.
 */
function CheckForUpdates() {
  const { status } = useUpdates();
  if (!useCapabilities().has('updates')) {
    return null;
  }
  return (
    <li className="border-b border-border py-2">
      <Button
        disabled={status === 'checking'}
        onClick={() => {
          void checkForUpdateNow();
        }}
      >
        Check for Updates
      </Button>
      <p className="mt-1 text-sm text-ink-secondary">
        Looks for a newer version of the app.
      </p>
    </li>
  );
}
