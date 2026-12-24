/*
 * How one text became another, in words, for showing an edit
 * (`components/block-changes.tsx`). Loro records which characters were typed,
 * but a rewritten sentence is a scatter of those that nobody can read.
 */

export interface Run {
  kind: 'same' | 'added' | 'removed';
  text: string;
}

/** Above this many pairs of words to compare, what differs is shown whole. */
const MOST_PAIRS = 250_000;

/** Words, runs of space, and each other character by itself. */
const words = (text: string): string[] =>
  text.match(/[\p{L}\p{N}\p{M}_]+|\s+|[^\p{L}\p{N}\p{M}_\s]/gu) ?? [];

/** The runs of `from` and `to`, in order: without the added ones they spell
 * `from`, and without the removed ones `to`. */
export function wordDiff(from: string, to: string): Run[] {
  const [a, b] = [words(from), words(to)];
  let start = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) {
    start += 1;
  }
  let end = 0;
  while (
    end < a.length - start &&
    end < b.length - start &&
    a.at(-1 - end) === b.at(-1 - end)
  ) {
    end += 1;
  }
  const runs: Run[] = [];
  const add = (kind: Run['kind'], text: string) => {
    const last = runs.at(-1);
    if (last?.kind === kind) {
      last.text += text;
    } else if (text !== '') {
      runs.push({ kind, text });
    }
  };
  add('same', a.slice(0, start).join(''));
  for (const run of middle(
    a.slice(start, a.length - end),
    b.slice(start, b.length - end),
  )) {
    add(run.kind, run.text);
  }
  add('same', a.slice(a.length - end).join(''));
  return runs;
}

/** The longest run of words in common, and what is between them. */
function middle(a: string[], b: string[]): Run[] {
  if (a.length * b.length > MOST_PAIRS) {
    return [
      { kind: 'removed', text: a.join('') },
      { kind: 'added', text: b.join('') },
    ];
  }
  // `common[i][j]` is how many words `a` from `i` and `b` from `j` share.
  const common = Array.from(
    { length: a.length + 1 },
    () => new Uint32Array(b.length + 1),
  );
  const at = (i: number, j: number) => common[i]?.[j] ?? 0;
  for (let i = a.length - 1; i >= 0; i -= 1) {
    for (let j = b.length - 1; j >= 0; j -= 1) {
      common[i]![j] =
        a[i] === b[j]
          ? at(i + 1, j + 1) + 1
          : Math.max(at(i + 1, j), at(i, j + 1));
    }
  }
  const runs: Run[] = [];
  let [i, j] = [0, 0];
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      runs.push({ kind: 'same', text: a[i]! });
      i += 1;
      j += 1;
    } else if (
      j === b.length ||
      (i < a.length && at(i + 1, j) >= at(i, j + 1))
    ) {
      runs.push({ kind: 'removed', text: a[i]! });
      i += 1;
    } else {
      runs.push({ kind: 'added', text: b[j]! });
      j += 1;
    }
  }
  return runs;
}
