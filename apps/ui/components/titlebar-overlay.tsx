'use client';

import { useEffect, useSyncExternalStore } from 'react';

import { inApp } from '@/lib/in-app';
import { titlebarOverlay } from '@/lib/titlebar';

const subscribe = () => () => {};

/**
 * In the macOS app the window draws its title bar over the page, so the page
 * is the title bar's colour whatever theme it is in. This keeps the top of the
 * shell clear for it (`--inset-top`, from the attribute set here) and puts a
 * strip there that moves the window, which a webview covering the whole window
 * otherwise doesn't. Elsewhere it draws nothing.
 *
 * Decided in the browser, not on the server: a static export has no window to
 * ask. The page is padded a moment after its first paint for that reason.
 */
export function TitlebarOverlay() {
  const overlay = useSyncExternalStore(
    subscribe,
    () => titlebarOverlay(navigator.userAgent, inApp()),
    () => false,
  );
  useEffect(() => {
    if (!overlay) {
      return;
    }
    const root = document.documentElement;
    root.dataset.titlebar = 'overlay';
    return () => {
      delete root.dataset.titlebar;
    };
  }, [overlay]);
  if (!overlay) {
    return null;
  }
  // Tauri's own script starts the drag (and maximises on a double click) for
  // this element, which is why the capabilities allow both.
  return (
    <div
      data-tauri-drag-region
      aria-hidden
      className="fixed inset-x-0 top-0 h-(--titlebar-inset)"
    />
  );
}
