import { expect, test } from './fixtures';

import type { Page } from '@playwright/test';

/**
 * Keeps the engine from arriving, so the graph stays unloaded until the
 * returned function is called: a start that takes as long as a test likes.
 */
async function holdGraph(page: Page): Promise<() => void> {
  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route('**/*.wasm', async (route) => {
    await held;
    await route.continue();
  });
  return release;
}

const more = (page: Page) => page.getByRole('button', { name: 'More' });

const openSettings = async (page: Page) => {
  await more(page).click();
  await page.getByRole('menuitem', { name: 'Settings' }).click();
};

test('the More menu is there before the graph is, and stays put', async ({
  page,
}) => {
  const release = await holdGraph(page);
  await page.goto('/');
  await expect(more(page)).toBeVisible();
  const before = await more(page).boundingBox();

  await more(page).click();
  await expect(
    page.getByRole('menuitem', { name: 'Delete Entity' }),
  ).toBeDisabled();
  await expect(page.getByRole('menuitem', { name: 'Settings' })).toBeEnabled();

  release();
  await page.keyboard.press('Escape');
  await expect(
    page.getByRole('main').locator('[data-block-text]').first(),
  ).toBeVisible();
  expect(await more(page).boundingBox()).toEqual(before);
});

test('the Sync log can be read while the graph is still loading', async ({
  page,
}) => {
  const release = await holdGraph(page);
  await page.goto('/');
  await openSettings(page);
  await page.getByRole('link', { name: 'Sync', exact: true }).click();
  await expect(
    page.getByRole('heading', { name: 'Network log' }),
  ).toBeVisible();
  await expect(page.getByText('Connected', { exact: true })).toHaveCount(0);

  release();
  await expect(page.getByText('Connected', { exact: true })).toBeVisible();
});

test('the consistency check says what it is before it can run', async ({
  page,
}) => {
  const release = await holdGraph(page);
  await page.goto('/');
  await openSettings(page);
  await page.getByRole('link', { name: 'Consistency check' }).click();
  const run = page.getByRole('button', { name: 'Run check' });
  await expect(run).toBeDisabled();

  release();
  await expect(run).toBeEnabled();
});

test.describe('a graph that fails to load', () => {
  // The failure is what is being tested, and React reports what is caught.
  test.use({ allowedErrors: [/./] });

  test('leaves Settings and the debug pages to be read', async ({ page }) => {
    await page.route('**/*.wasm', (route) => route.abort());
    await page.goto('/');
    await expect(page.getByText('Quiddity didn’t start')).toBeVisible();
    await expect(
      page.getByRole('heading', { name: 'Something went wrong' }),
    ).toBeVisible();
    await page.getByRole('button', { name: 'Dismiss' }).click();

    await openSettings(page);
    await expect(
      page.getByRole('heading', { name: 'Settings', level: 1 }),
    ).toBeVisible();
    await page.getByRole('link', { name: 'Sync', exact: true }).click();
    await expect(
      page.getByRole('heading', { name: 'Network log' }),
    ).toBeVisible();

    await openSettings(page);
    await page.getByRole('link', { name: 'Consistency check' }).click();
    await expect(
      page.getByRole('heading', { name: 'Consistency check', level: 1 }),
    ).toBeVisible();
    await expect(more(page)).toBeVisible();
  });
});
