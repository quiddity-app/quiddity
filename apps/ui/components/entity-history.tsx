'use client';

import Link from 'next/link';

import { count, nodeName, time } from './audit';
import { ShowEvent } from './block-changes';
import { Region, Skeleton } from './boundary';
import { useView } from './use-view';
import { iconButtonClass, paneHeading } from './ui';

import type { EntityId } from '@/lib/model';

import { useDeferredRead } from '@/lib/use-graph';

function History({ id }: Readonly<{ id: EntityId }>) {
  const log = useDeferredRead((g) => g.entityAudit(id), [id]);
  if (!log) {
    return <Skeleton className="m-3 h-4 w-1/2" />;
  }
  const row = log.entity;
  const names = new Map(log.nodes.map((n) => [n.node, nodeName(n)]));
  return (
    <div className="space-y-2 p-3 text-sm">
      <p role="status" className="text-ink-secondary">
        {log.compacted
          ? `History has been compacted: ${count(log.droppedOps, 'earlier operation has', 'earlier operations have')} been dropped, so older edits may be missing.`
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
      {log.events.length > 0 ? (
        <ul>
          {log.events.map((event) => (
            <li
              key={`${event.node}:${event.counter}:${event.ops}`}
              className="border-b border-border py-1 coarse:py-3"
            >
              <span className="text-ink-secondary">{time(event.at)}</span>{' '}
              {names.get(event.node) ?? event.node}
              {event.structure
                ? ', with blocks created, moved or deleted'
                : ''}{' '}
              <ShowEvent event={event} only={id} />
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

/**
 * The right pane's audit log of the main entity (`View.panes`): the
 * history of it that the graph retains (`Graph::entity_audit`). The header sits outside the region that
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
          href={view.togglePane('entity-history')}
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
          {/* Another entity shares changes with this one, but not what they did
              to it, so changes left open here aren't left open there. */}
          <History key={id} id={id} />
        </Region>
      </div>
    </section>
  );
}
