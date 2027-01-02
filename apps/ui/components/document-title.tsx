'use client';

import { useEffect } from 'react';

import { usePathname } from 'next/navigation';

import { useView } from './use-view';

import { appPageName, windowTitle } from '@/lib/page-title';
import { keepDocumentTitle, setWindowTitle } from '@/lib/window-title';
import { useWatch } from '@/lib/use-graph';

/**
 * Keeps the tab's and the window's title at the page being shown, so the title
 * bar, the task switcher and the browser's history say where you are. Draws
 * nothing. It reads the graph, so it sits inside `ClientOnly` and a
 * `Suspense`, as the sidebars do.
 */
export function DocumentTitle() {
  const { main } = useView();
  const pathname = usePathname();
  return main ? (
    <EntityPageTitle id={main} />
  ) : (
    <Titled name={appPageName(pathname)} />
  );
}

/** The main entity's title, or none once it has gone (a deleted one's link,
 * mid-navigation). */
function EntityPageTitle({ id }: Readonly<{ id: string }>) {
  const entity = useWatch({ read: 'title', id });
  // Until the store says, the title stays as it was.
  return entity === undefined ? null : <Titled name={entity ?? undefined} />;
}

function Titled({ name }: Readonly<{ name: string | undefined }>) {
  const title = windowTitle(name);
  useEffect(() => {
    setWindowTitle(title);
    return keepDocumentTitle(title);
  }, [title]);
  return null;
}
