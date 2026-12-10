import type { Connections, EntityId } from './model';

type Edge = Connections['edges'][number];

/** Adds `value` to the set at `key`, making the set if there isn't one. */
function addTo(
  map: Map<EntityId, Set<EntityId>>,
  key: EntityId,
  value: EntityId,
) {
  const set = map.get(key) ?? new Set<EntityId>();
  set.add(value);
  map.set(key, set);
}

/** Each entity's neighbours, whichever way the edges point. */
function adjacency(edges: Edge[]): Map<EntityId, Set<EntityId>> {
  const adjacent = new Map<EntityId, Set<EntityId>>();
  for (const { source, target } of edges) {
    addTo(adjacent, source, target);
    addTo(adjacent, target, source);
  }
  return adjacent;
}

/** The entities two steps from `current` that aren't `current` or a neighbour. */
function secondDegree(
  current: EntityId,
  first: Set<EntityId>,
  adjacent: Map<EntityId, Set<EntityId>>,
): Set<EntityId> {
  const second = new Set<EntityId>();
  for (const n of first) {
    for (const m of adjacent.get(n) ?? []) {
      if (m !== current && !first.has(m)) {
        second.add(m);
      }
    }
  }
  return second;
}

/**
 * The neighbours each second-degree entity is tied to. A neighbour's link
 * from its properties block doesn't tie: a property says what the page has,
 * not what it is about, and `author:: [[Jane]]` on every book would bring
 * Jane in. Links the other way, from the far entity, always do.
 */
function ties(
  edges: Edge[],
  first: Set<EntityId>,
  second: Set<EntityId>,
): Map<EntityId, Set<EntityId>> {
  const tied = new Map<EntityId, Set<EntityId>>();
  for (const { source, target, written } of edges) {
    for (const [near, far] of [
      [source, target],
      [target, source],
    ] as const) {
      if (first.has(near) && second.has(far) && (written || near !== source)) {
        addTo(tied, far, near);
      }
    }
  }
  return tied;
}

/**
 * The part of the graph around one page: the page, its neighbours, and those
 * entities two steps away that touch two or more of those neighbours. A lone
 * second-degree entity is one more hanging off a neighbour, and the page would
 * drown in them; one that touches two neighbours is a link between them that
 * would otherwise be missing. Other second-degree entities don't count.
 * Links a neighbour makes from its properties block don't count towards the
 * two, though once an entity is kept every link between those drawn is.
 *
 * Like the graph view's defaults, **property links and journals are left out**,
 * so a date's page doesn't make every page that mentions it a neighbour. The
 * page itself stays even if it is a journal. Direction doesn't matter.
 */
export function pageGraph(all: Connections, current: EntityId): Connections {
  const nodes = all.nodes.filter((n) => n.id === current || !n.journal);
  const known = new Set(nodes.map((n) => n.id));
  if (!known.has(current)) {
    return { nodes: [], edges: [] };
  }

  const edges = all.edges.filter(
    (e) =>
      !e.weak &&
      e.source !== e.target &&
      known.has(e.source) &&
      known.has(e.target),
  );
  const adjacent = adjacency(edges);
  const first = adjacent.get(current) ?? new Set<EntityId>();
  const second = secondDegree(current, first, adjacent);

  const kept = new Set<EntityId>([current, ...first]);
  for (const [m, near] of ties(edges, first, second)) {
    if (near.size >= 2) {
      kept.add(m);
    }
  }

  return {
    nodes: nodes.filter((n) => kept.has(n.id)),
    edges: edges.filter((e) => kept.has(e.source) && kept.has(e.target)),
  };
}
