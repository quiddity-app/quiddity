'use client';

import { useEffect } from 'react';

import { Region, Skeleton } from './boundary';
import { EditableTitle } from './entity-title';
import { EntityBody } from './entity-view';
import { useFileDrop } from './file-drop';
import { EntityFlags, MetaSections } from './meta-sections';
import { References } from './references';
import { ErrorLine, Page, pageTitle } from './ui';

import type { EntityId } from '@/lib/model';

import { useRead, useWatch } from '@/lib/use-graph';
import { recordVisit } from '@/lib/recents';

function Visit({ id }: Readonly<{ id: EntityId }>) {
  const entity = useWatch({ read: 'entity', id });
  const graph = useRead((g) => g.graphId());
  const canonical = entity?.id;
  const title = entity?.title;
  useEffect(() => {
    if (canonical !== undefined && title !== undefined) {
      recordVisit(graph, { id: canonical, title });
    }
  }, [graph, canonical, title]);
  return null;
}

/** In place of an entity that can't be shown. Mostly it has been deleted: a
 * link kept elsewhere, or another device's doing while it was open. */
function Missing({ error }: Readonly<{ error: Error }>) {
  const gone = error.message.endsWith('is not an entity');
  return (
    <div role="alert">
      <h1 className="text-2xl font-semibold">
        {gone ? 'This isn’t here' : 'Couldn’t open this'}
      </h1>
      {gone ? (
        <p className="mt-2">
          It may have been deleted, on this device or another, or be in a
          different graph. If you have only just deleted it, undo brings it
          back.
        </p>
      ) : (
        <p className="mt-2 text-danger">{error.message}</p>
      )}
    </div>
  );
}

export function MainEntity({ id }: Readonly<{ id: EntityId }>) {
  const { handlers, problem } = useFileDrop(id);
  return (
    <Page width="text" {...handlers}>
      {problem && <ErrorLine className="mb-2">{problem}</ErrorLine>}
      {/* Keyed so navigating resets the boundary rather than keeping an error. */}
      <Region
        key={id}
        pending={
          <div className="space-y-3" role="status" aria-label="Loading">
            <Skeleton className="h-8 w-1/3" />
            <Skeleton className="h-4 w-full" />
            <Skeleton className="h-4 w-2/3" />
          </div>
        }
        failed={(error) => <Missing error={error} />}
      >
        <Visit id={id} />
        <h1 className={pageTitle}>
          <EditableTitle id={id} />
        </h1>
        <EntityFlags id={id} />
        <EntityBody id={id} />
        <MetaSections id={id} />
      </Region>
      <References id={id} />
    </Page>
  );
}
