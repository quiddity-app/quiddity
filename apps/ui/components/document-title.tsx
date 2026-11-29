'use client';

import { useEffect } from 'react';

import { usePathname } from 'next/navigation';

import { useView } from './use-view';

import { appPageName, windowTitle } from '@/lib/page-title';
import { keepDocumentTitle, setWindowTitle } from '@/lib/window-title';
import { useRead } from '@/lib/use-graph';

/** The main entity's title, or nothing if it has gone (a deleted one's link, mid-navigation). */
function useEntityTitle(id: string | null): string | undefined {
  return useRead((g) => {
    if (!id) {
      return undefined;
    }
    try {
      return g.entity(id).title;
    } catch {
      return undefined;
    }
  });
}

/**
 * Keeps the tab's and the window's title at the page being shown, so the title
 * bar, the task switcher and the browser's history say where you are. Draws
 * nothing. It reads the graph, so it sits inside `ClientOnly` and a
 * `Suspense`, as the sidebars do.
 */
export function DocumentTitle() {
  const { main } = useView();
  const pathname = usePathname();
  const entity = useEntityTitle(main);
  const title = windowTitle(main ? entity : appPageName(pathname));
  useEffect(() => {
    setWindowTitle(title);
    return keepDocumentTitle(title);
  }, [title]);
  return null;
}
