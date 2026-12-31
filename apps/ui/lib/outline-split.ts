import { smallestEdit } from './smallest-edit';

import type { Block } from './model';

/** A block being split that the store hasn't been given yet, as the page
 * draws it in the meantime. */
export interface Split {
  id: string;
  at: number;
  /** What the page calls the new block until the store has made it. */
  name: string;
  /** What the split block is left with, and what the new one starts with. */
  head: string;
  tail: string;
  /** Whether the new block is an empty one above, as Enter at the start of a
   * block with text makes. */
  above: boolean;
}

/** How `text` divides at `at`. */
export function guessSplit(
  id: string,
  text: string,
  at: number,
  name: string,
): Split {
  const above = at === 0 && text !== '';
  return {
    id,
    at,
    name,
    head: above ? text : text.slice(0, at),
    tail: above ? '' : text.slice(at),
    above,
  };
}

/**
 * Where to split a block whose text is now `text`, which needn't be quite what
 * was guessed when the caret was placed: the store leaves an `##id` line with
 * its block, so a later split of a guessed block can find it gone from there.
 */
export function splitAt({ at, head, tail }: Split, text: string): number {
  const { from, to, insert } = smallestEdit(head + tail, text);
  return at >= to
    ? at + insert.length - (to - from)
    : Math.min(at, from + insert.length);
}

/**
 * The outline as it will be once the store has split the block, which is
 * `blocks` itself if the block isn't in it. It is where the store's own split
 * puts things, and the text cut where the caret was: where the store knows
 * better (an `##id` line stays with its block), its answer replaces this.
 */
export function splitOutline(
  blocks: Block[],
  split: Split,
  is: (block: Block) => boolean,
): Block[] {
  const at = blocks.findIndex((block) => is(block));
  if (at === -1) {
    let changed = false;
    const out = blocks.map((block) => {
      const children = splitOutline(block.children, split, is);
      if (children === block.children) {
        return block;
      }
      changed = true;
      return { ...block, children };
    });
    return changed ? out : blocks;
  }
  const block = blocks[at]!;
  const made: Block = {
    id: split.name,
    text: split.tail,
    properties: split.above
      ? []
      : block.properties
          .filter((p) => p.start >= split.at)
          .map((p) => ({
            ...p,
            start: p.start - split.at,
            end: p.end - split.at,
          })),
    blob: null,
    propertiesBlock: false,
    partial: false,
    cut: false,
    children: [],
  };
  if (split.above) {
    // The block keeps all it had, and what is typed in it goes on showing.
    return blocks
      .with(at, { ...block, text: split.head })
      .toSpliced(block.propertiesBlock ? at + 1 : at, 0, made);
  }
  const kept: Block = {
    ...block,
    text: split.head,
    properties: block.properties.filter((p) => p.end <= split.at),
  };
  return block.children.length > 0
    ? blocks.with(at, { ...kept, children: [made, ...block.children] })
    : blocks.toSpliced(at, 1, kept, made);
}
