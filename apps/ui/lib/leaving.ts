/**
 * Lets go of the block being edited, which settles it as leaving it does, and
 * takes no more from the user: what they typed after the last push would be
 * lost with the page. Nothing undoes it, as the page is going.
 */
export function stopEditing() {
  if (document.activeElement instanceof HTMLElement) {
    document.activeElement.blur();
  }
  document.documentElement.inert = true;
  // Inert leaves the keys that work wherever the focus is, undo say.
  for (const kind of ['keydown', 'paste', 'drop']) {
    window.addEventListener(
      kind,
      (event) => {
        event.preventDefault();
        event.stopImmediatePropagation();
      },
      { capture: true },
    );
  }
}

/**
 * Saves what was typed when the app is about to close. The shell holds the
 * closing and sends `flush` (`apps/app/src-tauri/src/leaving.rs`); `save`
 * pushes what the page hasn't sent and says whether it all got there, and the
 * shell is told with `flushed` if so, which lets it save the graph and go.
 * Otherwise it isn't told, and gives up after a few seconds: a failure here
 * costs that delay, and not the edits.
 */
export function listenForFlush(save: () => Promise<boolean>) {
  void Promise.all([
    import('@tauri-apps/api/event'),
    import('@tauri-apps/api/core'),
  ])
    .then(([{ listen }, { invoke }]) =>
      listen('flush', () => {
        void save()
          .then((sent) => (sent ? invoke('flushed') : undefined))
          .catch((error) => {
            console.error("Couldn't save before closing", error);
          });
      }),
    )
    .catch((error) => {
      console.info("Couldn't listen for the app closing", error);
    });
}
