import { expect, test } from '@playwright/test';

import { withSearch } from '../lib/searches';

test('a search made again moves to the front, and blank ones are not kept', () => {
  expect(withSearch(['b', 'a'], ' a ')).toEqual(['a', 'b']);
  expect(withSearch(['b', 'a'], '  ')).toEqual(['b', 'a']);
});

test('only the latest twenty are kept', () => {
  const twenty = Array.from({ length: 20 }, (_, i) => String(i));
  const next = withSearch(twenty, 'new');
  expect(next).toHaveLength(20);
  expect(next[0]).toBe('new');
  expect(next.at(-1)).toBe('18');
});
