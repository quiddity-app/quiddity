import { expect, test } from '@playwright/test';

import { wordDiff, type Run } from '../lib/word-diff';

/** `=same +added -removed`, to be read at a glance. */
const shown = (runs: Run[]) =>
  runs.map(
    ({ kind, text }) =>
      `${{ same: '=', added: '+', removed: '-' }[kind]}${text}`,
  );

test('an edit is told in whole words', () => {
  expect(
    wordDiff('Local-first', 'Local-first and audited').map((r) => r.text),
  ).toEqual(['Local-first', ' and audited']);
  expect(shown(wordDiff('the cat sat', 'the dog sat'))).toEqual([
    '=the ',
    '-cat',
    '+dog',
    '= sat',
  ]);
  expect(
    shown(wordDiff('see [[Old name]] here', 'see [[New name]] there')),
  ).toEqual(['=see [[', '-Old', '+New', '= name]] ', '-here', '+there']);
  expect(shown(wordDiff('', 'made'))).toEqual(['+made']);
  expect(shown(wordDiff('café', 'cafés'))).toEqual(['-café', '+cafés']);
  expect(wordDiff('', '')).toEqual([]);
});

test('the runs spell both texts, however much was written', () => {
  const vocabulary = ['a', 'b', ' ', '\n', '👍🏽', '#', 'naïve', ' '];
  // A small generator of its own, so that a failure can be had again.
  let seed = 7;
  const next = (n: number) => {
    seed = (seed * 48_271) % 2_147_483_647;
    return seed % n;
  };
  const text = (length: number) =>
    Array.from({ length }, () => vocabulary[next(vocabulary.length)]).join('');
  const cases = Array.from({ length: 300 }, () => [
    text(next(12)),
    text(next(12)),
  ]);
  cases.push([text(4000), text(4000)]);
  for (const [from = '', to = ''] of cases) {
    const runs = wordDiff(from, to);
    const without = (kind: Run['kind']) =>
      runs
        .filter((r) => r.kind !== kind)
        .map((r) => r.text)
        .join('');
    expect(without('added')).toBe(from);
    expect(without('removed')).toBe(to);
  }
});
