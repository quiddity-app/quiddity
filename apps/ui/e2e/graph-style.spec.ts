import { expect, test } from '@playwright/test';

import { linkStrength } from '../lib/graph-style';

test('the fewer end sets the slack by default, the greater end if asked', () => {
  // A hub of 10 linked to a leaf of 1.
  expect(linkStrength(1, 10, 1)).toBe(1);
  expect(linkStrength(1, 1, 10, 1, 'fewer')).toBe(1);
  expect(linkStrength(1, 10, 1, 1, 'greater')).toBeCloseTo(0.1);
  expect(linkStrength(1, 1, 10, 1, 'greater')).toBeCloseTo(0.1);
});

test('the two ends agree where they have as many links as each other', () => {
  expect(linkStrength(0.7, 4, 4, 1.5, 'greater')).toBe(
    linkStrength(0.7, 4, 4, 1.5, 'fewer'),
  );
});

test('an unlinked end does not make a link infinitely strong', () => {
  expect(linkStrength(1, 0, 0, 1, 'greater')).toBe(1);
});
