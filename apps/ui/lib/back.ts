import { inApp } from './in-app';

/**
 * What Android's back gesture does. It undoes the latest thing standing over
 * the page (a menu, a dialog, the drawer), then steps back through the main
 * pane's own history (`lib/history.ts`), and leaves the app when there is
 * nothing left to do.
 *
 * Leaving is the system's: the shell is only listened to while there is
 * something to do here, so that otherwise the gesture is Android's from the
 * start, animation and all.
 */
type Undo = () => void;

/** The bottom of the pile: stepping back a page. */
interface Pages {
  /** Whether there is a page to go back to. */
  can: () => boolean;
  go: () => void;
}

/** Where the gesture is heard from. Resolves to what stops it being heard. */
interface Gestures {
  listen: (pressed: () => void) => Promise<() => Promise<void>>;
}

declare global {
  interface Window {
    /** Plays the shell in a browser test. */
    __quiddityBackGesture?: Gestures;
  }
}

const LISTENER = 'quiddity.back-listener';

/**
 * Tauri's `back-button` event. Its listeners belong to the activity and not to
 * the page, so one left by a page since reloaded would go on taking the gesture
 * and give it to nobody. Which it was is kept for the next page to remove.
 */
const shell: Gestures = {
  listen: async (pressed) => {
    const { onBackButtonPress } = await import('@tauri-apps/api/app');
    const listener = await onBackButtonPress(pressed);
    sessionStorage.setItem(LISTENER, String(listener.channelId));
    return async () => {
      await listener.unregister();
      sessionStorage.removeItem(LISTENER);
    };
  },
};

function failed(error: unknown) {
  console.warn("Couldn't change who hears the back gesture", error);
}

async function removeLeftover() {
  const left = sessionStorage.getItem(LISTENER);
  if (left === null) {
    return;
  }
  try {
    const { PluginListener } = await import('@tauri-apps/api/core');
    await new PluginListener('app', 'back-button', Number(left)).unregister();
    sessionStorage.removeItem(LISTENER);
  } catch (error) {
    failed(error);
  }
}

function findGestures(): Gestures | undefined {
  if (typeof window === 'undefined') {
    return undefined;
  }
  if (window.__quiddityBackGesture) {
    return window.__quiddityBackGesture;
  }
  return inApp() && navigator.userAgent.includes('Android') ? shell : undefined;
}

const gestures = findGestures();
const open: Undo[] = [];
let pages: Pages | undefined;
let wanted = false;
let stop: (() => Promise<void>) | undefined;

/** Each change waits for the last, so the listener ends up as last wanted. */
let settled = Promise.resolve();

async function settle() {
  if (wanted && !stop) {
    stop = await gestures?.listen(pressed);
  } else if (!wanted && stop) {
    const stopping = stop;
    stop = undefined;
    await stopping();
  }
}

/** Listens, or stops, if whether there is anything to go back from has changed. */
export function backChanged() {
  const want = open.length > 0 || (pages?.can() ?? false);
  if (!gestures || want === wanted) {
    return;
  }
  wanted = want;
  settled = settled.then(settle).catch(failed);
}

function pressed() {
  const undo = open.at(-1);
  if (undo) {
    undo();
  } else {
    pages?.go();
  }
  backChanged();
}

/** Has back do `undo` before anything it would have done until now. Returns what stops that. */
export function onBack(undo: Undo): () => void {
  open.push(undo);
  backChanged();
  return () => {
    open.splice(open.lastIndexOf(undo), 1);
    backChanged();
  };
}

/** Says how to go back a page, for when nothing is open. Returns what stops that. */
export function setPages(next: Pages): () => void {
  pages = next;
  backChanged();
  return () => {
    if (pages === next) {
      pages = undefined;
      backChanged();
    }
  };
}

function start() {
  if (gestures === shell) {
    settled = settled.then(removeLeftover);
  }
  // With nobody listening, Tauri steps through the webview's history before it
  // lets the gesture leave the app. The app has its own history, so the
  // webview's is given only the one entry. This is before Next wraps
  // `pushState`, so what it wraps is this.
  const replace = window.history.replaceState.bind(window.history);
  window.history.pushState = replace;
}

if (gestures) {
  start();
}
