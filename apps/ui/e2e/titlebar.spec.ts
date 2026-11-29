import { titlebarOverlay } from '../lib/titlebar';

import { expect, test } from './fixtures';

const MAC =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)';
const WINDOWS = 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36';
const LINUX = 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15';

test('only the macOS app has its title bar over the page', () => {
  expect(titlebarOverlay(MAC, true)).toBe(true);
  // A browser's title bar is its own.
  expect(titlebarOverlay(MAC, false)).toBe(false);
  expect(titlebarOverlay(WINDOWS, true)).toBe(false);
  expect(titlebarOverlay(LINUX, true)).toBe(false);
});

test('the page keeps the top clear for an overlaid title bar, and only then', async ({
  page,
}) => {
  await page.goto('/all/');
  const shell = page
    .locator('body > div')
    .filter({ has: page.locator('main') });
  const top = () => shell.evaluate((e) => getComputedStyle(e).paddingTop);

  // A browser has no title bar of the page's to leave room for, and no strip.
  await expect(page.locator('[data-tauri-drag-region]')).toHaveCount(0);
  expect(await top()).toBe('0px');

  // What the app sets on the root in the macOS window.
  await page.evaluate(() => {
    document.documentElement.dataset.titlebar = 'overlay';
  });
  expect(await top()).toBe('28px');
});
