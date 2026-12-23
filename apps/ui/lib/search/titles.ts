import type { Facet } from './facet';

/** Pages by title or alias: fuzzy, so `QD` finds `Quiddity Design` (see `quiddity-view`'s search). */
export const titles: Facet = {
  id: 'titles',
  title: 'Pages',
  search: (query, graph, limit, ranking) => {
    const seen = new Set<string>();
    return graph
      .searchTitles(query, limit, ranking)
      .flatMap(({ entity, score, ranges, alias, qualifiers }) => {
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
            // What tells it from others of the name, or else they would look the same.
            detail:
              alias === null
                ? qualifiers || undefined
                : `Also called ${entity.title}`,
            ranges,
            score,
            target: { kind: 'entity' as const, id: entity.id },
          },
        ];
      });
  },
};
