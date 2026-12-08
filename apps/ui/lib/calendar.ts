/*
 * The arithmetic behind the journal picker (`components/journal-picker.tsx`):
 * days are `YYYY-MM-DD` strings, as the graph has them, and every sum is done
 * in UTC so that neither the time zone nor a change of clocks can move a day.
 */

/** A month, as the picker shows one. `month` counts from 0, as `Date` does. */
export interface Month {
  year: number;
  month: number;
}

/** The years the calendar goes to: days are written with four digits, and the arithmetic is wrong before the year 100. */
export const FIRST_YEAR = 1000;
export const LAST_YEAR = 9999;

/** Whether `n` months from `of` is a month the calendar can show. */
export function canShift(of: Month, n: number): boolean {
  const { year } = shiftMonth(of, n);
  return year >= FIRST_YEAR && year <= LAST_YEAR;
}

/** Monday first: the week as it is kept here. */
export const WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];

const pad = (n: number, width = 2) => String(n).padStart(width, '0');

const utc = (day: string): Date => {
  const [y, m, d] = day.split('-').map(Number);
  return new Date(Date.UTC(y ?? 1970, (m ?? 1) - 1, d ?? 1));
};

const written = (date: Date): string =>
  `${pad(date.getUTCFullYear(), 4)}-${pad(date.getUTCMonth() + 1)}-${pad(date.getUTCDate())}`;

/** The day `n` days after `day` (before it, if negative). */
export function addDays(day: string, n: number): string {
  const date = utc(day);
  date.setUTCDate(date.getUTCDate() + n);
  return written(date);
}

/**
 * The day `n` months after `day`, in the same place in the month, or its last
 * day where the month is shorter: a month on from the 31st of January is the
 * last of February, not March.
 */
export function addMonths(day: string, n: number): string {
  const date = utc(day);
  const wanted = date.getUTCDate();
  date.setUTCDate(1);
  date.setUTCMonth(date.getUTCMonth() + n);
  const last = new Date(
    Date.UTC(date.getUTCFullYear(), date.getUTCMonth() + 1, 0),
  ).getUTCDate();
  date.setUTCDate(Math.min(wanted, last));
  return written(date);
}

/** The month a day is in. */
export function monthOf(day: string): Month {
  const date = utc(day);
  return { year: date.getUTCFullYear(), month: date.getUTCMonth() };
}

/** The month `n` months after `of`. */
export function shiftMonth({ year, month }: Month, n: number): Month {
  const at = new Date(Date.UTC(year, month + n, 1));
  return { year: at.getUTCFullYear(), month: at.getUTCMonth() };
}

/** The first of a month, as a day. */
export function firstOf({ year, month }: Month): string {
  return written(new Date(Date.UTC(year, month, 1)));
}

/** Whether `day` is in `of`. */
export function inMonth(day: string, of: Month): boolean {
  const m = monthOf(day);
  return m.year === of.year && m.month === of.month;
}

/** A place in a week: a day, and whether it is in the month being shown. */
export interface Cell {
  day: string;
  inMonth: boolean;
}

/**
 * A month as weeks of seven, Monday first. The places before the first and
 * after the last day of the month are the days of the months either side,
 * marked as not in it, so every week is the same length and every place has a
 * day of its own to be known by.
 */
export function weeks(of: Month): Cell[][] {
  const first = firstOf(of);
  const lead = (new Date(`${first}T00:00:00Z`).getUTCDay() + 6) % 7;
  const length = new Date(Date.UTC(of.year, of.month + 1, 0)).getUTCDate();
  const total = Math.ceil((lead + length) / 7) * 7;
  const cells = Array.from({ length: total }, (_, i) => {
    const day = addDays(first, i - lead);
    return { day, inMonth: inMonth(day, of) };
  });
  return Array.from({ length: total / 7 }, (_, i) =>
    cells.slice(i * 7, i * 7 + 7),
  );
}

/** January to December, for choosing a month by name. */
export const MONTH_NAMES = Array.from({ length: 12 }, (_, month) =>
  new Intl.DateTimeFormat('en-GB', { month: 'long', timeZone: 'UTC' }).format(
    new Date(Date.UTC(2000, month, 1)),
  ),
);

const names = new Intl.DateTimeFormat('en-GB', {
  month: 'long',
  year: 'numeric',
  timeZone: 'UTC',
});

const longNames = new Intl.DateTimeFormat('en-GB', {
  day: 'numeric',
  month: 'long',
  year: 'numeric',
  timeZone: 'UTC',
});

/** "October 2026". */
export function monthName({ year, month }: Month): string {
  return names.format(new Date(Date.UTC(year, month, 1)));
}

/** "26 October 2026". */
export function longDay(day: string): string {
  return longNames.format(utc(day));
}
