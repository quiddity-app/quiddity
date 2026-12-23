'use client';

import { useEffect, useMemo, useRef, useState } from 'react';

import Link from 'next/link';
import { useRouter } from 'next/navigation';

import { Region, Skeleton } from './boundary';
import { noteFollowed } from './home';
import { SearchBox } from './search-box';
import { useView, useWrittenSettles, writeSearch } from './use-view';
import { ErrorLine, iconButtonClass, paneHeading } from './ui';

import { debounce } from '@/lib/debounce';
import { recordSearch } from '@/lib/searches';

/**
 * A search kept in the right pane, whose results stay while they are opened
 * one after another. The query is the address's (`View.search`), so it lasts as
 * the open entities do, but what is typed is kept here and only written there
 * after a pause: a browser limits how often an address may change.
 */
export function SideSearch({ search }: Readonly<{ search: string }>) {
  const router = useRouter();
  const view = useView();
  const [query, setQuery] = useState(search);
  const input = useRef<HTMLInputElement>(null);
  useWrittenSettles();

  // Another search opened from the panel, or gone back to, takes this one's place.
  const [seen, setSeen] = useState(search);
  if (search !== seen) {
    setSeen(search);
    setQuery(search);
  }

  const latest = useRef(query);
  const writing = useMemo(
    () =>
      debounce(
        () => {
          writeSearch(latest.current);
        },
        300,
        1000,
      ),
    [],
  );
  useEffect(
    () => () => {
      writing.cancel();
    },
    [writing],
  );

  // Back and forward arrive at a search of their own, which may be the same
  // one, and what was being typed isn't to be written over it. The keyboard's
  // leave the focus here, so there is no blur to have written it first.
  useEffect(() => {
    const arrive = () => {
      writing.cancel();
      const at = new URLSearchParams(window.location.search).get('search');
      if (at !== null) {
        setQuery(at);
      }
    };
    window.addEventListener('popstate', arrive);
    return () => {
      window.removeEventListener('popstate', arrive);
    };
  }, [writing]);

  return (
    <section
      aria-label="Search at the side"
      className="flex max-h-full min-h-0 flex-col not-only:max-h-[60%] not-only:shrink-0"
      onBlur={() => {
        // Before a link elsewhere is followed, which keeps what the address has.
        if (writing.pending) {
          writing.cancel();
          writeSearch(latest.current);
        }
        recordSearch(query);
      }}
    >
      <div className="flex items-center justify-between px-3 py-2">
        <h2 className={paneHeading}>Search</h2>
        <Link
          href={view.toSearch(null)}
          className={iconButtonClass}
          aria-label="Close search at the side"
        >
          ✕
        </Link>
      </div>
      <div className="relative mx-3 mb-3 flex min-h-0 flex-col rounded-lg border border-border bg-surface has-[input:focus-visible]:outline-2 has-[input:focus-visible]:outline-(--focus-ring)">
        <Region
          pending={<Skeleton className="m-3 h-4 w-2/3" />}
          failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
        >
          <SearchBox
            query={query}
            onQuery={(text) => {
              setQuery(text);
              latest.current = text;
              writing.call();
            }}
            onOpen={(id, side) => {
              writing.cancel();
              recordSearch(query);
              const here = { ...view, search: query };
              // Not a link, so `Home` wouldn't know it was chosen.
              noteFollowed();
              router.push(
                side
                  ? view.href({
                      ...here,
                      open: view.open.includes(id)
                        ? view.open
                        : [...view.open, id],
                    })
                  : view.href({ ...here, main: id }),
              );
            }}
            input={input}
          />
        </Region>
      </div>
    </section>
  );
}
