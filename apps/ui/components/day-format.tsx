'use client';

import { useId, useState, useSyncExternalStore } from 'react';

import { Spare } from './boundary';
import { sectionTitle } from './ui';

import {
  chooseDayFormat,
  DEFAULT_DAY_FORMAT,
  formatDay,
  useDayFormat,
} from '@/lib/day-format';
import { useGraph, useRead } from '@/lib/use-graph';

/** Nothing to subscribe to: whether this is the browser never changes. */
const noChanges = () => () => undefined;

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
  const inBrowser = useSyncExternalStore(
    noChanges,
    () => true,
    () => false,
  );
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
      {inBrowser && (
        <Spare fallback={<Aliases />}>
          <JournalAliases />
        </Spare>
      )}
    </section>
  );
}

/**
 * The formats as lines of text. What is typed is kept until the box is left,
 * since a blank line or a trailing space is dropped from what the graph keeps
 * and would be taken from under the cursor.
 */
function AliasFormats({
  id,
  formats,
  onChange,
}: {
  id: string;
  formats: readonly string[];
  /** Absent while there is no graph to keep them in. */
  onChange?: (formats: string[]) => void;
}) {
  const [typed, setTyped] = useState<string | null>(null);
  return (
    <textarea
      id={id}
      value={typed ?? formats.join('\n')}
      rows={3}
      spellCheck={false}
      disabled={!onChange}
      className="w-full rounded border border-border bg-transparent px-2 py-1"
      onChange={(e) => {
        setTyped(e.target.value);
      }}
      onBlur={() => {
        if (typed !== null) {
          onChange?.(typed.split('\n'));
          setTyped(null);
        }
      }}
    />
  );
}

/**
 * The other formats links may use. They are the graph's, so unlike the
 * title's format they wait for it, and aren't drawn when the site is built,
 * which has no graph: the rest of the page doesn't wait.
 */
function JournalAliases() {
  const graph = useGraph();
  const aliases = useRead((g) => g.journalAliases());
  return (
    <Aliases
      formats={aliases}
      onChange={(formats) => {
        graph.setJournalAliases(formats);
      }}
    />
  );
}

/** The box and what it is for, drawn disabled until the graph is there, so that
 * what is below it doesn't move when it arrives. */
function Aliases({
  formats = [],
  onChange,
}: Readonly<{
  formats?: readonly string[];
  onChange?: (formats: string[]) => void;
}>) {
  const id = useId();
  return (
    <>
      <label htmlFor={id} className="mt-4 mb-1 block text-ink-secondary">
        Other formats links may use
      </label>
      <AliasFormats id={id} formats={formats} onChange={onChange} />
      <p className="mt-1 text-sm text-ink-secondary">
        One format to a line, kept in the graph so every device has them. Every
        journal answers to a link written in any of them, as if each were an
        alias, so links from other software reach the right day: with{' '}
        <strong>DD/MM/YYYY</strong> here,{' '}
        <strong>[[{formatDay(EXAMPLE, 'DD/MM/YYYY')}]]</strong> is the page for
        the 13th of December 2026. A name that something else already has, or
        that more than one day would write, is left alone. It leads only to a
        journal that exists.
      </p>
    </>
  );
}
