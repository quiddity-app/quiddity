'use client';

import {
  type ReactNode,
  useDeferredValue,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';

import { Region, Skeleton } from './boundary';
import { EntityLink } from './entity-link';
import { Button, ErrorLine, Input, linkClass, Page, pageTitle } from './ui';
import { WhatBreaks } from './what-breaks';
import { When } from './when';

import type { Summary } from '@/lib/model';

import { useDeferredRead, useGraph, useRead } from '@/lib/use-graph';

type Column = 'title' | 'tags' | 'words' | 'incoming' | 'created' | 'modified';

/** Rows drawn at first, and added each time the end of them is reached. A
 * large graph has thousands, and drawing them all makes every sort and every
 * edit wait on the browser's layout. */
const ROWS = 200;

const columns: { key: Column; label: string; numeric: boolean }[] = [
  { key: 'title', label: 'Title', numeric: false },
  { key: 'tags', label: 'Tags', numeric: false },
  { key: 'words', label: 'Words', numeric: true },
  { key: 'incoming', label: 'Incoming links', numeric: true },
  { key: 'created', label: 'Created', numeric: false },
  { key: 'modified', label: 'Last modified', numeric: false },
];

// For the tags, which the core doesn't order: the reader's locale, with
// numbers compared by value. Titles don't use it, since `Intl.Collator` can't
// be asked for the root locale (`und` falls back to the reader's own).
const collator = new Intl.Collator(undefined, { numeric: true });

function compare(
  column: Column,
  a: Summary,
  b: Summary,
  position: ReadonlyMap<string, number>,
): number {
  switch (column) {
    case 'title': {
      // The core lists entities in natural order, and that order is the
      // title order, so a title sort is the order the rows arrived in.
      return (position.get(a.id) ?? 0) - (position.get(b.id) ?? 0);
    }
    case 'tags': {
      return collator.compare(a.tags.join(' '), b.tags.join(' '));
    }
    case 'created':
    case 'modified': {
      return (a[column] ?? 0) - (b[column] ?? 0);
    }
    default: {
      return a[column] - b[column];
    }
  }
}

/** Whether a row has nothing to sort by in this column, so goes last. */
const unknown = (column: Column, row: Summary) =>
  (column === 'created' || column === 'modified') && row[column] === null;

/** The question before the chosen entities are deleted. */
function Confirmation({
  chosen,
  onDelete,
  onCancel,
}: Readonly<{
  chosen: readonly Summary[];
  onDelete: (ids: string[]) => void;
  onCancel: () => void;
}>) {
  // The table may be a moment behind, and asking about an entity that has
  // since gone is an error, so this asks only about those still there.
  const now = useRead((g) => g.summaries());
  const there = new Set(now.map((r) => r.id));
  const going = chosen.filter((r) => there.has(r.id));
  if (going.length === 0) {
    return null;
  }
  const ids = going.map((r) => r.id);
  return (
    <div
      role="alertdialog"
      aria-label="Confirm deletion"
      className="flex flex-wrap items-center gap-3"
    >
      <p>
        Delete{' '}
        {going.length === 1
          ? `“${going[0]?.title}”`
          : `${going.length} entities`}{' '}
        and everything in {going.length === 1 ? 'it' : 'them'}?{' '}
        <WhatBreaks ids={ids} />
      </p>
      <Button variant="danger" onClick={() => onDelete(ids)}>
        Delete
      </Button>
      <Button autoFocus onClick={onCancel}>
        Cancel
      </Button>
    </div>
  );
}

function List(props: Readonly<{ filter: string; journals: boolean }>) {
  const everything = useDeferredRead((g) => g.summaries(), []);
  return everything ? (
    <Listed everything={everything} {...props} />
  ) : (
    <Skeleton className="h-4 w-1/2" />
  );
}

function Listed({
  everything,
  filter,
  journals,
}: Readonly<{ everything: Summary[]; filter: string; journals: boolean }>) {
  // What is typed in the box goes in at once; the table catches up when React
  // has drawn that, and skips a stretch of typing it was too slow for.
  const needle = useDeferredValue(filter).trim().toLowerCase();
  // Selection only counts what is shown, so nothing is deleted out of sight.
  const rows = useMemo(
    () =>
      everything.filter(
        (r) =>
          (journals || !r.journal) && r.title.toLowerCase().includes(needle),
      ),
    [everything, journals, needle],
  );
  // Rows arrive by title, and the sort is stable, so ties stay in that order.
  const [sort, setSort] = useState<{ column: Column; descending: boolean }>({
    column: 'title',
    descending: false,
  });
  const position = useMemo(
    () => new Map(everything.map((r, i) => [r.id, i])),
    [everything],
  );
  const sorted = useMemo(
    () =>
      rows.toSorted((a, b) => {
        const gap =
          Number(unknown(sort.column, a)) - Number(unknown(sort.column, b));
        if (gap !== 0) {
          return gap;
        }
        const order = compare(sort.column, a, b, position);
        return sort.descending ? -order : order;
      }),
    [rows, sort, position],
  );
  const graph = useGraph();
  const [chosen, setChosen] = useState<ReadonlySet<string>>(new Set());
  const [confirming, setConfirming] = useState(false);
  const everyone = useRef<HTMLInputElement>(null);
  const [shown, setShown] = useState(ROWS);
  const more = useRef<HTMLDivElement>(null);
  // Rows can go without the user's say (an undo, a sync), so only those still
  // here count as selected.
  const selected = rows.filter((r) => chosen.has(r.id));
  const choose = (ids: Iterable<string>) => {
    setChosen(new Set(ids));
    // The question was about those entities, not whichever are chosen now.
    setConfirming(false);
  };
  const toggle = (id: string) =>
    choose(
      chosen.has(id)
        ? selected.filter((r) => r.id !== id).map((r) => r.id)
        : [...selected.map((r) => r.id), id],
    );
  const all = selected.length === rows.length;
  useEffect(() => {
    if (everyone.current) {
      everyone.current.indeterminate = selected.length > 0 && !all;
    }
  });
  const hasMore = shown < rows.length;
  useEffect(() => {
    const el = more.current;
    if (!el) {
      return;
    }
    const watcher = new IntersectionObserver(
      ([entry]) => entry?.isIntersecting && setShown((n) => n + ROWS),
      { rootMargin: '400px' },
    );
    watcher.observe(el);
    return () => watcher.disconnect();
  }, [shown, hasMore]);
  if (rows.length === 0) {
    return (
      <p>
        {everything.length === 0 ? 'Nothing here yet.' : 'Nothing matches.'}
      </p>
    );
  }
  const sortBy = (column: Column) => {
    setShown(ROWS);
    setSort((s) => ({
      column,
      descending: s.column === column && !s.descending,
    }));
  };
  const numeric = 'px-3 py-1 coarse:py-3 text-right tabular-nums';
  let toolbar: ReactNode = null;
  if (selected.length > 0 && confirming) {
    toolbar = (
      <Confirmation
        chosen={selected}
        onDelete={(ids) => {
          graph.deleteEntities(ids);
          choose([]);
        }}
        onCancel={() => setConfirming(false)}
      />
    );
  } else if (selected.length > 0) {
    toolbar = (
      <>
        <span>{selected.length} selected</span>
        <Button onClick={() => setConfirming(true)}>Delete…</Button>
      </>
    );
  }
  return (
    <>
      <div
        className="mb-3 flex min-h-8 items-center gap-3"
        role="toolbar"
        aria-label="Selected entities"
      >
        {toolbar}
      </div>
      <table className="w-full border-collapse text-left">
        <thead>
          <tr className="border-b border-border">
            <th scope="col" className="w-8 px-3 py-1 coarse:py-3">
              <input
                ref={everyone}
                type="checkbox"
                aria-label="Select all"
                checked={all}
                onChange={() => choose(all ? [] : rows.map((r) => r.id))}
              />
            </th>
            {columns.map((c) => {
              const active = sort.column === c.key;
              let ariaSort: 'ascending' | 'descending' | undefined;
              let arrow = '';
              if (active) {
                ariaSort = sort.descending ? 'descending' : 'ascending';
                arrow = sort.descending ? ' ↓' : ' ↑';
              }
              return (
                <th
                  key={c.key}
                  scope="col"
                  aria-sort={ariaSort}
                  className={`px-3 py-1 coarse:py-3 font-medium ${c.numeric ? 'text-right' : ''}`}
                >
                  <button
                    type="button"
                    onClick={() => sortBy(c.key)}
                    className="font-medium hover:underline"
                  >
                    {c.label}
                    <span aria-hidden="true">{arrow}</span>
                  </button>
                </th>
              );
            })}
          </tr>
        </thead>
        <tbody>
          {sorted.slice(0, shown).map((e) => (
            <tr key={e.id} className="border-b border-border">
              <td className="px-3 py-1 coarse:py-3">
                <input
                  type="checkbox"
                  aria-label={`Select ${e.title}`}
                  checked={chosen.has(e.id)}
                  onChange={() => toggle(e.id)}
                />
              </td>
              <th scope="row" className="px-3 py-1 coarse:py-3 font-normal">
                <EntityLink id={e.id} className={linkClass}>
                  {e.title}
                </EntityLink>
              </th>
              <td className="px-3 py-1 coarse:py-3 text-ink-secondary">
                {e.tags.map((t) => `#${t}`).join(' ')}
              </td>
              <td className={numeric}>{e.words}</td>
              <td className={numeric}>{e.incoming}</td>
              <td className="px-3 py-1 coarse:py-3 whitespace-nowrap">
                <When seconds={e.created} />
              </td>
              <td className="px-3 py-1 coarse:py-3 whitespace-nowrap">
                <When seconds={e.modified} />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      {hasMore ? <div ref={more} className="py-4" aria-hidden="true" /> : null}
    </>
  );
}

export function AllEntities() {
  const [filter, setFilter] = useState('');
  // Journals are a day each, so they swamp the list unless asked for.
  const [journals, setJournals] = useState(false);
  return (
    <Page width="table">
      <h1 className={pageTitle}>All entities</h1>
      <Region
        pending={<Skeleton className="h-4 w-1/2" />}
        failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
      >
        <form
          className="mb-6 flex flex-wrap items-center gap-x-4 gap-y-2"
          onSubmit={(e) => e.preventDefault()}
        >
          <Input
            type="search"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder="Filter"
            aria-label="Filter entities by title"
            className="min-w-0 flex-1"
          />
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              checked={!journals}
              onChange={(e) => setJournals(!e.target.checked)}
            />
            <span>Hide journals</span>
          </label>
        </form>
        <List filter={filter} journals={journals} />
      </Region>
    </Page>
  );
}
