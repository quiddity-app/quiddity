import { expect, test, editBlock, mainBlocks, openEntity } from './fixtures';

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

test('typing in a block another device has deleted shows what the graph has, and goes on', async ({
  page,
}) => {
  await openEntity(page, 'Reading list');
  await editBlock(page, 'Designing Data-Intensive Applications');
  await page.keyboard.press('End');
  await page.keyboard.type(' 2e');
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
