import { expect, test, editBlock, editor, openEntity } from './fixtures';

/** Where the caret is, against the edges of the pane that scrolls. */
const caret = (page: import('@playwright/test').Page) =>
  page.evaluate(() => {
    const main = document.querySelector('main')!.getBoundingClientRect();
    const range = getSelection()!.getRangeAt(0);
    const box =
      range.getClientRects()[0] ??
      range.startContainer.parentElement!.getBoundingClientRect();
    return {
      top: Math.round(box.top - main.top),
      bottom: Math.round(main.bottom - box.bottom),
    };
  });

const scrollTop = (page: import('@playwright/test').Page) =>
  page.evaluate(() => document.querySelector('main')!.scrollTop);

test('the caret stays in view as Enter adds blocks past the bottom, without the page jumping back', async ({
  page,
}) => {
  await page.setViewportSize({ width: 1200, height: 600 });
  await openEntity(page, 'Reading list');
  await editBlock(page, 'Designing Data-Intensive Applications');
  await page.keyboard.press('End');
  let last = await scrollTop(page);
  for (let i = 0; i < 25; i++) {
    await page.keyboard.press('Enter');
    await expect(editor(page)).toHaveText('');
    // Before anything is typed into the new block. The scroll happens in
    // CodeMirror's next measure, a frame on, so wait for it rather than sample.
    await expect
      .poll(
        async () => {
          const { top, bottom } = await caret(page);
          return top >= 0 && bottom >= 0;
        },
        { message: `caret off the pane after Enter ${i}`, timeout: 1000 },
      )
      .toBe(true);
    const now = await scrollTop(page);
    expect(now, `scrolled back after Enter ${i}`).toBeGreaterThanOrEqual(last);
    last = now;
  }
});

test('Enter in the middle of a long page leaves the view where it was', async ({
  page,
}) => {
  await page.setViewportSize({ width: 1200, height: 600 });
  await openEntity(page, 'Reading list');
  await editBlock(page, 'Designing Data-Intensive Applications');
  await page.keyboard.press('End');
  for (let i = 0; i < 25; i++) {
    await page.keyboard.press('Enter');
    await page.keyboard.type(`line ${i}`);
  }
  await page.keyboard.press('Escape');
  await page.evaluate(() => (document.querySelector('main')!.scrollTop = 400));
  await page.getByText('line 8', { exact: true }).click();
  await page.keyboard.press('End');
  const before = await scrollTop(page);
  await page.keyboard.press('Enter');
  await expect(editor(page)).toHaveText('');
  expect(await scrollTop(page)).toBe(before);
});

// The screen-reader-only live regions are absolutely positioned. With no
// positioned ancestor they escape the shell's `overflow-hidden` and lengthen
// the document, which then grows a scroll bar of its own that scrolls the whole
// shell out of view.
test('the window itself never scrolls, even with the live region below the fold', async ({
  page,
}) => {
  // Short enough that the page's live region, under its outline, is off screen.
  await page.setViewportSize({ width: 1200, height: 200 });
  await openEntity(page, 'Reading list');
  const extent = () =>
    page.evaluate(() => ({
      scroll: document.documentElement.scrollHeight,
      client: document.documentElement.clientHeight,
    }));
  const { scroll, client } = await extent();
  expect(scroll).toBe(client);
});

test('the shell never scrolls, whatever is scrolled into view inside it', async ({
  page,
}) => {
  await page.goto('/all/');
  const main = page.locator('main');
  const top = () => main.evaluate((e) => e.getBoundingClientRect().top);
  const before = await top();

  // Something absolutely positioned below the window makes the shell's
  // overflow scrollable, and scrolling it into view is what focus does.
  await page.evaluate(() => {
    const shell = document.querySelector('main')!.closest('div.h-dvh')!;
    const far = document.createElement('div');
    far.style.cssText = `position:absolute;left:0;width:10px;height:10px;top:${window.innerHeight + 200}px`;
    shell.append(far);
    far.scrollIntoView();
  });

  expect(await top()).toBe(before);
});

test('the shell has nothing to scroll to, even with the live region below the fold', async ({
  page,
}) => {
  await page.setViewportSize({ width: 1200, height: 200 });
  await openEntity(page, 'Reading list');
  const extent = () =>
    page.evaluate(() => {
      const shell = document.querySelector('main')!.closest('div.h-dvh')!;
      return { scroll: shell.scrollHeight, client: shell.clientHeight };
    });
  const { scroll, client } = await extent();
  expect(scroll).toBe(client);
});
