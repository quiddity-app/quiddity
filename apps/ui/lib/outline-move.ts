import type { Block } from './model';

/** How blocks are moved in the outline. */
export type Move = 'indent' | 'outdent' | 'up' | 'down';

/** What drawing a move comes to: the outline once the store has made it,
 * `'nothing'` if the store would refuse, or `'unsure'` if the outline as drawn
 * doesn't say. */
type Guess = Block[] | 'nothing' | 'unsure';

/** Whether a list is an entity's own blocks or the children of one. */
type Depth = 'top' | 'nested';

interface Chosen {
  is: (block: Block) => boolean;
  /** How many blocks were chosen, those inside one another included. */
  count: number;
}

function chosenIn(blocks: Block[], is: Chosen['is']): number {
  return blocks.reduce(
    (count, block) =>
      count + (is(block) ? 1 : 0) + chosenIn(block.children, is),
    0,
  );
}

/** Moves the run of siblings starting at `from` within its own list. */
function moveRun(
  blocks: Block[],
  move: Exclude<Move, 'outdent'>,
  from: number,
  length: number,
  depth: Depth,
): Guess {
  const run = blocks.slice(from, from + length);
  const before = blocks[from - 1];
  const after = blocks[from + length];
  if (move === 'indent') {
    if (!before) {
      return 'nothing';
    }
    // They go after children that may not all be shown.
    if (before.cut || before.partial) {
      return 'unsure';
    }
    return blocks.toSpliced(from - 1, length + 1, {
      ...before,
      children: [...before.children, ...run],
    });
  }
  const beyond = move === 'up' ? before : after;
  if (!beyond) {
    // Past the end of a parent's children they move into the next parent,
    // which is the store's business; at the top there is nowhere to go.
    return depth === 'top' ? 'nothing' : 'unsure';
  }
  // An entity's first block may be its properties block, which stays first:
  // it is neither moved nor passed.
  if (depth === 'top' && (move === 'up' ? from === 1 : from === 0)) {
    return 'unsure';
  }
  return move === 'up'
    ? blocks.toSpliced(from - 1, length + 1, ...run, beyond)
    : blocks.toSpliced(from, length + 1, beyond, ...run);
}

/** The chosen siblings starting at `from`, or `'unsure'` if they and their
 * children aren't all that was chosen. */
function runFrom(
  blocks: Block[],
  from: number,
  chosen: Chosen,
): Block[] | 'unsure' {
  let to = from + 1;
  while (to < blocks.length && chosen.is(blocks[to]!)) {
    to += 1;
  }
  const run = blocks.slice(from, to);
  return chosenIn(run, chosen.is) === chosen.count ? run : 'unsure';
}

/** Draws a move of a run of siblings that starts at `from` in this list. */
function moveHere(
  blocks: Block[],
  move: Move,
  chosen: Chosen,
  from: number,
  depth: Depth,
): Guess {
  const run = runFrom(blocks, from, chosen);
  if (run === 'unsure') {
    return 'unsure';
  }
  if (move !== 'outdent') {
    return moveRun(blocks, move, from, run.length, depth);
  }
  // At the top there is nowhere further out. Further in, the parent's list is
  // the one that changes, which `moveBelow` sees to.
  return depth === 'top' ? 'nothing' : 'unsure';
}

/** Draws a move of blocks somewhere below `blocks[at]`, or `'unsure'`. */
function moveBelow(
  blocks: Block[],
  move: Move,
  chosen: Chosen,
  at: number,
): Guess {
  const block = blocks[at]!;
  const first = block.children.findIndex((inner) => chosen.is(inner));
  if (move === 'outdent' && first !== -1) {
    const run = runFrom(block.children, first, chosen);
    if (run === 'unsure') {
      return 'unsure';
    }
    const children = block.children.toSpliced(first, run.length);
    return blocks.toSpliced(at, 1, { ...block, children }, ...run);
  }
  const children = moveOutline(block.children, move, chosen, 'nested');
  if (children === 'nothing' || children === 'unsure') {
    return children;
  }
  // Siblings that aren't shown may be what they would pass.
  return (move === 'up' || move === 'down') && (block.cut || block.partial)
    ? 'unsure'
    : blocks.with(at, { ...block, children });
}

/**
 * The outline as it will be once the store has moved the chosen blocks, each
 * with its children. Only a run of siblings is drawn: anything else is
 * `'unsure'`.
 */
export function moveOutline(
  blocks: Block[],
  move: Move,
  chosen: Chosen,
  depth: Depth = 'top',
): Guess {
  const from = blocks.findIndex((block) => chosen.is(block));
  if (from !== -1) {
    return moveHere(blocks, move, chosen, from, depth);
  }
  for (const at of blocks.keys()) {
    const guess = moveBelow(blocks, move, chosen, at);
    if (guess !== 'unsure') {
      return guess;
    }
  }
  return 'unsure';
}

/** The outline without the chosen blocks and their children: the same list if
 * none of them is in it. */
export function pruneOutline(
  blocks: Block[],
  is: (block: Block) => boolean,
): Block[] {
  let changed = false;
  const kept = blocks.flatMap((block) => {
    if (is(block)) {
      changed = true;
      return [];
    }
    const children = pruneOutline(block.children, is);
    if (children === block.children) {
      return [block];
    }
    changed = true;
    return [{ ...block, children }];
  });
  return changed ? kept : blocks;
}
