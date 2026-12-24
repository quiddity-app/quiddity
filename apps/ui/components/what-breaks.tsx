'use client';

import { count } from './audit';

import type { EntityId } from '@/lib/model';

import { useRead } from '@/lib/use-graph';

/** What deleting `ids` does to them and to the rest of the graph, as the
 * question before a deletion says it. It says nothing of what isn't there to
 * break. */
export function WhatBreaks({ ids }: Readonly<{ ids: readonly EntityId[] }>) {
  const { entities, links, properties } = useRead((g) => g.dependents(ids));
  // A name that is only linked to is listed as an entity, but has nothing to
  // delete.
  const names = ids.length - entities;
  const one = entities === 1;
  return (
    <>
      {links > 0
        ? `${count(links, 'block elsewhere links', 'blocks elsewhere link')} to ${one ? 'it' : 'them'}: ${links === 1 ? 'that link' : 'those links'} will go nowhere. `
        : ''}
      {properties > 0
        ? `${count(properties, 'other entity uses', 'other entities use')} ${one ? 'it as a property' : 'them as properties'}, which will no longer be defined. `
        : ''}
      {entities > 0
        ? `${one ? 'It goes' : 'They go'} to the trash, and can be put back. `
        : ''}
      {names > 0
        ? `${count(names, 'name has no page, and stays', 'names have no page, and stay')} while anything links to ${names === 1 ? 'it' : 'them'}.`
        : ''}
    </>
  );
}
