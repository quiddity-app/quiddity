'use client';

import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type KeyboardEvent,
} from 'react';

import { useRouter } from 'next/navigation';

import { Region } from './boundary';
import { noteFollowed } from './home';
import { useBack } from './use-back';
import { useView } from './use-view';
import { Input, iconButtonClass } from './ui';

import {
  addDays,
  addMonths,
  canShift,
  firstOf,
  inMonth,
  longDay,
  type Month,
  MONTH_NAMES,
  monthName,
  monthOf,
  shiftMonth,
  WEEKDAYS,
  weeks,
} from '@/lib/calendar';
import { today } from '@/lib/graph';
import { journalRoom } from '@/lib/journal-room';
import { useGraph, useRead } from '@/lib/use-graph';

/**
 * Where the picker applies: a journal's day, or none on the journals page,
 * which is of no one day. Null elsewhere. A page that is a day not yet written
 * to (`~2026-12-25`) is a journal-to-be, and has one.
 */
function usePlace(): { selected: string | null } | null {
  const { main, path } = useView();
  const day = useRead((g) => (main ? g.journalDay(main) : null));
  if (main) {
    return day === null ? null : { selected: day };
  }
  return path === '/journals/' ? { selected: null } : null;
}

function Arrow({
  label,
  by,
  disabled,
  onMove,
  children,
}: Readonly<{
  label: string;
  by: number;
  disabled: boolean;
  onMove: (by: number) => void;
  children: string;
}>) {
  return (
    <button
      type="button"
      aria-label={label}
      disabled={disabled}
      className={iconButtonClass}
      onClick={() => {
        onMove(by);
      }}
    >
      {children}
    </button>
  );
}

/**
 * A month of days. A day with nothing written in it is dimmed, and can still be
 * chosen: choosing one makes its journal if there isn't one, and opens it.
 * Arrow keys move between days, a page at a time between months, as a grid
 * does: only one day is in the tab order.
 */
function Calendar({
  selected,
  onPicked,
}: Readonly<{ selected: string | null; onPicked?: () => void }>) {
  const graph = useGraph();
  const router = useRouter();
  const view = useView();
  const days = useRead((g) => g.journalDays());
  const withContent = useMemo(() => new Set(days), [days]);
  const now = today();
  const [month, setMonth] = useState(() => monthOf(selected ?? now));
  const [cursor, setCursor] = useState(selected ?? now);
  const grid = useRef<HTMLDivElement>(null);
  const moved = useRef(false);
  const id = useId();

  // The day that is in the tab order: the cursor, if it is in the month shown.
  const reachable = inMonth(cursor, month) ? cursor : firstOf(month);

  // Where an arrow key took the focus, once it has been drawn.
  useEffect(() => {
    if (!moved.current) {
      return;
    }
    moved.current = false;
    grid.current
      ?.querySelector<HTMLElement>(`[data-day="${CSS.escape(reachable)}"]`)
      ?.focus();
  }, [reachable, month]);

  const go = (day: string) => {
    moved.current = true;
    setCursor(day);
    setMonth(monthOf(day));
  };

  const pick = (day: string) => {
    const page = graph.ensureJournal(day);
    // Not a link, so `Home` wouldn't know it was chosen before its redirect.
    noteFollowed();
    router.push(view.toMain(page.id));
    onPicked?.();
  };

  const onKeyDown = (e: KeyboardEvent) => {
    const step: Record<string, string> = {
      ArrowLeft: addDays(reachable, -1),
      ArrowRight: addDays(reachable, 1),
      ArrowUp: addDays(reachable, -7),
      ArrowDown: addDays(reachable, 7),
      PageUp: addMonths(reachable, -1),
      PageDown: addMonths(reachable, 1),
    };
    const to = step[e.key];
    if (to !== undefined) {
      e.preventDefault();
      go(to);
    }
  };

  const show = (next: Month) => {
    setMonth(next);
    setCursor(firstOf(next));
  };
  const shift = (by: number) => {
    setTyped(null);
    show(shiftMonth(month, by));
  };
  // What is typed in the year box, until it is a year worth going to.
  const [typed, setTyped] = useState<string | null>(null);
  const year = typed ?? String(month.year);

  return (
    <div className="w-fit text-sm">
      <div className="mb-1 flex items-center justify-between gap-2">
        <Arrow
          label="Previous year"
          by={-12}
          disabled={!canShift(month, -12)}
          onMove={shift}
        >
          «
        </Arrow>
        <Arrow
          label="Previous month"
          by={-1}
          disabled={!canShift(month, -1)}
          onMove={shift}
        >
          ‹
        </Arrow>
        {/* Any month and year can be typed or chosen, so a distant day is
            two edits away rather than hundreds of clicks. */}
        <span className="flex items-center gap-1 font-semibold">
          <select
            aria-label="Month"
            value={month.month}
            className="min-h-8 rounded bg-transparent hover:bg-surface-hover coarse:min-h-11"
            onChange={(e) => {
              setTyped(null);
              show({ year: month.year, month: Number(e.target.value) });
            }}
          >
            {MONTH_NAMES.map((name, i) => (
              <option key={name} value={i}>
                {name}
              </option>
            ))}
          </select>
          <Input
            aria-label="Year"
            type="text"
            inputMode="numeric"
            maxLength={4}
            value={year}
            className="w-[6ch] tabular-nums hover:bg-surface-hover"
            onChange={(e) => {
              const text = e.target.value;
              setTyped(text);
              // Years before 1000 are shorter than the days are written.
              if (/^[1-9]\d{3}$/.test(text)) {
                show({ year: Number(text), month: month.month });
              }
            }}
            onBlur={() => {
              setTyped(null);
            }}
          />
        </span>
        <span id={`${id}-month`} aria-live="polite" className="sr-only">
          {monthName(month)}
        </span>
        <Arrow
          label="Next month"
          by={1}
          disabled={!canShift(month, 1)}
          onMove={shift}
        >
          ›
        </Arrow>
        <Arrow
          label="Next year"
          by={12}
          disabled={!canShift(month, 12)}
          onMove={shift}
        >
          »
        </Arrow>
      </div>
      {/* The columns are as wide as the widest day, so the calendar is as wide
          as it needs to be and no wider. A week is a row of the grid and a day
          a cell, so the days are read as a calendar's; the rows add no box of
          their own. A place that isn't a day is an empty cell. */}
      <div
        ref={grid}
        role="grid"
        aria-labelledby={`${id}-month`}
        // Focus is the days', one at a time; the grid itself can be focused
        // by the script but is not a stop of its own.
        tabIndex={-1}
        onKeyDown={onKeyDown}
        className="grid grid-cols-[repeat(7,1fr)]"
      >
        <div role="row" className="contents">
          {WEEKDAYS.map((name) => (
            <span
              key={name}
              role="columnheader"
              className="px-2 py-1 text-center text-xs text-ink-muted"
            >
              {name.slice(0, 2)}
            </span>
          ))}
        </div>
        {weeks(month).map((week) => (
          <div key={week[0]?.day} role="row" className="contents">
            {week.map(({ day, inMonth: shown }) => {
              if (!shown) {
                return <span key={day} role="gridcell" />;
              }
              const has = withContent.has(day);
              const isToday = day === now;
              const isSelected = day === selected;
              return (
                <span key={day} role="gridcell" className="flex justify-center">
                  <button
                    type="button"
                    data-day={day}
                    data-empty={has ? undefined : ''}
                    tabIndex={day === reachable ? 0 : -1}
                    aria-current={isSelected ? 'date' : undefined}
                    aria-label={`${longDay(day)}${isToday ? ', today' : ''}${has ? '' : ', nothing written'}`}
                    onClick={() => {
                      pick(day);
                    }}
                    className={`rounded px-2 py-1 tabular-nums hover:bg-surface-hover coarse:p-3 ${
                      has
                        ? 'text-ink'
                        : 'text-ink-muted hover:text-ink-secondary aria-[current=date]:text-ink-secondary'
                    } ${isSelected ? 'bg-surface-hover font-semibold ring-1 ring-control' : ''} ${
                      isToday ? 'underline underline-offset-4' : ''
                    }`}
                  >
                    {Number(day.slice(8))}
                  </button>
                </span>
              );
            })}
          </div>
        ))}
      </div>
      <div className="mt-1 flex justify-center">
        <button
          type="button"
          className={iconButtonClass}
          onClick={() => {
            go(now);
          }}
        >
          Today
        </button>
      </div>
    </div>
  );
}

/**
 * Whether there is room beside the page's column for `calendar`, and says so
 * to `journalRoom`. The column is wherever the page puts it (`article` in the
 * main pane), so the room is how far its left edge is from the pane's, and the
 * calendar needs its own width and an em of air either side. Nothing here
 * knows a width: the window, an open side pane or the page's own measure can
 * each change the answer, and the page's size and what it holds are watched.
 */
function useRoomFor(calendar: HTMLElement | null) {
  useLayoutEffect(() => {
    const main = calendar?.parentElement?.querySelector(':scope > main');
    if (!calendar || !main) {
      return;
    }
    let watched: Element | null = null;
    const measure = () => {
      const column = main.querySelector('article');
      if (column !== watched) {
        if (watched) {
          sizes.unobserve(watched);
        }
        watched = column;
        if (watched) {
          sizes.observe(watched);
        }
      }
      if (!column) {
        journalRoom.set(false);
        return;
      }
      const air = Number.parseFloat(getComputedStyle(calendar).fontSize);
      const free =
        column.getBoundingClientRect().left - main.getBoundingClientRect().left;
      journalRoom.set(free >= calendar.offsetWidth + 2 * air);
    };
    const sizes = new ResizeObserver(measure);
    // The page behind the pane is replaced when it navigates, which changes
    // neither the pane's size nor the calendar's.
    const changes = new MutationObserver(measure);
    sizes.observe(main);
    sizes.observe(calendar);
    changes.observe(main, { childList: true, subtree: true });
    measure();
    return () => {
      sizes.disconnect();
      changes.disconnect();
      journalRoom.set(false);
    };
  }, [calendar]);
}

function Margin() {
  const place = usePlace();
  const [box, setBox] = useState<HTMLDivElement | null>(null);
  const fits = useSyncExternalStore(
    journalRoom.subscribe,
    journalRoom.get,
    () => false,
  );
  useRoomFor(box);
  if (!place) {
    return null;
  }
  // Without room it is still drawn, so there is something to measure, but
  // unseen and out of reach.
  return (
    <div
      ref={setBox}
      role="group"
      aria-label="Journal calendar"
      className={`absolute left-[1em] top-[1em] rounded-lg border border-border bg-surface p-2 ${fits ? '' : 'invisible'}`}
    >
      {/* Keyed by the day, so going to another starts the month there. */}
      <Calendar key={place.selected ?? ''} selected={place.selected} />
    </div>
  );
}

/** The calendar in the page's margin, when the page leaves room for it. */
export function JournalMargin() {
  return (
    <Region pending={null} failed={() => null}>
      <Margin />
    </Region>
  );
}

function Toggle() {
  const place = usePlace();
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const id = useId();
  const roomy = useSyncExternalStore(
    journalRoom.subscribe,
    journalRoom.get,
    () => false,
  );

  useEffect(() => {
    if (!open) {
      return;
    }
    const onPointerDown = (e: PointerEvent) => {
      if (!(e.target instanceof Node)) {
        return;
      }
      if (
        !panel.current?.contains(e.target) &&
        !button.current?.contains(e.target)
      ) {
        setOpen(false);
      }
    };
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        setOpen(false);
        button.current?.focus();
      }
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);

  // The panel hangs from the button's right edge, which on a narrow screen is
  // not the screen's: nudge it back inside the viewport, measured rather than
  // assumed since the button's place depends on what else the strip holds.
  // The panel is gone while the margin has the calendar and back when it
  // doesn't, with `open` unchanged, so what shows it is a dependency too.
  const shown = open && place !== null && !roomy;
  useBack(shown, () => {
    setOpen(false);
    button.current?.focus();
  });
  useLayoutEffect(() => {
    const el = panel.current;
    if (!shown || !el) {
      return;
    }
    const keep = () => {
      el.style.translate = '';
      const { left, right } = el.getBoundingClientRect();
      const edge = Number.parseFloat(getComputedStyle(el).fontSize) / 2;
      const width = document.documentElement.clientWidth;
      const over = Math.max(0, edge - left);
      const under = Math.max(0, right - (width - edge));
      el.style.translate = `${over - (over > 0 ? 0 : under)}px`;
    };
    keep();
    // The viewport is what is watched, which no element's size stands for.
    // eslint-disable-next-line unicorn/prefer-observer-apis
    window.addEventListener('resize', keep);
    return () => {
      window.removeEventListener('resize', keep);
    };
  }, [shown]);

  // Where the margin has the calendar, the button has nothing to add.
  if (!place || roomy) {
    return null;
  }
  return (
    <div className="relative">
      <button
        ref={button}
        type="button"
        aria-label="Choose a day"
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? `${id}-calendar` : undefined}
        title="Choose a day"
        onClick={() => {
          setOpen((o) => !o);
        }}
        className={`${iconButtonClass} p-1.5`}
      >
        <svg
          aria-hidden="true"
          viewBox="0 0 24 24"
          className="size-[1.25em]"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <rect x="4" y="5" width="16" height="15" rx="2" />
          <path d="M4 10h16M9 3v4M15 3v4" />
        </svg>
      </button>
      {open && (
        <div
          ref={panel}
          id={`${id}-calendar`}
          role="dialog"
          aria-label="Journal calendar"
          className="absolute right-0 top-full z-(--z-overlay) mt-1 rounded-lg border border-border bg-surface p-2 shadow-overlay"
        >
          <Calendar
            key={place.selected ?? ''}
            selected={place.selected}
            onPicked={() => {
              setOpen(false);
            }}
          />
        </div>
      )}
    </div>
  );
}

/** A button for the strip that opens the calendar, where the margin has no room. */
export function JournalButton() {
  return (
    <Region pending={null} failed={() => null}>
      <Toggle />
    </Region>
  );
}
