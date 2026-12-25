'use client';

import { useEffect, useRef, useState } from 'react';

import { useRouter } from 'next/navigation';

import { noteFollowed } from './home';
import { SearchBox } from './search-box';
import { useBack } from './use-back';
import { useView } from './use-view';
import { Button, iconButtonClass, Kbd } from './ui';

import { recordSearch } from '@/lib/searches';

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
    window.addEventListener('keydown', onKey, { capture: true });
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

/** The panel: a search over the page, gone once something in it is chosen. */
function Panel({ onClose }: Readonly<{ onClose: () => void }>) {
  useBack(true, onClose);
  const router = useRouter();
  const view = useView();
  const [query, setQuery] = useState('');
  const input = useRef<HTMLInputElement>(null);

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

  const go = (href: string) => {
    onClose();
    // Not a link, so `Home` wouldn't know it was chosen before its redirect.
    noteFollowed();
    router.push(href);
  };
  const keep = () => {
    go(view.toSearch(query.trim()));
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
          } else if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
            e.preventDefault();
            keep();
          }
        }}
      >
        <SearchBox
          query={query}
          onQuery={setQuery}
          onOpen={(id, side) => {
            go(side ? view.toSide(id) : view.toMain(id));
          }}
          input={input}
          actions={
            <button
              type="button"
              className={iconButtonClass}
              aria-label="Open this search at the side"
              title={`Open this search at the side (${isMac() ? '⌘' : 'Ctrl-'}Enter)`}
              onClick={keep}
            >
              ⇥
            </button>
          }
        />
        <p className="border-t border-border px-4 py-1.5 text-xs text-ink-muted">
          ↑↓ to move · Enter to open · Shift-Enter to open at the side · Esc to
          close
        </p>
      </div>
    </div>
  );
}
