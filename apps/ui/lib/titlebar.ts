/**
 * Whether the app's window draws the page under its title bar, as the macOS
 * window does (`titleBarStyle: "Overlay"` in `tauri.conf.json`, which other
 * platforms ignore). The page then keeps the top of itself clear for the
 * window's controls and gives the bar something to drag by.
 *
 * `inApp` is whether the page is running in the app and not a browser, whose
 * title bar is its own.
 */
export function titlebarOverlay(userAgent: string, inApp: boolean): boolean {
  return inApp && userAgent.includes('Macintosh');
}
