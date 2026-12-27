import type { Needs } from './capabilities';
import type { EntityId } from './model';

/**
 * The whole view state lives in the URL: `/entity/?id=<main>&open=<a>,<b>`.
 * `/` goes to the graph's home (`components/home.tsx`), `/journals/` is the
 * journals, `/all/` lists every entity and `/graph/` draws them. The right
 * pane is the ordered `open` list.
 *
 * An ID changes whenever the graph is imported afresh, so a published site
 * (see `Names`) addresses a page by its name instead: `/page/<name>/`, with
 * the side pane's entities named in repeated `open` parameters.
 */
export interface View {
  /** The page shown when there is no `main` entity: an app page such as `/journals/` or `/settings/`, or `/` for home. */
  path: string;
  main: EntityId | null;
  open: EntityId[];
  /** On `/disambiguate/`, the link whose matches are listed, as written between its brackets. */
  link?: string | null;
  /** What the right pane shows about the main entity, above what is open. */
  panes?: readonly Pane[];
  /** What the search in the right pane is for, which may be nothing yet. Null when there is no search there. */
  search?: string | null;
}

/** Something the right pane can show about the main entity. */
export type Pane = 'page-graph' | 'entity-history';

/**
 * The right pane's panes, in the order they are drawn and the More menu lists
 * them. Each is open where the address says `<param>=1`.
 */
export const panes: readonly (Needs & {
  pane: Pane;
  title: string;
  param: string;
})[] = [
  { pane: 'page-graph', title: 'Page Graph', param: 'pagegraph' },
  {
    pane: 'entity-history',
    title: 'Entity History',
    param: 'history',
    needs: 'audit-log',
  },
];

/**
 * The names a published site has pages for. An entity with no page, such as
 * one made in the browser since the build, is addressed by its ID as ever.
 */
export interface Names {
  /** The name of the page `id` has, if it has one. */
  name(id: EntityId): string | undefined;
  /** The entity whose name is `name`. */
  id(name: string): EntityId | undefined;
}

function decode(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

export function parseView(
  pathname: string,
  params: URLSearchParams,
  names?: Names | null,
): View & { panes: Pane[] } {
  const named = pathname.startsWith('/page/');
  const mainName = named
    ? decode(pathname.slice('/page/'.length).split('/', 1)[0] ?? '')
    : null;
  let main: string | null = null;
  if (pathname.startsWith('/entity')) {
    main = params.get('id');
  } else if (mainName !== null) {
    main = names?.id(mainName) ?? null;
  }
  // Names are written as they are, so unlike IDs they can't be split on a comma.
  const open = params
    .getAll('open')
    .flatMap((value) => (names ? [value] : value.split(',')))

    .filter(Boolean)
    .map((value) => (names ? (names.id(value) ?? value) : value));
  const path =
    pages.find((p) => pathname.startsWith(p.href.slice(0, -1)))?.href ?? '/';
  const link = path === DISAMBIGUATE_PATH ? params.get('link') : null;
  return {
    path,
    main,
    open: [...new Set(open)],
    link,
    panes: panes
      .filter(({ param }) => params.get(param) === '1')
      .map(({ pane }) => pane),
    search: params.get('search'),
  };
}

/** The side pane's entities: one `open` each by name on a published site, else one list of IDs. */
function setOpen(
  params: URLSearchParams,
  open: EntityId[],
  names?: Names | null,
) {
  if (names) {
    for (const id of open) {
      params.append('open', names.name(id) ?? id);
    }
  } else if (open.length > 0) {
    params.set('open', open.join(','));
  }
}

export function viewHref(
  { path, main, open, link, panes: shown = [], search }: View,
  names?: Names | null,
): string {
  const params = new URLSearchParams();
  for (const { pane, param } of panes) {
    if (main && shown.includes(pane)) {
      params.set(param, '1');
    }
  }
  if (!main && path === DISAMBIGUATE_PATH && link) {
    params.set('link', link);
  }
  const mainName = main && names?.name(main);
  if (main && !mainName) {
    params.set('id', main);
  }
  setOpen(params, open, names);
  if (search !== null && search !== undefined) {
    params.set('search', search);
  }
  const query = params.size > 0 ? `?${params}` : '';
  if (mainName) {
    return `/page/${encodeURIComponent(mainName)}/${query}`;
  }
  return `${main ? '/entity/' : path}${query}`;
}

/** The Settings page's path, as in `entrypoints` (the Mac's Preferences… opens it). */
export const SETTINGS_PATH = '/settings/';

/** The About page: not an entrypoint, but linked from Settings, and the desktop menu's About opens it. */
export const ABOUT_PATH = '/about/';

/** The page that lists what an ambiguous link matches (`View.link`). */
export const DISAMBIGUATE_PATH = '/disambiguate/';

/**
 * A fixed place in the app, as opposed to an entity in the graph. `in` is where
 * it is linked from: the sidebar, the More menu, the Settings page under one
 * of its headings, which says what each page there is for, or only the links
 * that need it.
 */
export type AppPage = Needs & { title: string; href: string } & (
    | { in: 'sidebar' | 'menu' | 'links' }
    | { in: 'settings' | 'stats' | 'debugging'; purpose: string }
  );

/**
 * The pages that can be gone to from anywhere: by the app's Go menu
 * (`apps/app/src-tauri/src/menu.rs`), which lists them all with these paths,
 * and by a link in a block's text.
 */
export const entrypoints: readonly AppPage[] = [
  { title: 'Journals', href: '/journals/', in: 'sidebar' },
  { title: 'All entities', href: '/all/', in: 'sidebar' },
  { title: 'Graph', href: '/graph/', in: 'sidebar' },
  { title: 'Settings', href: '/settings/', in: 'menu' },
  { title: 'Trash', href: '/trash/', in: 'menu' },
  {
    title: 'Devices',
    href: '/devices/',
    in: 'settings',
    purpose: 'This device’s ID, and the devices it shares the graph with.',
  },
  {
    title: 'Graph counts',
    href: '/stats/',
    in: 'stats',
    purpose: 'How many blocks, entities, links and the rest the graph holds.',
  },
  {
    title: 'Virtual entities',
    href: '/virtual-entities/',
    in: 'stats',
    purpose: 'The names that are linked to but have no page, with how often.',
  },
  {
    title: 'Audit log',
    href: '/audit/',
    in: 'stats',
    needs: 'audit-log',
    purpose:
      'What the retained history says each device changed, and to which entity, and what compaction has dropped.',
  },
  {
    title: 'Sync',
    href: '/sync/',
    in: 'debugging',
    purpose: 'How this device stands with the others, and the network log.',
  },
  {
    title: 'Missing files',
    href: '/files/',
    in: 'debugging',
    needs: 'files',
    purpose:
      'The files in the graph that aren’t on this device yet, and which device each came from.',
  },
  {
    title: 'MCP activity',
    href: '/mcp-activity/',
    in: 'debugging',
    needs: 'mcp-server',
    purpose:
      'What an assistant has asked of this graph over MCP, and what each call changed.',
  },
  {
    title: 'Consistency check',
    href: '/check/',
    in: 'debugging',
    purpose: 'Whether what Quiddity derives from the graph agrees with it.',
  },
];

/**
 * Every page of the app that isn't an entity's. Each is a place the main pane
 * can be, so each is a step in its history. An address is recognised whether
 * or not the page is offered here, so a link to it goes somewhere.
 */
export const pages: readonly AppPage[] = [
  ...entrypoints,
  {
    title: 'About',
    href: ABOUT_PATH,
    in: 'settings',
    purpose: 'What Quiddity is built from, and each part’s licence.',
  },
  { title: 'Disambiguation', href: DISAMBIGUATE_PATH, in: 'links' },
];

/** The pages a link in a block's text may name by path, as `[text](/graph/)`. */
const APP_PAGES: string[] = entrypoints.map((e) => e.href);

/** The app page `href` names, as `Link` wants it, or null if it names none. */
export function appPage(href: string | undefined): string | null {
  const page = APP_PAGES.find((p) => href === p || href === p.slice(0, -1));
  return page ?? null;
}

/** What an app page is called, as the sidebar and the Go menu call it. */
export function appPageTitle(page: string): string | undefined {
  return entrypoints.find((e) => e.href === page)?.title;
}
