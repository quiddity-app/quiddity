'use client';

import { useState } from 'react';

import { count } from './audit';
import { Region, Skeleton } from './boundary';
import { EntityLink } from './entity-link';
import { Button, ErrorLine, linkClass, Page, pageTitle } from './ui';
import { When } from './when';

import type { TrashItem } from '@/lib/model';

import { useDeferredRead, useGraph } from '@/lib/use-graph';

function List() {
  const graph = useGraph();
  const items = useDeferredRead((g) => g.trash(), []);
  // What "Delete for good" was asked about. Rows can go without the user's say
  // (an undo, a sync), so only those still here are asked about.
  const [asked, setAsked] = useState<ReadonlySet<string>>(new Set());
  const [restored, setRestored] = useState<TrashItem | null>(null);
  const asking = (items ?? []).filter((item) => asked.has(item.id));
  const [first] = asking;
  const ask = (chosen: readonly TrashItem[]) => {
    setAsked(new Set(chosen.map((item) => item.id)));
  };
  const back = graph.entities().find((e) => e.id === restored?.id);
  if (!items) {
    return <Skeleton className="h-4 w-1/2" />;
  }
  return (
    <>
      <p role="status" className="mb-3 empty:hidden">
        {back ? (
          <>
            Put back{' '}
            <EntityLink id={back.id} className={linkClass}>
              {back.title}
            </EntityLink>
            .
          </>
        ) : null}
      </p>
      {first ? (
        <div
          role="alertdialog"
          aria-label="Confirm deletion for good"
          className="mb-3 flex flex-wrap items-center gap-3"
        >
          <p>
            Delete{' '}
            {asking.length === 1
              ? `“${first.title}”`
              : `${asking.length} entities`}{' '}
            for good, on every device?{' '}
            {asking.some((item) => item.changed)
              ? `${count(asking.filter((item) => item.changed).length, 'has', 'have')} been changed since being deleted. `
              : ''}
            Once the app has closed, nothing brings{' '}
            {asking.length === 1 ? 'it' : 'them'} back.
          </p>
          <Button
            variant="danger"
            onClick={() => {
              graph.purgeEntities(asking.map((item) => item.id));
              ask([]);
            }}
          >
            Delete for good
          </Button>
          <Button autoFocus onClick={() => ask([])}>
            Cancel
          </Button>
        </div>
      ) : null}
      {items.length === 0 ? (
        <p>Nothing here. What you delete can be put back from here.</p>
      ) : (
        <>
          <ul className="mb-6">
            {items.map((item) => (
              <li
                key={item.id}
                className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-border py-2"
              >
                <div className="min-w-0 flex-1 basis-60">
                  <div className="break-words">{item.title}</div>
                  <div className="text-ink-secondary">
                    {item.rescued
                      ? 'Written on one device in something deleted on another. Found '
                      : 'Deleted '}
                    <When seconds={item.deleted} />
                    {item.changed ? '. Changed since on another device' : ''}
                  </div>
                </div>
                <Button
                  aria-label={`Put back ${item.title}`}
                  onClick={() => {
                    graph.restoreEntities([item.id]);
                    setRestored(item);
                  }}
                >
                  Put back
                </Button>
                <Button
                  aria-label={`Delete ${item.title} for good`}
                  onClick={() => ask([item])}
                >
                  Delete for good…
                </Button>
              </li>
            ))}
          </ul>
          <Button onClick={() => ask(items)}>Empty the trash…</Button>
        </>
      )}
    </>
  );
}

/** What has been deleted and can still be put back. */
export function Trash() {
  return (
    <Page width="text">
      <h1 className={pageTitle}>Trash</h1>
      <Region
        pending={<Skeleton className="h-4 w-1/2" />}
        failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
      >
        <List />
      </Region>
    </Page>
  );
}
