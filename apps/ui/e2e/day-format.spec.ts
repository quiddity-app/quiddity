import { expect, test } from '@playwright/test';

import { DEFAULT_DAY_FORMAT, formatDay, ordinal } from '../lib/day-format';

test('the default reads as a weekday, an ordinal day, a month and a year', () => {
  expect(formatDay('2026-12-13', DEFAULT_DAY_FORMAT)).toBe(
    'Sunday, 13th December 2026',
  );
  expect(formatDay('2024-01-23', DEFAULT_DAY_FORMAT)).toBe(
    'Tuesday, 23rd January 2024',
  );
});

test('ordinals take their suffix from the last digit, except in the teens', () => {
  expect(
    [1, 2, 3, 4, 11, 12, 13, 21, 22, 23, 30, 31].map((n) => ordinal(n)),
  ).toEqual([
    '1st',
    '2nd',
    '3rd',
    '4th',
    '11th',
    '12th',
    '13th',
    '21st',
    '22nd',
    '23rd',
    '30th',
    '31st',
  ]);
});

test('each token has its own spelling, and brackets keep their text', () => {
  expect(formatDay('2026-03-05', 'ddd D MMM YY')).toBe('Thu 5 Mar YY');
  expect(formatDay('2026-03-05', 'DD/MM/YYYY')).toBe('05/03/2026');
  expect(formatDay('2026-03-05', '[Day] D M')).toBe('Day 5 3');
});

test('what is not a real day is left alone', () => {
  expect(formatDay('2026-02-30', DEFAULT_DAY_FORMAT)).toBeNull();
  expect(formatDay('Project plan', DEFAULT_DAY_FORMAT)).toBeNull();
  expect(formatDay('2026-1-3', DEFAULT_DAY_FORMAT)).toBeNull();
});

test('a year before 100 is that year, not 19xx', () => {
  // 5 March 0099 was a Thursday in the proleptic Gregorian calendar.
  expect(formatDay('0099-03-05', 'dddd YYYY')).toBe('Thursday 0099');
});
