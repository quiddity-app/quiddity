// What the store has taken of the page's edits, for an outline whose watched
// answer is from before it did (`docs/Optimistic rendering.md`). The answer
// says which edits it includes, and the rest are drawn over it.

import type { Block } from './model';

/** A change made to an outline as drawn. */
export type Drawing = (blocks: Block[]) => Block[];

export class Unseen {
  private taken: { upto: number; draw: Drawing }[] = [];

  /** Keeps a change the store has taken, which includes the page's edits up to
   * number `upto`. Changes are kept in the order the store took them. */
  add(upto: number, draw: Drawing) {
    this.taken.push({ upto, draw });
  }

  /** `blocks`, from an answer including the edits up to `edits`, with what it
   * lacks drawn over it. */
  over(blocks: Block[], edits: number): Block[] {
    let drawn = blocks;
    for (const { upto, draw } of this.taken) {
      if (upto > edits) {
        drawn = draw(drawn);
      }
    }
    return drawn;
  }

  /** Drops what every answer still to be drawn over includes. */
  forget(edits: number) {
    this.taken = this.taken.filter(({ upto }) => upto > edits);
  }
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
