'use client';

import Link from 'next/link';

import { count, nodeName, time } from './audit';
import { Region, Skeleton } from './boundary';
import { useView } from './use-view';
import { iconButtonClass, paneHeading } from './ui';

import type { EntityId } from '@/lib/model';

import { useRead } from '@/lib/use-graph';

function History({ id }: Readonly<{ id: EntityId }>) {
  const log = useRead((g) => g.audit());
  const row = log.entities.find((e) => e.id === id);
  const events = log.events.filter((e) => e.entities.some((r) => r.id === id));
  const names = new Map(log.nodes.map((n) => [n.node, nodeName(n)]));
  const dropped = log.nodes.reduce((n, node) => n + node.droppedOps, 0);
  // The log lists only the newest changes, so an entity's older ones may be
  // retained and still not be here.
  const cut = log.events.length < log.eventsTotal;
  return (
    <div className="space-y-2 p-3 text-sm">
      <p role="status" className="text-ink-secondary">
        {log.compacted
          ? `History has been compacted: ${count(dropped, 'earlier operation has', 'earlier operations have')} been dropped, so older edits may be missing.`
          : 'History has not been compacted: every change is kept.'}
      </p>
      {row ? (
        <p>
          {count(row.edits, 'edit', 'edits')} by{' '}
          {row.nodes.map((n) => names.get(n) ?? n).join(', ') || 'no node'},
          last {time(row.last)}. {count(row.commitsKept, 'commit', 'commits')}{' '}
          kept.
        </p>
      ) : (
        <p>No retained edits to this entity.</p>
      )}
      {events.length > 0 ? (
        <ul>
          {events.map((event) => (
            <li
              key={`${event.node}:${event.counter}`}
              className="border-b border-border py-1 coarse:py-3"
            >
              <span className="text-ink-secondary">{time(event.at)}</span>{' '}
              {names.get(event.node) ?? event.node}
              {event.structure ? ', with blocks created, moved or deleted' : ''}
            </li>
          ))}
        </ul>
      ) : null}
      {cut ? (
        <p className="text-ink-secondary">
          Only changes to the graph among the newest {log.events.length} of{' '}
          {log.eventsTotal} retained are searched, so older edits to this entity
          may be missing.
        </p>
      ) : null}
    </div>
  );
}

/**
 * The right pane's audit log of the main entity (`View.entityHistory`): the
 * Audit log page's rows for it. The header sits outside the region that
 * suspends so it can always be closed.
 */
export function EntityHistory({ id }: Readonly<{ id: EntityId }>) {
  const view = useView();
  return (
    <section
      aria-label="Entity history"
      className="mx-3 mb-3 rounded-lg border border-border bg-surface"
    >
      <header className="flex items-center gap-1 px-3 py-0.5">
        <h2 className={`${paneHeading} min-w-0 flex-1`}>Entity history</h2>
        <Link
          href={view.toggleEntityHistory()}
          className={iconButtonClass}
          aria-label="Close entity history"
        >
          ✕
        </Link>
      </header>
      <div className="max-h-96 overflow-y-auto border-t border-border">
        <Region
          pending={<Skeleton className="m-3 h-24" />}
          failed={(error) => (
            <p className="p-3 text-sm">
              The history could not be read: {error.message}
            </p>
          )}
        >
          <History id={id} />
        </Region>
      </div>
    </section>
  );
}
