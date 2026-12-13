'use client';

import { useId } from 'react';

import { sectionTitle } from './ui';

import {
  chooseDayFormat,
  DEFAULT_DAY_FORMAT,
  formatDay,
  useDayFormat,
} from '@/lib/day-format';

/** A day to show the format on: one whose weekday, ordinal and month differ. */
const EXAMPLE = '2026-12-13';

/**
 * How a journal's day is written where it is a title, such as the heading of
 * its page and its place in a list of references. The journal is still called
 * by its day, `2026-12-13`, and links to it still say that. The format is
 * this device's own, so it is drawn wherever Settings is.
 */
export function DayFormat() {
  const format = useDayFormat();
  const id = useId();
  return (
    <section aria-labelledby="settings-day-format" className="mb-8">
      <h2 id="settings-day-format" className={sectionTitle}>
        Journal titles
      </h2>
      <label htmlFor={id} className="mb-1 block text-ink-secondary">
        Day format
      </label>
      <input
        id={id}
        value={format}
        spellCheck={false}
        className="w-full rounded border border-border bg-transparent px-2 py-1"
        onChange={(e) => {
          chooseDayFormat(e.target.value);
        }}
      />
      <p className="mt-1 text-sm text-ink-secondary">
        The 13th of December 2026 would read{' '}
        <strong>{formatDay(EXAMPLE, format)}</strong>. Use dddd or ddd for the
        weekday, Do, DD or D for the day, MMMM, MMM, MM or M for the month and
        YYYY for the year; [square brackets] are kept as written. Empty goes
        back to {DEFAULT_DAY_FORMAT}.
      </p>
    </section>
  );
}
