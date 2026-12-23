'use client';

import {
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  type ReactNode,
} from 'react';

import { useRouter } from 'next/navigation';

import { noteFollowed } from './home';
import { useView } from './use-view';
import { useMenu } from './use-menu';
import { Button, iconButtonClass, Kbd, sectionHeading } from './ui';

import type { Facet, Hit } from '@/lib/search/facet';
import type { EntityId } from '@/lib/model';

import { text } from '@/lib/search/text';
import { titles } from '@/lib/search/titles';
import { useSearch } from '@/lib/search/use-search';
import { clearSearches, recordSearch, useSearches } from '@/lib/searches';
import { useGraph } from '@/lib/use-graph';

/** The sections of the panel, in order. New kinds of search are added here. */
const facets: Facet[] = [titles, text];

const isMac = () => /Mac|iPhone|iPad/.test(navigator.platform);

/** The search button for the action strip, and the panel it opens (also on Cmd/Ctrl-K). */
export function Search() {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (
        (e.ctrlKey || e.metaKey) &&
        !e.altKey &&
        !e.shiftKey &&
        e.key.toLowerCase() === 'k'
      ) {
        e.preventDefault();
        setOpen((o) => !o);
      }
    };
    // Captured, so an editor that is focused can't take the key first.
    window.addEventListener('keydown', onKey, true);
    return () => {
      window.removeEventListener('keydown', onKey, true);
    };
  }, []);
  return (
    <>
      <Button
        compact
        aria-haspopup="dialog"
        className="flex items-center gap-2 text-ink-secondary"
        onClick={() => {
          setOpen(true);
        }}
      >
        Search
        <Kbd>{isMac() ? '⌘K' : 'Ctrl K'}</Kbd>
      </Button>
      {open && (
        <Panel
          onClose={() => {
            setOpen(false);
          }}
        />
      )}
    </>
  );
}

/** A line that can be chosen: a hit, or the offer of more of its facet's. */
interface Row {
  facet: Facet;
  hit: Hit | null;
}

/** A name as it is compared, near enough to say whether a hit has it. */
const folded = (name: string) =>
  name.normalize('NFC').toLowerCase().replaceAll(/\s+/g, ' ').trim();

/** The hits that are entities called `name`, by title or alias, not counting
 * a name that is only linked to (`~name`): making that one is what makes it real. */
const called = (name: string, rows: Row[]) =>
  rows.filter(
    ({ facet, hit }) =>
      facet === titles &&
      hit?.target.kind === 'entity' &&
      !hit.target.id.startsWith('~') &&
      folded(hit.label) === folded(name),
  );

/** A day has one page, its journal, so there is no making another. */
const isDay = (name: string) => /^\d{4}-\d{2}-\d{2}$/.test(name);

/** `label` with the runs in `ranges` marked. */
function Highlighted({ hit }: Readonly<{ hit: Hit }>) {
  const parts: ReactNode[] = [];
  let at = 0;
  for (const [start, end] of hit.ranges ?? []) {
    if (start > at) {
      parts.push(hit.label.slice(at, start));
    }
    parts.push(
      <mark key={start} className="bg-transparent font-semibold text-link">
        {hit.label.slice(start, end)}
      </mark>,
    );
    at = end;
  }
  parts.push(hit.label.slice(at));
  return <>{parts}</>;
}

const previousItem =
  'block w-full truncate rounded px-2 py-1 text-left text-sm hover:bg-surface-hover focus:bg-surface-hover coarse:py-3';

/** What was searched for before, dropped down from the box to be searched for again. */
function Previous({
  open,
  setOpen,
  onChoose,
}: Readonly<{
  open: boolean;
  setOpen: (open: boolean) => void;
  onChoose: (query: string) => void;
}>) {
  const searches = useSearches();
  const button = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const id = useId();
  const shown = open && searches.length > 0;
  const close = useCallback(() => {
    setOpen(false);
  }, [setOpen]);
  useMenu({ open: shown, close, button, menu });
  if (searches.length === 0) {
    return null;
  }
  return (
    <>
      <button
        ref={button}
        type="button"
        className={iconButtonClass}
        aria-label="Previous searches"
        title="Previous searches (Alt-↓)"
        aria-haspopup="menu"
        aria-expanded={shown}
        aria-controls={shown ? id : undefined}
        onClick={() => {
          setOpen(!open);
        }}
      >
        ▾
      </button>
      {shown && (
        <div
          ref={menu}
          id={id}
          role="menu"
          aria-label="Previous searches"
          className="absolute inset-x-0 top-full max-h-[50vh] overflow-y-auto rounded-b-lg border border-border bg-surface p-2 shadow-overlay"
        >
          {searches.map((search) => (
            <button
              key={search}
              type="button"
              role="menuitem"
              className={previousItem}
              onClick={() => {
                onChoose(search);
                close();
              }}
            >
              {search}
            </button>
          ))}
          <button
            type="button"
            role="menuitem"
            className={`${previousItem} mt-1 text-ink-muted`}
            onClick={() => {
              clearSearches();
              close();
            }}
          >
            Clear previous searches
          </button>
        </div>
      )}
    </>
  );
}

function Panel({ onClose }: Readonly<{ onClose: () => void }>) {
  const router = useRouter();
  const view = useView();
  const [query, setQuery] = useState('');
  const [previous, setPrevious] = useState(false);
  const graph = useGraph();
  // The row that is highlighted. The offer to create is only ever highlighted
  // by being chosen, never by default or by the rows above it going, so that
  // Enter pressed before the results arrive can't make an entity.
  const [active, setActive] = useState<number | 'create'>(0);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const id = useId();

  const { sections, loadMore } = useSearch(facets, query);
  const groups = sections
    .filter((s) => s.hits.length > 0)
    .map(({ facet, hits, more }) => {
      const rows: Row[] = hits.map((hit) => ({ facet, hit }));
      return { facet, rows: more ? [...rows, { facet, hit: null }] : rows };
    });
  const flat = groups.flatMap((g) => g.rows);
  const name = query.trim();
  // An edit to a replica that has joined no graph would stop it joining one.
  const offersCreate = name !== '' && !isDay(name) && !graph.isBlank();
  const count = flat.length + (offersCreate ? 1 : 0);
  const creating = offersCreate && active === 'create';
  const chosen = active === 'create' ? 0 : active;
  const current = creating ? flat.length : Math.min(chosen, flat.length - 1);
  const createId = `${id}-create`;
  // A hit's has its key after a second dash, so no hit can have this one's.
  const optionId = ({ facet, hit }: Row) =>
    hit ? `${id}-${facet.id}-${hit.key}` : `${id}-${facet.id}`;

  const row = flat[current];
  const highlighted = row && optionId(row);
  const activeId = creating ? createId : highlighted;

  // The panel takes the focus, and gives it back to where it came from.
  useEffect(() => {
    const before = document.activeElement;
    input.current?.focus();
    return () => {
      if (before instanceof HTMLElement) {
        before.focus();
      }
    };
  }, []);

  // Whichever way the panel closes, what was in it can be searched for again.
  const latest = useRef(query);
  useEffect(() => {
    latest.current = query;
  }, [query]);
  useEffect(
    () => () => {
      recordSearch(latest.current);
    },
    [],
  );

  // The menu of previous searches takes the focus while it is open.
  const hadMenu = useRef(false);
  useEffect(() => {
    if (hadMenu.current && !previous) {
      input.current?.focus();
    }
    hadMenu.current = previous;
  }, [previous]);

  const search = (text: string) => {
    setQuery(text);
    setActive(0);
  };

  const open = (entity: EntityId, side: boolean) => {
    // Not a link, so `Home` wouldn't know it was chosen before its redirect.
    noteFollowed();
    router.push(side ? view.toSide(entity) : view.toMain(entity));
  };

  const create = (side: boolean) => {
    onClose();
    open(graph.createEntity(name), side);
  };

  const choose = ({ facet, hit }: Row, side: boolean) => {
    if (!hit) {
      // The first of the new hits takes this row's place, and so the highlight.
      loadMore(facet);
      return;
    }
    onClose();
    if (hit.target.kind === 'run') {
      hit.target.run();
    } else {
      open(hit.target.id, side);
    }
  };

  /** Moves the highlight a row down or up, round the ends. */
  const move = (step: 1 | -1) => {
    if (count === 0) {
      return;
    }
    // With nothing highlighted, down goes to the first row and up to the last.
    const from = current < 0 && step < 0 ? 0 : current;
    const next = (from + step + count) % count;
    setActive(next === flat.length ? 'create' : next);
    // Only for the keys: under the pointer, scrolling would move another
    // row beneath it, and that one would be highlighted and scrolled to.
    list.current
      ?.querySelectorAll('[role="option"]')
      [next]?.scrollIntoView({ block: 'nearest' });
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'ArrowDown' && (e.altKey || query === '')) {
      e.preventDefault();
      setPrevious(true);
    } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      move(e.key === 'ArrowDown' ? 1 : -1);
    } else if (e.key === 'Enter' && creating) {
      e.preventDefault();
      create(e.shiftKey);
    } else if (e.key === 'Enter' && flat[current]) {
      e.preventDefault();
      choose(flat[current], e.shiftKey);
    }
  };

  return (
    <div className="fixed inset-0 z-(--z-overlay) flex items-start justify-center p-4 pt-[12vh]">
      <button
        type="button"
        tabIndex={-1}
        aria-label="Close search"
        className="absolute inset-0 bg-scrim"
        onClick={onClose}
      />
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Search"
        // Not clipped, so the menu of previous searches can hang below it.
        className="relative flex max-h-[70vh] w-full max-w-xl flex-col rounded-lg border border-border bg-surface shadow-overlay"
        onKeyDown={(e) => {
          // The menu of previous searches has its own Escape, and has used it.
          if (e.key === 'Escape' && !e.defaultPrevented) {
            e.preventDefault();
            onClose();
          }
        }}
      >
        <div className="relative flex shrink-0 items-center border-b border-border pr-2">
          <input
            ref={input}
            role="combobox"
            aria-expanded
            aria-controls={`${id}-results`}
            aria-activedescendant={activeId}
            aria-label="Search"
            placeholder="Search"
            autoComplete="off"
            spellCheck={false}
            onKeyDown={onKeyDown}
            value={query}
            onChange={(e) => {
              search(e.target.value);
            }}
            className="min-w-0 flex-1 bg-transparent px-4 py-3 outline-none"
          />
          <Previous open={previous} setOpen={setPrevious} onChoose={search} />
        </div>
        <div
          ref={list}
          id={`${id}-results`}
          role="listbox"
          aria-label="Results"
          // Chrome lets a scrolling list take focus, and the keys must still
          // work. Saying so with tabIndex keeps it out of the tab order.
          tabIndex={-1}
          onKeyDown={onKeyDown}
          className="overflow-y-auto"
        >
          {query.trim() && flat.length === 0 && (
            <p className="px-4 py-3 text-sm text-ink-muted">Nothing found.</p>
          )}
          {groups.map(({ facet, rows }) => (
            <section
              key={facet.id}
              role="group"
              aria-label={facet.title}
              className="px-2 py-2"
            >
              <h2 className={`px-2 pb-1 ${sectionHeading}`}>{facet.title}</h2>
              {rows.map((row) => {
                const at = flat.indexOf(row);
                const { hit } = row;
                return (
                  <div
                    key={optionId(row)}
                    id={optionId(row)}
                    role="option"
                    aria-selected={at === current}
                    // Keeps the focus in the field.
                    onMouseDown={(e) => {
                      e.preventDefault();
                    }}
                    onMouseMove={() => {
                      setActive(at);
                    }}
                    onClick={(e) => {
                      choose(row, e.shiftKey);
                    }}
                    className={`cursor-pointer truncate rounded px-2 py-1 text-sm coarse:py-3 ${
                      at === current ? 'bg-surface-hover' : ''
                    } ${hit ? '' : 'text-ink-muted'}`}
                  >
                    {hit ? <Highlighted hit={hit} /> : 'Load more…'}
                    {hit?.detail && (
                      <div className="truncate text-xs text-ink-muted">
                        {hit.detail}
                      </div>
                    )}
                  </div>
                );
              })}
            </section>
          ))}
          {offersCreate && (
            <div className="border-t border-border px-2 py-2">
              <div
                id={createId}
                role="option"
                aria-selected={creating}
                onMouseDown={(e) => {
                  e.preventDefault();
                }}
                onMouseMove={() => {
                  setActive('create');
                }}
                onClick={(e) => {
                  create(e.shiftKey);
                }}
                className={`cursor-pointer truncate rounded px-2 py-1 text-sm coarse:py-3 ${
                  creating ? 'bg-surface-hover' : ''
                }`}
              >
                Create entity “{name}”
                {called(name, flat).length > 0 && (
                  <div className="whitespace-normal text-xs text-ink-muted">
                    Separate from the one already called this. Links to the name
                    will ask which is meant.
                  </div>
                )}
              </div>
            </div>
          )}
        </div>
        <p className="border-t border-border px-4 py-1.5 text-xs text-ink-muted">
          ↑↓ to move · Enter to open · Shift-Enter to open at the side · Esc to
          close
        </p>
      </div>
    </div>
  );
}
