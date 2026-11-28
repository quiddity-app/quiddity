import Link from 'next/link';

import { linkClass, Page, pageTitle, sectionTitle } from './ui';

import { ABOUT_PATH, entrypoints } from '@/lib/nav';

/** What each page behind Settings is for, by path. */
const purposes: Record<string, string> = {
  '/devices/': 'This device’s ID, and the devices it shares the graph with.',
  '/stats/': 'What the graph holds, and a check that it is consistent.',
  [ABOUT_PATH]: 'What Quiddity is built from, and each part’s licence.',
};

const pages = [
  ...entrypoints.filter((e) => e.in === 'settings'),
  { title: 'About', href: ABOUT_PATH },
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
      <p className="mb-8 text-ink-muted">There are no settings yet.</p>
      <section aria-labelledby="settings-app">
        <h2 id="settings-app" className={sectionTitle}>
          The app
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
        </ul>
      </section>
    </Page>
  );
}
