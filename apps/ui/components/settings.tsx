'use client';

import Link from 'next/link';

import { DayFormat } from './day-format';
import { McpServer } from './mcp-server';
import { Button, linkClass, Page, pageTitle, sectionTitle } from './ui';
import { UpdateChannel } from './update-channel';

import { useCapabilities } from '@/lib/capabilities';
import { ABOUT_PATH, entrypoints } from '@/lib/nav';
import { checkForUpdateNow, useUpdates } from '@/lib/updates';

/** What each page behind Settings is for, by path. */
const purposes: Record<string, string> = {
  '/devices/': 'This device’s ID, and the devices it shares the graph with.',
  '/stats/': 'How many blocks, entities, links and the rest the graph holds.',
  '/virtual-entities/':
    'The names that are linked to but have no page, with how often.',
  '/audit/':
    'What the retained history says each device changed, and to which entity, and what compaction has dropped.',
  '/sync/': 'How this device stands with the others, and the network log.',
  '/check/': 'Whether what Quiddity derives from the graph agrees with it.',
  [ABOUT_PATH]: 'What Quiddity is built from, and each part’s licence.',
};

/** The pages under each heading, in the order the headings are drawn. */
const sections = [
  {
    id: 'settings-app',
    title: 'The app',
    pages: [
      ...entrypoints.filter((e) => e.in === 'settings'),
      { title: 'About', href: ABOUT_PATH },
    ],
  },
  {
    id: 'settings-stats',
    title: 'Stats',
    pages: entrypoints.filter((e) => e.in === 'stats'),
  },
  {
    id: 'settings-debugging',
    title: 'Debugging',
    pages: entrypoints.filter((e) => e.in === 'debugging'),
  },
];

/**
 * The way to everything about the app itself rather than the graph: the one
 * place the More menu leads, so the menu doesn't grow a line for each such
 * page. Needs no graph, so like About it is drawn at export time.
 */
export function Settings() {
  return (
    <Page width="text">
      <h1 className={pageTitle}>Settings</h1>
      <UpdateChannel />
      <DayFormat />
      <McpServer />
      {sections.map(({ id, title, pages }) => (
        <section key={id} aria-labelledby={id} className="mb-8">
          <h2 id={id} className={sectionTitle}>
            {title}
          </h2>
          <ul>
            {pages.map(({ title, href }) => (
              <li key={href} className="border-b border-border py-2">
                <Link href={href} className={linkClass}>
                  {title}
                </Link>
                <p className="text-sm text-ink-secondary">{purposes[href]}</p>
              </li>
            ))}
            {id === 'settings-app' ? <CheckForUpdates /> : null}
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
