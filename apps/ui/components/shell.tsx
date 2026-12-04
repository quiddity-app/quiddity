'use client';

import { useState, type ReactNode } from 'react';

import { iconButtonClass } from './ui';

/**
 * Three panes, with an action strip above the main one. The shell itself knows nothing about the URL, so it can render
 * (and be prerendered) without waiting on anything; each pane is handed in
 * already wrapped in its own boundary.
 *
 * Below `md` the left pane is a drawer; below `lg` the right pane overlays the
 * main one. The right `aside` is `empty:hidden`, so it takes no room until
 * something is open.
 *
 * The page is drawn edge to edge (`viewportFit` in layout.tsx), so under a
 * status bar, a gesture bar or the title bar of a macOS window the shell pads
 * itself by the safe-area insets (`--inset-top` has the title bar in it).
 * The two fixed panes sit outside that padding, so they pad themselves while
 * they are fixed.
 *
 * The shell clips (`overflow-clip`) rather than hides: a hidden box can still
 * be scrolled by focus or `scrollIntoView`, and nothing scrolls it back, so
 * the whole page would sit offset, its bottom edge cut off and blank above it.
 * `main` is positioned too, so the live region at the end of a long page
 * stays inside its scroll area instead of lengthening the shell's.
 */
export function Shell({
  left,
  right,
  actions,
  margin,
  title,
  children,
}: Readonly<{
  left: ReactNode;
  right: ReactNode;
  /** The strip's controls, at its right-hand end. */
  actions: ReactNode;
  /** Drawn over the main pane's top left (it is positioned against the pane,
   * the `main` beside it). It decides for itself whether the page leaves room. */
  margin: ReactNode;
  /** What names the graph, at the head of the left pane and, where that is a
   * drawer, in the strip. */
  title: ReactNode;
  children: ReactNode;
}>) {
  const [drawer, setDrawer] = useState(false);
  const pane = 'bg-surface-pane';
  return (
    <div className="relative flex h-dvh overflow-clip pt-(--inset-top) pr-[env(safe-area-inset-right)] pb-[env(safe-area-inset-bottom)] pl-[env(safe-area-inset-left)]">
      <aside
        className={`${pane} fixed inset-y-0 left-0 z-(--z-drawer) flex w-64 shrink-0 flex-col border-r border-border motion-safe:transition-transform md:static md:translate-x-0 max-md:pt-(--inset-top) max-md:pb-[env(safe-area-inset-bottom)] max-md:pl-[env(safe-area-inset-left)] ${
          drawer ? 'translate-x-0' : '-translate-x-full'
        }`}
        onClick={() => {
          setDrawer(false);
        }}
      >
        <div className="px-2 py-2 text-lg font-semibold">{title}</div>
        {left}
      </aside>
      {drawer && (
        <button
          type="button"
          aria-label="Close navigation"
          className="fixed inset-0 z-(--z-scrim) bg-scrim md:hidden"
          onClick={() => {
            setDrawer(false);
          }}
        />
      )}
      <div className="flex min-w-0 flex-1 flex-col">
        <div className="flex items-center gap-2 border-b border-border px-3 py-2">
          <button
            type="button"
            aria-label="Open navigation"
            className={`${iconButtonClass} md:hidden`}
            onClick={() => {
              setDrawer(true);
            }}
          >
            ☰
          </button>
          <div className="min-w-0 font-semibold md:hidden">{title}</div>
          <div
            role="toolbar"
            aria-label="Actions"
            className="ml-auto flex items-center gap-2"
          >
            {actions}
          </div>
        </div>
        <div className="relative min-h-0 flex-1">
          <main className="relative h-full overflow-y-auto pb-[var(--edit-toolbar-space,0px)] scroll-pb-[var(--edit-toolbar-space,0px)]">
            {children}
          </main>
          {margin}
        </div>
      </div>
      <aside
        className={`${pane} fixed inset-y-0 right-0 z-(--z-pane) flex w-[min(100%,24rem)] shrink-0 flex-col border-l border-border shadow-overlay empty:hidden lg:static lg:w-96 lg:shadow-none max-lg:pt-(--inset-top) max-lg:pr-[env(safe-area-inset-right)] max-lg:pb-[env(safe-area-inset-bottom)]`}
      >
        {right}
      </aside>
    </div>
  );
}
