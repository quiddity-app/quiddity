import type { Block } from './model';

/** A merge the store hasn't been given yet, as the page draws it in the
 * meantime. */
export interface Merge {
  id: string;
  into: string;
  /** Where the two texts join, which is where the caret goes. */
  at: number;
  text: string;
}

/** A line a properties block reads, which text run on from its end would
 * change: a property, a `##` line or tags. */
const PROPERTIES_LINE = /^(?:##|#[^\s#]|[^:]+::(?:\s|$))/;
const ID_LINE = /^##id\(/m;

function inReadingOrder(blocks: Block[]): Block[] {
  return blocks.flatMap((block) => [block, ...inReadingOrder(block.children)]);
}

/**
 * What merging a block into the one before it will make, as the store does it.
 * `'nothing'` if the store would refuse, and `'unsure'` if the outline as
 * drawn doesn't say enough to know, so that the store has to be asked.
 */
export function guessMerge(
  blocks: Block[],
  is: (block: Block) => boolean,
  textOf: (block: Block) => string,
): Merge | 'nothing' | 'unsure' {
  const order = inReadingOrder(blocks);
  const here = order.findIndex((block) => is(block));
  const block = order[here];
  if (!block || block.cut || block.partial || block.blob) {
    return 'unsure';
  }
  if (block.children.length > 0) {
    return 'nothing';
  }
  const before = order[here - 1];
  if (!before) {
    return 'nothing';
  }
  // Blocks that aren't shown may come between.
  if (before.cut || before.partial) {
    return 'unsure';
  }
  const start = textOf(before);
  const end = textOf(block);
  // Only one of them can keep its ID, and the store says which can't merge.
  if (ID_LINE.test(start) && ID_LINE.test(end)) {
    return 'unsure';
  }
  const onItsOwnLine =
    end !== '' &&
    PROPERTIES_LINE.test(start.slice(start.lastIndexOf('\n') + 1));
  const joined = `${start}${onItsOwnLine ? '\n' : ''}`;
  return {
    id: block.id,
    into: before.id,
    at: joined.length,
    text: `${joined}${end}`,
  };
}

/**
 * The outline without the merged block and with its text on the end of the one
 * before, which is `blocks` itself if neither is in it. `text` is that block's
 * text now.
 */
export function mergeOutline(
  blocks: Block[],
  merge: Merge,
  text: string,
  { gone, into }: Record<'gone' | 'into', (block: Block) => boolean>,
): Block[] {
  const merged = inReadingOrder(blocks).find((block) => gone(block));
  const moved = (merged?.properties ?? []).map((p) => ({
    ...p,
    start: p.start + merge.at,
    end: p.end + merge.at,
  }));
  const draw = (list: Block[]): Block[] => {
    let changed = false;
    const out = list.flatMap((block) => {
      if (gone(block)) {
        changed = true;
        return [];
      }
      const children = draw(block.children);
      if (!into(block) && children === block.children) {
        return [block];
      }
      changed = true;
      return [
        into(block)
          ? {
              ...block,
              text,
              properties: [...block.properties, ...moved],
              children,
            }
          : { ...block, children },
      ];
    });
    return changed ? out : list;
  };
  return draw(blocks);
}
