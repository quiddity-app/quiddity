import { useSyncExternalStore } from 'react';

/*
 * How a journal's day is written where it is a title. Only the drawing
 * changes: the journal is still called `2026-10-25` in the graph, links
 * still reach it by that, and so does search. The format is this device's
 * own setting, kept in `localStorage` like the update channel.
 */

/** "Sunday, 13th December 2026". */
export const DEFAULT_DAY_FORMAT = 'dddd, Do MMMM YYYY';

const KEY = 'quiddity.day-format';

const WEEKDAYS = [
  'Sunday',
  'Monday',
  'Tuesday',
  'Wednesday',
  'Thursday',
  'Friday',
  'Saturday',
];
const MONTHS = [
  'January',
  'February',
  'March',
  'April',
  'May',
  'June',
  'July',
  'August',
  'September',
  'October',
  'November',
  'December',
];

const pad = (n: number, width = 2) => String(n).padStart(width, '0');

/** 1st, 2nd, 3rd, 4th, 11th, 12th, 13th, 21st, 22nd... */
export function ordinal(n: number): string {
  const teens = n % 100 >= 11 && n % 100 <= 13;
  const suffix = teens ? 'th' : ({ 1: 'st', 2: 'nd', 3: 'rd' }[n % 10] ?? 'th');
  return `${n}${suffix}`;
}

/** What a day looks like in the format: `[text]` is kept as written. */
const token = /\[([^\]]*)\]|dddd|ddd|Do|DD|D|MMMM|MMM|MM|M|YYYY/g;

/** A day written `YYYY-MM-DD`, as a real day: not `2026-02-30`. */
const iso = /^(\d{4})-(\d{2})-(\d{2})$/;

/** The day `YYYY-MM-DD` written in `format`, or null if it isn't a day. */
export function formatDay(day: string, format: string): string | null {
  const parts = iso.exec(day);
  if (parts === null) {
    return null;
  }
  const [year, month, date] = [parts[1], parts[2], parts[3]].map(Number) as [
    number,
    number,
    number,
  ];
  // `Date.UTC` reads a year below 100 as 19xx, so the year is set apart.
  const utc = new Date(0);
  utc.setUTCFullYear(year, month - 1, date);
  if (utc.getUTCMonth() !== month - 1 || utc.getUTCDate() !== date) {
    return null;
  }
  const weekday = WEEKDAYS[utc.getUTCDay()] ?? '';
  const named = MONTHS[month - 1] ?? '';
  return format.replaceAll(token, (match, literal: string | undefined) => {
    switch (match) {
      case 'dddd': {
        return weekday;
      }
      case 'ddd': {
        return weekday.slice(0, 3);
      }
      case 'Do': {
        return ordinal(date);
      }
      case 'DD': {
        return pad(date);
      }
      case 'D': {
        return String(date);
      }
      case 'MMMM': {
        return named;
      }
      case 'MMM': {
        return named.slice(0, 3);
      }
      case 'MM': {
        return pad(month);
      }
      case 'M': {
        return String(month);
      }
      case 'YYYY': {
        return pad(year, 4);
      }
      default: {
        return literal ?? match;
      }
    }
  });
}

/** The format this device chose, or the default. */
export function chosenDayFormat(): string {
  try {
    const stored = localStorage.getItem(KEY);
    return stored !== null && stored.trim() !== ''
      ? stored
      : DEFAULT_DAY_FORMAT;
  } catch (error) {
    console.info("Couldn't read the day format", error);
    return DEFAULT_DAY_FORMAT;
  }
}

const listeners = new Set<() => void>();

/** Keeps the choice, and redraws every title; an empty one is the default. */
export function chooseDayFormat(format: string): void {
  try {
    if (format.trim() === '') {
      localStorage.removeItem(KEY);
    } else {
      localStorage.setItem(KEY, format);
    }
  } catch (error) {
    console.info("Couldn't keep the day format", error);
  }
  for (const l of listeners) {
    l();
  }
}

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};

/** The format in use, which changes when it is chosen anew. */
export function useDayFormat(): string {
  return useSyncExternalStore(
    subscribe,
    chosenDayFormat,
    () => DEFAULT_DAY_FORMAT,
  );
}

/**
 * What to draw for an entity's title: a journal's day in the chosen format,
 * anything else as it is.
 */
export function useDisplayTitle(title: string): string {
  return formatDay(title, useDayFormat()) ?? title;
}
