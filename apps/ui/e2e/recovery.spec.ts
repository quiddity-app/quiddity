import { expect, test } from './fixtures';

// A graph that wouldn't open is one nothing can read, and React reports what
// each boundary catches.
test.use({ allowedErrors: [/couldn’t be opened/] });

test('a graph that opened shows no recovery screen', async ({ page }) => {
  await page.goto('/');
  await expect(
    page.getByRole('link', { name: 'Journals', exact: true }),
  ).toBeVisible();
  await expect(page.getByRole('alertdialog')).toHaveCount(0);
});

test("a graph that couldn't be opened says why, where, and that nothing is deleted", async ({
  page,
}) => {
  await page.goto('/?damaged');
  const dialog = page.getByRole('alertdialog', {
    name: /can’t open this device’s graph/,
  });
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText('/home/someone/graph');
  await expect(dialog).toContainText('unexpected end of data');
  await expect(dialog).toContainText('Nothing has been deleted');
  await expect(dialog.getByRole('button', { name: 'Try again' })).toBeFocused();
});

for (const button of [
  'Try again',
  'Start empty and sync',
  'Start a new graph',
]) {
  test(`${button} goes on, and the page starts over without the problem`, async ({
    page,
  }) => {
    await page.goto('/?damaged');
    await page
      .getByRole('alertdialog')
      .getByRole('button', { name: button })
      .click();
    // The shell has cleared the problem, so the reload has none to show.
    await expect(page.getByRole('alertdialog')).toHaveCount(0);
    expect(page.url()).not.toContain('damaged');
  });
}

test('each choice is what the shell is asked for', async ({ page }) => {
  await page.goto('/?damaged=stubborn');
  for (const [button, how] of [
    ['Try again', 'retry'],
    ['Start empty and sync', 'blank'],
    ['Start a new graph', 'fresh'],
  ]) {
    await page
      .getByRole('alertdialog')
      .getByRole('button', { name: button })
      .click();
    await expect(
      page.getByRole('alertdialog').getByRole('alert'),
    ).toContainText('permission denied');
    const asked = await page.evaluate(() => window.__quiddityRemote?.recovered);
    expect(asked?.at(-1)).toBe(how);
  }
});

test('when going on fails, it says why and the choices are still there', async ({
  page,
}) => {
  await page.goto('/?damaged=stubborn');
  await page
    .getByRole('alertdialog')
    .getByRole('button', { name: 'Start empty and sync' })
    .click();
  await expect(page.getByRole('alertdialog').getByRole('alert')).toContainText(
    'permission denied',
  );
  await expect(
    page.getByRole('alertdialog').getByRole('button', { name: 'Try again' }),
  ).toBeEnabled();
  await expect(page.getByRole('alertdialog')).toBeVisible();
});

test('Settings can be looked at, and recovery come back to', async ({
  page,
}) => {
  await page.goto('/?damaged');
  await page.getByRole('button', { name: 'Settings and debugging' }).click();
  await expect(page.getByRole('alertdialog')).toHaveCount(0);
  await expect(
    page.getByRole('heading', { name: 'Settings', level: 1 }),
  ).toBeVisible();

  const bar = page.getByRole('region', { name: 'Graph not open' });
  await expect(bar).toContainText('unexpected end of data');
  await page.getByRole('link', { name: 'Sync', exact: true }).click();
  await expect(
    page.getByRole('heading', { name: 'Sync', level: 1 }),
  ).toBeVisible();

  // What needs the graph says why there is none.
  await page.getByRole('link', { name: 'Journals', exact: true }).click();
  await expect(page.getByRole('main')).toContainText(
    'The graph couldn’t be opened: the snapshot is not valid',
  );

  await bar.getByRole('button', { name: 'Recovery options' }).click();
  await expect(page.getByRole('button', { name: 'Try again' })).toBeFocused();
});
