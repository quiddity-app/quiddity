/**
 * The version of the app the page is running in, as the shell reports it (a
 * release stamps it through Tauri's `--config`, see docs/Releases.md). The UI is
 * built once for every app, so it can't carry the number itself. A browser tab
 * and the published site have no app and so no version: null. A failure to ask
 * is logged at info and also null, since a missing line is no reason to break
 * the page that shows it.
 */
export async function appVersion(): Promise<string | null> {
  if (typeof window === 'undefined' || !('__TAURI_INTERNALS__' in window)) {
    return null;
  }
  try {
    const { getVersion } = await import('@tauri-apps/api/app');
    return await getVersion();
  } catch (error) {
    console.info("Couldn't ask the app for its version", error);
    return null;
  }
}
