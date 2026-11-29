import { expect, test } from '@playwright/test';

import {
  addDays,
  addMonths,
  firstOf,
  inMonth,
  longDay,
  monthName,
  monthOf,
  shiftMonth,
  weeks,
} from '../lib/calendar';

test('days are added across months, years and leap days', () => {
  expect(addDays('2026-10-31', 1)).toBe('2026-11-01');
  expect(addDays('2026-01-01', -1)).toBe('2025-12-31');
  expect(addDays('2028-02-28', 1)).toBe('2028-02-29');
  expect(addDays('2026-10-25', 7)).toBe('2026-11-01');
});

test('a month on keeps the place in the month, or the last day of a shorter one', () => {
  expect(addMonths('2026-10-15', 1)).toBe('2026-11-15');
  expect(addMonths('2026-01-31', 1)).toBe('2026-02-28');
  expect(addMonths('2028-01-31', 1)).toBe('2028-02-29');
  expect(addMonths('2026-03-31', -1)).toBe('2026-02-28');
  expect(addMonths('2026-12-10', 1)).toBe('2027-01-10');
  expect(addMonths('2026-01-10', -1)).toBe('2025-12-10');
});

test('months are found, shifted and compared', () => {
  expect(monthOf('2026-10-25')).toEqual({ year: 2026, month: 9 });
  expect(shiftMonth({ year: 2026, month: 11 }, 1)).toEqual({
    year: 2027,
    month: 0,
  });
  expect(shiftMonth({ year: 2026, month: 0 }, -1)).toEqual({
    year: 2025,
    month: 11,
  });
  expect(firstOf({ year: 2026, month: 9 })).toBe('2026-10-01');
  expect(inMonth('2026-10-31', { year: 2026, month: 9 })).toBe(true);
  expect(inMonth('2026-11-01', { year: 2026, month: 9 })).toBe(false);
  expect(inMonth('2025-10-15', { year: 2026, month: 9 })).toBe(false);
});

test('a month is weeks of seven that start on Monday', () => {
  // October 2026 starts on a Thursday, so the week begins in September.
  const october = weeks({ year: 2026, month: 9 });
  expect(october.every((week) => week.length === 7)).toBe(true);
  expect(october[0]?.map((c) => c.day)).toEqual([
    '2026-09-28',
    '2026-09-29',
    '2026-09-30',
    '2026-10-01',
    '2026-10-02',
    '2026-10-03',
    '2026-10-04',
  ]);
  expect(october[0]?.map((c) => c.inMonth)).toEqual([
    false,
    false,
    false,
    true,
    true,
    true,
    true,
  ]);
  expect(october.at(-1)?.[5]).toEqual({ day: '2026-10-31', inMonth: true });
  expect(october.flat().filter((c) => c.inMonth)).toHaveLength(31);
  // Every place has a day of its own, to be known by.
  const days = october.flat().map((c) => c.day);
  expect(new Set(days).size).toBe(days.length);
  // February 2027 starts on a Monday and ends on a Sunday: four whole weeks.
  const february = weeks({ year: 2027, month: 1 });
  expect(february).toHaveLength(4);
  expect(february.flat().every((c) => c.inMonth)).toBe(true);
});

test('names are as they are written in Britain, whatever the time zone', () => {
  expect(monthName({ year: 2026, month: 9 })).toBe('October 2026');
  expect(longDay('2026-10-26')).toBe('26 October 2026');
  expect(longDay('2026-01-01')).toBe('1 January 2026');
});
