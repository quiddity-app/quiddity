import type { Block } from './model';

/** Which way a block is moved in the outline. */
export type Level = 'indent' | 'outdent';

/**
 * The outline as it will be once the store has indented or outdented a block:
 * in, to the end of the children of the block before it, or out, to just after
 * its parent. `'nothing'` if the store would refuse, and `'unsure'` if the
 * outline as drawn doesn't say.
 */
export function moveOutline(
  blocks: Block[],
  level: Level,
  is: (block: Block) => boolean,
): Block[] | 'nothing' | 'unsure' {
  const here = blocks.findIndex((block) => is(block));
  if (here !== -1) {
    // At the top there is nowhere further out.
    if (level === 'outdent') {
      return 'nothing';
    }
    const before = blocks[here - 1];
    if (!before) {
      return 'nothing';
    }
    // It goes after children that may not all be shown.
    if (before.cut || before.partial) {
      return 'unsure';
    }
    return blocks.toSpliced(here - 1, 2, {
      ...before,
      children: [...before.children, blocks[here]!],
    });
  }
  for (const [at, block] of blocks.entries()) {
    const child = block.children.findIndex((inner) => is(inner));
    if (level === 'outdent' && child !== -1) {
      return blocks.toSpliced(
        at,
        1,
        { ...block, children: block.children.toSpliced(child, 1) },
        block.children[child]!,
      );
    }
    const children = moveOutline(block.children, level, is);
    if (children === 'nothing') {
      return 'nothing';
    }
    if (children !== 'unsure') {
      return blocks.with(at, { ...block, children });
    }
  }
  return 'unsure';
}
