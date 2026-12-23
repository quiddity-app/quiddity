import type { Facet } from './facet';

/** Pages by title or alias: fuzzy, so `QD` finds `Quiddity Design` (see `quiddity-view`'s search). */
export const titles: Facet = {
  id: 'titles',
  title: 'Pages',
  search: (query, graph, limit) => {
    const seen = new Set<string>();
    return graph
      .searchTitles(query, limit)
      .flatMap(({ entity, score, ranges, alias }) => {
        // An entity is a hit once for each of its names that matches. The
        // search offers a name once for each way to tell it from others of
        // its name, which choosing a page has no use for: the first is kept.
        const key = alias === null ? entity.id : `${entity.id}/${alias}`;
        if (seen.has(key)) {
          return [];
        }
        seen.add(key);
        return [
          {
            key,
            // The ranges are in the alias when it was what matched.
            label: alias ?? entity.title,
            detail: alias === null ? undefined : `Also called ${entity.title}`,
            ranges,
            score,
            target: { kind: 'entity' as const, id: entity.id },
          },
        ];
      });
  },
};
