import { expect, test, type Page } from '@playwright/test';

import { report, type Results } from './results';

// How long the operations on an outline that may wait for the store take to be
// drawn: opening a page, adding a block, pasting and undo. Typing is not among
// them, since the page draws that itself. Each is set off and timed from inside
// the page, so that what is timed is the page and not Playwright's round trips.
//
//   pnpm ui build && pnpm ui bench

const sizes = [200, 1000];
const RUNS = 15;
const NANOSECONDS = 1e6;

const results: Results = {};

test.afterAll(() => {
  report(results);
});

type Operation = 'open' | 'add' | 'paste' | 'undo';

const blocks = (page: Page) => page.locator('main [data-block-text]');

/** Sets an operation off and resolves with the milliseconds until the page has
 * what it leads to, laid out. */
function time(page: Page, operation: Operation, count: number) {
  return page.evaluate(
    ({ operation, count }) =>
      new Promise<number>((resolve, reject) => {
        const main = document.querySelector('main')!;
        const drawn = () => main.querySelectorAll('[data-block-text]').length;
        const button = (name: string) =>
          [
            ...document.querySelectorAll<HTMLElement>('main button, main a'),
          ].findLast((e) => e.textContent.trim() === name)!;
        const done = {
          open: () => drawn() >= count,
          add: () => document.activeElement?.closest('.cm-content') !== null,
          // Until the editor has moved to the last block pasted: the count alone
          // is met as soon as the editor leaves the block it was in.
          paste: () =>
            document.querySelector('.cm-content')?.textContent === 'two',
          undo: () => drawn() <= count,
        }[operation];
        const start = () => {
          switch (operation) {
            case 'open': {
              button('Reading list').click();

              break;
            }
            case 'add': {
              button('+ Add a block').click();

              break;
            }
            case 'undo': {
              document.body.dispatchEvent(
                new KeyboardEvent('keydown', {
                  key: 'z',
                  ctrlKey: true,
                  bubbles: true,
                  cancelable: true,
                }),
              );

              break;
            }
            default: {
              const clipboard = new DataTransfer();
              clipboard.setData('text/plain', '- one\n- two');
              document.querySelector('.cm-content')!.dispatchEvent(
                new ClipboardEvent('paste', {
                  clipboardData: clipboard,
                  bubbles: true,
                  cancelable: true,
                }),
              );
            }
          }
        };
        // Nothing of one sample may be left to run during the next.
        const finished = new AbortController();
        const timeout = setTimeout(() => {
          observer.disconnect();
          finished.abort();
          reject(new Error(`${operation} was never drawn`));
        }, 10_000);
        let began = 0;
        const check = () => {
          if (done()) {
            observer.disconnect();
            finished.abort();
            clearTimeout(timeout);
            // Lays out what has just been put there.
            main.getBoundingClientRect();
            resolve(performance.now() - began);
          }
        };
        const observer = new MutationObserver(check);
        observer.observe(document.body, {
          subtree: true,
          childList: true,
          characterData: true,
        });
        // Focus doesn't mutate anything.
        document.addEventListener('focusin', check, {
          signal: finished.signal,
        });
        began = performance.now();
        start();
      }),
    { operation, count },
  );
}

/** Opens the made-up "Reading list" and fills it to `size` blocks. */
async function fill(page: Page, size: number) {
  await page.goto('/all/');
  await page.getByRole('link', { name: 'Reading list' }).first().click();
  await expect(blocks(page).first()).toBeVisible();
  const had = await blocks(page).count();
  await blocks(page).last().click();
  await page.keyboard.press('End');
  await page.keyboard.press('Enter');
  await page.locator('.cm-content').evaluate(
    (editor, lines) => {
      const clipboard = new DataTransfer();
      clipboard.setData('text/plain', lines);
      editor.dispatchEvent(
        new ClipboardEvent('paste', {
          clipboardData: clipboard,
          bubbles: true,
          cancelable: true,
        }),
      );
    },
    Array.from(
      { length: size - had },
      (_, i) => `- Block ${i} of some text, [[Reading list]]`,
    ).join('\n'),
  );
  // The editor moves to the last block pasted once the store has answered. Any
  // earlier and Escape would leave an editor that is about to be replaced.
  await expect(page.locator('.cm-content')).toContainText(
    `Block ${size - had - 1} of some text`,
  );
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await expect(page.locator('.cm-content')).toHaveCount(0);
  return blocks(page).count();
}

for (const size of sizes) {
  test(`outline of ${size} blocks`, async ({ page }) => {
    const count = await fill(page, size);
    const runs: Record<Operation, number[]> = {
      open: [],
      add: [],
      paste: [],
      undo: [],
    };
    for (let i = 0; i < RUNS; i++) {
      await page.locator('a[href="/all/"]').first().click();
      await expect(blocks(page)).toHaveCount(0);
      await expect(
        page.locator('main').getByRole('link', { name: 'Reading list' }),
      ).not.toHaveCount(0);
      runs.open.push(await time(page, 'open', count));

      runs.add.push(await time(page, 'add', count));
      // The empty block goes again.
      await page.keyboard.press('Backspace');
      await page.keyboard.press('Escape');
      await expect(blocks(page)).toHaveCount(count);

      await blocks(page).first().click();
      await page.keyboard.press('End');
      runs.paste.push(await time(page, 'paste', count));
      await page.keyboard.press('Escape');
      await page.keyboard.press('Escape');
      await expect(page.locator('.cm-content')).toHaveCount(0);
      runs.undo.push(await time(page, 'undo', count));
      await expect(blocks(page)).toHaveCount(count);
    }
    const rows = Object.entries(runs).map(([operation, times]) => {
      const sorted = [...times].sort((a, b) => a - b);
      const at = (q: number) =>
        sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))]!;
      results[`outline/${size} blocks/${operation}`] = [
        {
          // Only the median has a metric: a 95th percentile of so few runs is
          // the worst of them, which is mostly the runner.
          measures: { latency: { median: at(0.5) * NANOSECONDS } },
        },
      ];
      return {
        operation,
        'median ms': +at(0.5).toFixed(1),
        'p95 ms': +at(0.95).toFixed(1),
      };
    });
    console.log(`\n${count} blocks`);
    console.table(rows);
  });
}
