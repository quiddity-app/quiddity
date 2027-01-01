import {
  clickAway,
  editBlock,
  editor,
  expect,
  mainBlocks,
  openEntity,
  test,
} from './fixtures';

import type { Page } from '@playwright/test';

/** Opens the list of every entity, and waits for the graph to be in it. */
async function openAll(page: Page) {
  await page.goto('/all/');
  const main = page.locator('main');
  await expect(
    main.getByRole('link', { name: 'Quiddity', exact: true }).first(),
  ).toBeVisible();
  return main;
}

test('changes from another device appear without reloading', async ({
  page,
}) => {
  const main = await openAll(page);
  const arrived = main.getByRole('link', {
    name: 'From another device',
    exact: true,
  });
  await expect(arrived).toHaveCount(0);

  await page.evaluate(() => {
    window.__quiddityRemote!.createEntity('From another device');
  });
  await expect(arrived.first()).toBeVisible();
});

test('a page that has joined no graph makes nothing until one arrives', async ({
  page,
}) => {
  await page.goto('/all/?blank');
  await expect(page.getByRole('button', { name: /search/i })).toBeVisible();
  const main = page.locator('main');
  await page.waitForFunction(() => window.__quiddityRemote);
  // Long enough for an edit made on load to have been pushed.
  await page.waitForTimeout(1500);
  expect(await page.evaluate(() => window.__quiddityRemote!.typed.length)).toBe(
    0,
  );

  await page.evaluate(() => {
    window.__quiddityRemote!.createEntity('From another device');
  });
  await expect(
    main
      .getByRole('link', { name: 'From another device', exact: true })
      .first(),
  ).toBeVisible();
});

/** Leaves the editor open, with ` 2e` typed at the end of a block. */
async function typeInReadingList(page: Page) {
  await openEntity(page, 'Reading list');
  await editBlock(page, 'Designing Data-Intensive Applications');
  await page.keyboard.press('End');
  await page.keyboard.type(' 2e');
}

test('typing in a block another device has deleted shows what the graph has, and goes on', async ({
  page,
}) => {
  await typeInReadingList(page);
  await page.evaluate(() => {
    // The other device's copy is as seeded, without the typing.
    window.__quiddityRemote!.deleteBlock(
      'Reading list',
      'Designing Data-Intensive Applications',
    );
  });
  // The block is gone, but the editor still has the typing; the next key is
  // the splice that fails.
  await page.keyboard.type('x');
  await expect(
    page.getByText('Designing Data-Intensive Applications'),
  ).toHaveCount(0);
  await page.keyboard.press('Escape');
  expect(await mainBlocks(page)).toEqual(['Notes on loro and other CRDTs']);
  // The store had all that was typed, so nothing is said to be lost.
  await expect(page.getByText('deleted on another device')).toHaveCount(0);
});

test('changes that rest on some that never arrived are asked for again', async ({
  page,
}) => {
  const main = await openAll(page);
  await page.evaluate(() => {
    window.__quiddityRemote!.createUnsent('Lost on the way');
    window.__quiddityRemote!.createEntity('Sent after it');
  });
  for (const name of ['Lost on the way', 'Sent after it']) {
    await expect(
      main.getByRole('link', { name, exact: true }).first(),
    ).toBeVisible();
  }
});

test('closing the app settles the block being typed in behind another window', async ({
  page,
}) => {
  await typeInReadingList(page);
  await expect(editor(page)).toBeVisible();
  // An update finishing while the user is elsewhere: the page's blur is then
  // taken for the window's.
  await page.evaluate(() => {
    document.hasFocus = () => false;
  });
  expect(await page.evaluate(() => window.__quiddityRemote!.close())).toBe(
    true,
  );
  await expect(editor(page)).toHaveCount(0);
});

test('closing the app settles the block being typed in and takes no more', async ({
  page,
}) => {
  await typeInReadingList(page);
  const block = page
    .locator('main')
    .getByText('Designing Data-Intensive Applications 2e');
  const before = await page.evaluate(
    () => window.__quiddityRemote!.typed.length,
  );
  // The shell asks, and the user goes on typing while it waits.
  const sent = page.evaluate(() => window.__quiddityRemote!.close());
  await page.keyboard.type(' and more');
  await page.keyboard.press('ControlOrMeta+z');
  expect(await sent).toBe(true);

  const pushes = await page.evaluate(
    () => window.__quiddityRemote!.typed.length,
  );
  expect(pushes).toBeGreaterThan(before);
  await expect(block.first()).toBeVisible();
  await expect(page.getByText('and more')).toHaveCount(0);
  // Nothing was held back for a push that would come too late.
  await page.waitForTimeout(1200);
  expect(await page.evaluate(() => window.__quiddityRemote!.typed.length)).toBe(
    pushes,
  );
});

test('once the shell has everything, nothing more is sent', async ({
  page,
}) => {
  await openEntity(page, 'Loro');
  await page.waitForFunction(() => window.__quiddityRemote);
  // Enough nodes that the page's note of what the shell has, built up as
  // updates arrive, is written in another order from its own version.
  await page.evaluate(() => {
    window.__quiddityRemote!.createFromStrangers(100);
  });
  const block = 'A CRDT library. Documents are movable trees of text.';
  const pushes = () =>
    page.evaluate(() => window.__quiddityRemote!.typed.length);
  await editBlock(page, block);
  await page.keyboard.press('End');
  await page.keyboard.type(' Typed.');
  await clickAway(page);
  await page.waitForTimeout(1500);
  const sent = await pushes();
  expect(sent).toBeGreaterThan(0);
  // Editing the block and leaving it changes nothing, though both ask for
  // whatever is unsent to be sent.
  await editBlock(page, `${block} Typed.`);
  await clickAway(page);
  await page.waitForTimeout(500);
  expect(await pushes()).toBe(sent);
});
