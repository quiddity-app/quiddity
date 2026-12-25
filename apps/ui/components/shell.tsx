'use client';

import {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { flushSync } from 'react-dom';

import { iconButtonClass } from './ui';
import { useBack } from './use-back';

/** Where the left pane stops being a drawer: Tailwind's `md`. */
const WIDE = '(min-width: 48rem)';

/**
 * What the drawer does for the keyboard while it is open: focus goes to its
 * first control, Escape closes it, and closing it gives the focus back to its
 * button, unless something else has taken it. What it covers is `inert`
 * meanwhile, so it also closes if the window grows too wide to have a drawer:
 * otherwise the page would stay inert with nothing covering it.
 */
function useDrawer() {
  const [open, setOpen] = useState(false);
  const drawer = useRef<HTMLElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  useBack(open, () => {
    setOpen(false);
  });
  useEffect(() => {
    if (!open) {
      return;
    }
    const pane = drawer.current;
    const opener = button.current;
    pane?.querySelector<HTMLElement>('a, button')?.focus();
    const close = () => {
      setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      // A menu in the drawer has Escape first, and a dialog opened from it is
      // outside it and has its own.
      const elsewhere =
        e.target instanceof Element && e.target.closest('[role="dialog"]');
      if (e.key === 'Escape' && !e.defaultPrevented && !elsewhere) {
        e.preventDefault();
        close();
      }
    };
    const wide = window.matchMedia(WIDE);
    document.addEventListener('keydown', onKey);
    wide.addEventListener('change', close);
    return () => {
      document.removeEventListener('keydown', onKey);
      wide.removeEventListener('change', close);
      const focused = document.activeElement;
      if (focused === document.body || pane?.contains(focused)) {
        opener?.focus();
      }
    };
  }, [open]);
  // A shortcut is for the page, and what it opens there (search, on Ctrl-K)
  // couldn't take the focus while the page is inert. So the drawer has to be
  // closed by the time the shortcut is acted on: a layout effect listens before
  // any other component's effect does, and `flushSync` doesn't leave it to later.
  useLayoutEffect(() => {
    const onShortcut = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.length === 1) {
        flushSync(() => {
          setOpen(false);
        });
      }
    };
    window.addEventListener('keydown', onShortcut, { capture: true });
    return () => {
      window.removeEventListener('keydown', onShortcut, true);
    };
  }, []);
  return { open, setOpen, drawer, button };
}

/**
 * Three panes, with an action strip above the main one. The shell itself knows nothing about the URL, so it can render
 * (and be prerendered) without waiting on anything; each pane is handed in
 * already wrapped in its own boundary.
 *
 * Below `md` the left pane is a drawer (`useDrawer`); below `lg` the right pane
 * overlays the main one. The right `aside` is `empty:hidden`, so it takes no
 * room until something is open.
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
  const { open, setOpen, drawer, button } = useDrawer();
  const drawerId = useId();
  const pane = 'bg-surface-pane';
  return (
    <div className="relative flex h-dvh overflow-clip pt-(--inset-top) pr-[env(safe-area-inset-right)] pb-[env(safe-area-inset-bottom)] pl-[env(safe-area-inset-left)]">
      <aside
        ref={drawer}
        id={drawerId}
        className={`${pane} fixed inset-y-0 left-0 z-(--z-drawer) flex w-64 shrink-0 flex-col border-r border-border md:static md:translate-x-0 max-md:pt-(--inset-top) max-md:pb-[env(safe-area-inset-bottom)] max-md:pl-[env(safe-area-inset-left)] ${
          // Out of sight is not out of the tab order, so it is hidden as well,
          // once it has slid away. Opening shows it at once, to take the focus.
          open
            ? 'translate-x-0 motion-safe:transition-[translate]'
            : '-translate-x-full max-md:invisible motion-safe:transition-[translate,visibility]'
        }`}
        onClick={(e) => {
          // Following a link is what it was opened for; the graph's menu isn't.
          if (e.target instanceof Element && e.target.closest('a')) {
            setOpen(false);
          }
        }}
      >
        <div className="px-2 py-2 text-lg font-semibold">{title}</div>
        {left}
      </aside>
      {open && (
        <button
          type="button"
          aria-label="Close navigation"
          className="fixed inset-0 z-(--z-scrim) bg-scrim md:hidden"
          onClick={() => {
            setOpen(false);
          }}
        />
      )}
      <div inert={open} className="flex min-w-0 flex-1 flex-col">
        <div className="flex items-center gap-2 border-b border-border px-3 py-2">
          <button
            ref={button}
            type="button"
            aria-label="Open navigation"
            aria-expanded={open}
            aria-controls={drawerId}
            className={`${iconButtonClass} md:hidden`}
            onClick={() => {
              setOpen(true);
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
        inert={open}
        className={`${pane} fixed inset-y-0 right-0 z-(--z-pane) flex w-[min(100%,24rem)] shrink-0 flex-col border-l border-border shadow-overlay empty:hidden lg:static lg:w-96 lg:shadow-none max-lg:pt-(--inset-top) max-lg:pr-[env(safe-area-inset-right)] max-lg:pb-[env(safe-area-inset-bottom)]`}
      >
        {right}
      </aside>
    </div>
  );
}
