'use client';

import { useEffect, useRef, useState } from 'react';

import { Region, Skeleton } from './boundary';
import { EntityLink } from './entity-link';
import { EntityBody } from './entity-view';
import { ErrorLine, Page, pageTitle, sectionTitle } from './ui';

import type { EntityRef } from '@/lib/model';

import { useDisplayTitle } from '@/lib/day-format';
import { useGraph, useRead } from '@/lib/use-graph';

const PAGE = 5;

function Day({ day }: Readonly<{ day: EntityRef }>) {
  const title = useDisplayTitle(day.title);
  return (
    <section className="py-4">
      <h2 className={sectionTitle}>
        <EntityLink id={day.id} className="hover:underline">
          {title}
        </EntityLink>
      </h2>
      {/* Each day loads on its own, so one slow or broken page holds up
          neither the days around it nor the top of the feed. */}
      <Region
        pending={<Skeleton className="h-4 w-1/2" />}
        failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
      >
        <EntityBody id={day.id} />
      </Region>
    </section>
  );
}

function Days() {
  const graph = useGraph();
  const days = useRead((g) => g.journals());
  // The app may have been left open since yesterday, so today's page is made
  // when the journals are opened, if it isn't there.
  useEffect(() => {
    graph.refreshToday();
  }, [graph]);
  const [shown, setShown] = useState(PAGE);
  const more = useRef<HTMLDivElement>(null);
  const hasMore = shown < days.length;

  // Reaching the end of what is shown adds the next few days.
  useEffect(() => {
    const el = more.current;
    if (!el) {
      return;
    }
    const watcher = new IntersectionObserver(
      ([entry]) => entry?.isIntersecting && setShown((n) => n + PAGE),
      { rootMargin: '400px' },
    );
    watcher.observe(el);
    return () => {
      watcher.disconnect();
    };
  }, [shown, hasMore]);

  return (
    <>
      {days.slice(0, shown).map((day) => (
        <Day key={day.id} day={day} />
      ))}
      {hasMore ? (
        // Only something to scroll to. A pulsing placeholder here would keep
        // animating, below the fold, for as long as the page was open.
        <div ref={more} className="h-12" />
      ) : (
        <p className="py-8 text-sm text-ink-muted">That's the lot.</p>
      )}
    </>
  );
}

/** The home page: today's journal, then scroll-back. */
export function JournalFeed() {
  return (
    <Page width="text">
      <h1 className={pageTitle}>Journals</h1>
      <Region
        pending={<Skeleton className="h-8 w-1/3" />}
        failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
      >
        <Days />
      </Region>
    </Page>
  );
}
