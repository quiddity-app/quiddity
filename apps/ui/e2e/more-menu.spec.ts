import { expect, openEntity, test } from './fixtures';

test('the More menu leads to Settings, which is not in the sidebar', async ({
  page,
}) => {
  await page.goto('/');
  await expect(
    page.getByRole('link', { name: 'Journals', exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole('link', { name: 'Settings', exact: true }),
  ).toHaveCount(0);

  const more = page.getByRole('button', { name: 'More' });
  await more.click();
  await expect(page.getByRole('menu', { name: 'More' })).toBeVisible();
  // Escape closes it and gives the focus back.
  await page.keyboard.press('Escape');
  await expect(page.getByRole('menu')).toHaveCount(0);
  await expect(more).toBeFocused();

  await more.click();
  // The pages about the app are behind it, not in the menu itself.
  for (const name of [
    'Devices',
    'Graph counts',
    'Virtual entities',
    'Audit log',
    'Sync',
    'Consistency check',
    'About',
    'Check for Updates',
  ]) {
    await expect(page.getByRole('menuitem', { name, exact: true })).toHaveCount(
      0,
    );
  }
  await page.getByRole('menuitem', { name: 'Settings', exact: true }).click();
  await expect(
    page.getByRole('heading', { name: 'Settings', level: 1 }),
  ).toBeVisible();
  await expect(page.getByRole('menu')).toHaveCount(0);
});

test('Settings links to About, Devices, and a page for each stat and debugging tool', async ({
  page,
}) => {
  await page.goto('/settings/');
  const main = page.locator('main');
  // Stats and Debugging are sections of their own, each with a page per function.
  for (const [section, links] of [
    ['The app', ['Devices', 'About']],
    ['Stats', ['Graph counts', 'Virtual entities', 'Audit log']],
    ['Debugging', ['Sync', 'Missing files', 'Consistency check']],
  ] as const) {
    const region = main.getByRole('region', { name: section, exact: true });
    for (const link of links) {
      await expect(
        region.getByRole('link', { name: link, exact: true }),
      ).toBeVisible();
    }
  }
  for (const [link, heading] of [
    ['About', 'About Quiddity'],
    ['Devices', 'Devices'],
    ['Graph counts', 'Graph counts'],
    ['Virtual entities', 'Virtual entities'],
    ['Audit log', 'Audit log'],
    ['Sync', 'Sync'],
    ['Missing files', 'Missing files'],
    ['Consistency check', 'Consistency check'],
  ]) {
    await main.getByRole('link', { name: link, exact: true }).click();
    await expect(
      page.getByRole('heading', { name: heading, level: 1 }),
    ).toBeVisible();
    await page.goBack();
    await expect(
      page.getByRole('heading', { name: 'Settings', level: 1 }),
    ).toBeVisible();
  }
});

test('the More menu sits to the right of search', async ({ page }) => {
  await page.goto('/');
  const search = page.getByRole('button', { name: /^Search/ });
  const more = page.getByRole('button', { name: 'More' });
  // The strip's other controls arrive as the page loads and move both, so
  // compare them together until they settle.
  await expect
    .poll(async () => {
      const [s, m] = await Promise.all([
        search.boundingBox(),
        more.boundingBox(),
      ]);
      return s !== null && m !== null && m.x >= s.x + s.width;
    })
    .toBe(true);
});

test('Delete Entity needs an entity to delete', async ({ page }) => {
  await page.goto('/journals/');
  await page.getByRole('button', { name: 'More' }).click();
  await expect(
    page.getByRole('menuitem', { name: 'Delete Entity' }),
  ).toBeDisabled();
});

test('Delete Entity asks first, then leaves the page and deletes it', async ({
  page,
}) => {
  await openEntity(page, 'Loro');
  const more = page.getByRole('button', { name: 'More' });
  await more.click();
  await page.getByRole('menuitem', { name: 'Delete Entity' }).click();
  const dialog = page.getByRole('alertdialog');
  await expect(dialog).toContainText('Delete “Loro”');

  // Cancel has the focus, and changes nothing.
  await expect(dialog.getByRole('button', { name: 'Cancel' })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(dialog).toHaveCount(0);
  await expect(
    page.getByRole('heading', { name: 'Loro', level: 1 }),
  ).toBeVisible();

  await more.click();
  await page.getByRole('menuitem', { name: 'Delete Entity' }).click();
  await dialog.getByRole('button', { name: 'Delete' }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page).not.toHaveURL(/\/entity\//);
  await expect(
    page.getByRole('heading', { name: 'Loro', level: 1 }),
  ).toHaveCount(0);
});

test('Settings offers no release channel where there is no app to update', async ({
  page,
}) => {
  await page.goto('/settings/');
  await expect(
    page.getByRole('heading', { name: 'The app', level: 2 }),
  ).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Updates' })).toHaveCount(0);
  await expect(page.getByRole('radio')).toHaveCount(0);
});
