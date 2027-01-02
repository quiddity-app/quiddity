// What the store has taken of the page's edits, for an outline whose watched
// answer is from before it did (`docs/Optimistic rendering.md`). The answer
// says which edits it includes, and the rest are drawn over it.

import type { Block, EntityId } from './model';

/** A change made to the outline of `entity` as drawn. */
export type Drawing = (blocks: Block[], entity: EntityId) => Block[];

export class Unseen {
  private taken: { upto: number; draw: Drawing }[] = [];

  /** Keeps a change the store has taken, which includes the page's edits up to
   * number `upto`. Changes are kept in the order the store took them. */
  add(upto: number, draw: Drawing) {
    this.taken.push({ upto, draw });
  }

  /** `blocks` of `entity`, from an answer including the edits up to `edits`,
   * with what it lacks drawn over it. */
  over(blocks: Block[], entity: EntityId, edits: number): Block[] {
    let drawn = blocks;
    for (const { upto, draw } of this.taken) {
      if (upto > edits) {
        drawn = draw(drawn, entity);
      }
    }
    return drawn;
  }

  /** Drops what every answer still to be drawn over includes. */
  forget(edits: number) {
    this.taken = this.taken.filter(({ upto }) => upto > edits);
  }
}

/** A new empty block among `parent`'s own, at `index` or else last. */
export function added(
  parent: EntityId,
  id: string,
  index: number | undefined,
): Drawing {
  const made: Block = {
    id,
    text: '',
    properties: [],
    blob: null,
    propertiesBlock: false,
    partial: false,
    cut: false,
    children: [],
  };
  return (blocks, entity) =>
    entity !== parent || blocks.some((block) => block.id === id)
      ? blocks
      : blocks.toSpliced(index ?? blocks.length, 0, made);
}

/**
 * The outline with a block's text replaced, which is `blocks` itself if the
 * block isn't in it or already says that. Properties are kept where the text
 * up to their end is as it was: the next answer reads the rest again.
 */
export function retype(
  blocks: Block[],
  is: (block: Block) => boolean,
  text: string,
): Block[] {
  let changed = false;
  const drawn = blocks.map((block) => {
    const children = retype(block.children, is, text);
    const retyped = is(block) && block.text !== text;
    if (!retyped && children === block.children) {
      return block;
    }
    changed = true;
    return retyped
      ? {
          ...block,
          text,
          properties: block.properties.filter(
            ({ end }) => text.slice(0, end) === block.text.slice(0, end),
          ),
          children,
        }
      : { ...block, children };
  });
  return changed ? drawn : blocks;
}
