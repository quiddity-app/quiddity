'use client';

import { useEffect } from 'react';

import { EntityLink } from './entity-link';
import { useView } from './use-view';

import type { EntityId, EntityRef } from '@/lib/model';

import { useDisplayTitle } from '@/lib/day-format';
import { useGraph, useRead } from '@/lib/use-graph';

/** How long it is said for, if nothing is edited first. */
const SAID_FOR_MS = 15_000;

/** Whether the entity is drawn on the page, as a day in the journal is. */
function isDrawn(id: EntityId): boolean {
  return document.querySelector(`[data-entity="${CSS.escape(id)}"]`) !== null;
}

function Changed({ entity }: Readonly<{ entity: EntityRef }>) {
  const title = useDisplayTitle(entity.title);
  return (
    <EntityLink id={entity.id} className="text-ink underline">
      {title}
    </EntityLink>
  );
}

/**
 * Says what an undo or redo changed when it isn't showing. Undo is the whole
 * graph's, so it can reach an edit made on a page left long ago, which would
 * otherwise change with nothing to see. What is showing says so itself.
 */
export function StepNotice() {
  const graph = useGraph();
  const { main, open } = useView();
  const step = useRead((g) => g.lastStep());
  useEffect(() => {
    if (!step) {
      return;
    }
    const timer = setTimeout(() => graph.forgetStep(), SAID_FOR_MS);
    return () => clearTimeout(timer);
  }, [graph, step]);
  const [first, ...others] = step?.entities ?? [];
  // What has just been gone to isn't drawn yet, but is about to be.
  const isShowing = ({ id }: EntityRef) =>
    id === main || open.includes(id) || isDrawn(id);
  if (!step || !first || [first, ...others].some((e) => isShowing(e))) {
    return null;
  }
  return (
    <span
      role="status"
      className="max-w-80 truncate text-sm text-ink-secondary"
    >
      {step.kind === 'undo' ? 'Undid' : 'Redid'} a change to{' '}
      <Changed entity={first} />
      {others.length > 0 && ` and ${others.length} more`}
    </span>
  );
}
