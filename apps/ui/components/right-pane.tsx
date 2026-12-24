'use client';

import { useState, useSyncExternalStore, type ComponentType } from 'react';

import Link from 'next/link';
import { useRouter } from 'next/navigation';

import { Region, Skeleton } from './boundary';
import { EntityBody, EntityTitle } from './entity-view';
import { EntityHistory } from './entity-history';
import { PageGraph } from './page-graph';
import { SideSearch } from './side-search';
import { useBack } from './use-back';
import { useView } from './use-view';
import { ErrorLine, iconButtonClass, paneHeading } from './ui';

import type { EntityId } from '@/lib/model';

import { useOffered } from '@/lib/capabilities';
import { panes, type Pane } from '@/lib/nav';

/**
 * The header is outside the region that suspends, so a card can always be
 * collapsed or closed, even while its content is loading or has failed.
 */
function Secondary({ id }: Readonly<{ id: EntityId }>) {
  const view = useView();
  const [collapsed, setCollapsed] = useState(false);
  return (
    <article className="rounded-lg border border-border bg-surface">
      <header className="flex items-center gap-1 px-3 py-0.5">
        <h3 className="min-w-0 flex-1 truncate text-sm font-medium">
          <Region
            pending={<Skeleton className="h-4 w-24" />}
            failed={() => <span className="text-ink-muted">{id}</span>}
          >
            <Link href={view.toMainFromSide(id)} className="hover:underline">
              <EntityTitle id={id} />
            </Link>
          </Region>
        </h3>
        <button
          type="button"
          className={iconButtonClass}
          aria-expanded={!collapsed}
          aria-label={collapsed ? 'Expand' : 'Collapse'}
          onClick={() => {
            setCollapsed((c) => !c);
          }}
        >
          {collapsed ? '▸' : '▾'}
        </button>
        <Link
          href={view.toClosed(id)}
          className={iconButtonClass}
          aria-label="Close"
        >
          ✕
        </Link>
      </header>
      {!collapsed && (
        <div className="border-t border-border px-3 py-2 text-sm">
          <Region
            pending={
              <div className="space-y-2" role="status" aria-label="Loading">
                <Skeleton className="h-4 w-full" />
                <Skeleton className="h-4 w-2/3" />
              </div>
            }
            failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
          >
            <EntityBody id={id} />
          </Region>
        </div>
      )}
    </article>
  );
}

/** What draws each pane, given the main entity. */
const drawn: Record<Pane, ComponentType<{ id: EntityId }>> = {
  'page-graph': PageGraph,
  'entity-history': EntityHistory,
};

/** Where the right pane covers the main one: below Tailwind's `lg` (`Shell`). */
const OVERLAID = '(width < 64rem)';

function subscribeOverlaid(changed: () => void) {
  const query = window.matchMedia(OVERLAID);
  query.addEventListener('change', changed);
  return () => {
    query.removeEventListener('change', changed);
  };
}

export function RightPane() {
  const router = useRouter();
  const view = useView();
  const { main, open, panes: asked, search, toAllClosed } = view;
  const offered = useOffered(panes);
  const shown =
    main === null ? [] : offered.filter(({ pane }) => asked.includes(pane));
  const searching = search !== null && search !== undefined;
  const empty = open.length === 0 && shown.length === 0 && !searching;
  const overlaid = useSyncExternalStore(
    subscribeOverlaid,
    () => window.matchMedia(OVERLAID).matches,
    () => false,
  );
  // Over the page it is one thing to close, whatever is in it. Beside the page
  // it isn't in the way, and stays as it is when the main pane steps back.
  useBack(overlaid && !empty, () => {
    router.replace(view.href({ ...view, open: [], panes: [], search: null }));
  });
  if (empty) {
    return null;
  }
  return (
    <>
      {searching && <SideSearch search={search} />}
      {main !== null &&
        shown.map(({ pane }) => {
          const Shown = drawn[pane];
          return <Shown key={pane} id={main} />;
        })}
      {open.length > 0 && (
        <>
          <div className="flex items-center justify-between px-3 py-2">
            <h2 className={paneHeading}>Open</h2>
            <Link href={toAllClosed()} className={iconButtonClass}>
              Close all
            </Link>
          </div>
          <div className="space-y-3 overflow-y-auto px-3 pb-3">
            {open.map((id) => (
              <Secondary key={id} id={id} />
            ))}
          </div>
        </>
      )}
    </>
  );
}
