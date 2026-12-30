'use client';

import { useMemo } from 'react';

import Link from 'next/link';
import { usePathname } from 'next/navigation';

import { Region, Skeleton } from './boundary';
import { EntityLink } from './entity-link';
import { useView } from './use-view';
import { paneHeading } from './ui';

import type { EntityRef } from '@/lib/model';

import { useOffered } from '@/lib/capabilities';
import { entrypoints } from '@/lib/nav';
import { useRecents } from '@/lib/recents';
import { useDeferredRead, useRead } from '@/lib/use-graph';

function Section({
  title,
  children,
}: Readonly<{ title: string; children: React.ReactNode }>) {
  return (
    <section className="px-2 py-2">
      <h2 className={`px-2 pb-1 ${paneHeading}`}>{title}</h2>
      {children}
    </section>
  );
}

function Items({ items }: Readonly<{ items: EntityRef[] }>) {
  const { main } = useView();
  if (items.length === 0) {
    return <p className="px-2 text-sm text-ink-secondary">Nothing yet.</p>;
  }
  return (
    <ul>
      {items.map((item) => (
        <li key={item.id}>
          <EntityLink
            id={item.id}
            className={`block truncate rounded px-2 py-1 text-sm coarse:py-3 hover:bg-surface-hover ${
              item.id === main ? 'bg-surface-hover font-medium' : ''
            }`}
          >
            {item.title}
          </EntityLink>
        </li>
      ))}
    </ul>
  );
}

const listSkeleton = (
  <div className="space-y-2 px-2">
    <Skeleton className="h-4 w-3/4" />
    <Skeleton className="h-4 w-1/2" />
  </div>
);

function Favourites() {
  const favourites = useDeferredRead((g) => g.favourites(), []);
  return favourites ? <Items items={favourites} /> : listSkeleton;
}

function Entrypoints() {
  const pathname = usePathname();
  const { main } = useView();
  const offered = useOffered(entrypoints);
  return (
    <ul>
      {offered
        .filter((e) => e.in === 'sidebar')
        .map(({ title, href }) => {
          const here = !main && pathname.startsWith(href.slice(0, -1));
          return (
            <li key={href}>
              <Link
                href={href}
                className={`block truncate rounded px-2 py-1 text-sm coarse:py-3 hover:bg-surface-hover ${
                  here ? 'bg-surface-hover font-medium' : ''
                }`}
              >
                {title}
              </Link>
            </li>
          );
        })}
    </ul>
  );
}

/** Recents are kept on this device, so they can outlive what they point at
 * (an entity deleted, or whose creation was undone): only those still there are shown,
 * under their current names. */
function Recents() {
  const recents = useRecents(useRead((g) => g.graphId()));
  // Every entity's title, to look up a few: not what an edit waits for.
  const entities = useDeferredRead((g) => g.entities(), []);
  const names = useMemo(
    () => entities && new Map(entities.map((e) => [e.id, e.title])),
    [entities],
  );
  if (!names) {
    return listSkeleton;
  }
  const items = recents.flatMap((r) => {
    const title = names.get(r.id);
    return title === undefined ? [] : [{ id: r.id, title }];
  });
  return <Items items={items} />;
}

export function LeftSidebar() {
  const failed = () => (
    <p className="px-2 text-sm text-ink-secondary">Couldn't load.</p>
  );
  return (
    <nav aria-label="Navigation" className="overflow-y-auto">
      <Section title="Entrypoints">
        <Entrypoints />
      </Section>
      <Section title="Favourites">
        <Region pending={listSkeleton} failed={failed}>
          <Favourites />
        </Region>
      </Section>
      <Section title="Recents">
        <Region pending={listSkeleton} failed={failed}>
          <Recents />
        </Region>
      </Section>
    </nav>
  );
}
