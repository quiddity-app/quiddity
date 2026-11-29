/**
 * Sets the app window's title. A webview doesn't take it from `document.title`,
 * so the shell's window is asked (it needs `core:window:allow-set-title`, in
 * `capabilities/default.json`). In a browser the tab follows `document.title`
 * and there is nothing more to do. A failure leaves the title as it was.
 */
export function setWindowTitle(title: string) {
  if (typeof window === 'undefined' || !('__TAURI_INTERNALS__' in window)) {
    return;
  }
  void import('@tauri-apps/api/window')
    .then(({ getCurrentWindow }) => getCurrentWindow().setTitle(title))
    .catch((error) => {
      console.info("Couldn't set the window's title", error);
    });
}

/**
 * Makes the tab's title `title` and keeps it so until the returned function is
 * called. Setting `document.title` once isn't enough: the layout's metadata
 * title is a `<title>` that React owns, and it writes "Quiddity" into it once
 * the page has hydrated, after a component's effect may already have run.
 * Anything that changes the title while this holds is put right; setting it to
 * what it already is changes nothing, so this can't loop.
 */
export function keepDocumentTitle(title: string): () => void {
  document.title = title;
  const observer = new MutationObserver(() => {
    if (document.title !== title) {
      document.title = title;
    }
  });
  observer.observe(document.head, {
    childList: true,
    characterData: true,
    subtree: true,
  });
  return () => {
    observer.disconnect();
  };
}
