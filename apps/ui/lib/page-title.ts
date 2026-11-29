import { ABOUT_PATH, entrypoints } from './nav';

const APP_NAME = 'Quiddity';

/** Where the title of the page shown comes from, when it isn't an entity's. */
export function appPageName(pathname: string): string | undefined {
  const path = pathname.endsWith('/') ? pathname : `${pathname}/`;
  if (path === ABOUT_PATH) {
    return 'About';
  }
  if (path === '/disambiguate/') {
    return 'Disambiguation';
  }
  return entrypoints.find((e) => e.href === path)?.title;
}

/**
 * The title of the window or tab: the page's, then the app's, so a tab strip
 * truncating the end still says which page it is. With no page (the graph is
 * still loading, or the page is the home redirect) it is the app's name alone.
 */
export function windowTitle(page: string | undefined): string {
  const name = page?.trim();
  return name ? `${name} – ${APP_NAME}` : APP_NAME;
}
