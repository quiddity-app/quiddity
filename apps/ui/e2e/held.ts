// Playing a store on the other side of IPC, whose answers can be held back, and
// reading what the outline draws meanwhile.

import type { Page } from '@playwright/test';

export const hold = (page: Page) =>
  page.evaluate(() => window.__quiddityRemote!.holdAnswers());
export const release = (page: Page) =>
  page.evaluate(() => window.__quiddityRemote!.releaseAnswers());

/** The outline as drawn: each block's own text, nested as it is. */
export const drawn = (page: Page) =>
  page.locator('main article > ul').evaluate(function read(list): unknown[] {
    return [...list.children].map((row) => {
      const body = row.lastElementChild!;
      const text = body.querySelector(':scope > :first-child')!.textContent;
      const children = body.querySelector('ul');
      return children ? [text, read(children)] : [text];
    });
  });
