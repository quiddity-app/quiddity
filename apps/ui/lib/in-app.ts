/**
 * Whether the page is running in the app's webview: not in a browser, on the
 * published site, or being exported. It says who there is to talk to, such as
 * the window's title or the native menu. Whether a feature is offered is asked
 * of `lib/capabilities.ts` instead, since not every app offers every feature.
 */
export function inApp(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}
