import { expect, openEntity, test } from './fixtures';

// The entity history is the right pane's audit log for the main entity, shown
// from the More menu beside the page graph.

// The made-up graph is built as the page loads, and changes are dated to the
// second: a load that ran across the turn of one would split the change that
// made the graph, leaving only its start as the oldest in a history. The clock
// is held still so that all of it happens in one second.
const loaded = new Date('2026-01-15T12:00:00Z');

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(loaded);
});

test('entity history needs an entity to be about', async ({ page }) => {
  await page.goto('/journals/');
  await page.getByRole('button', { name: 'More' }).click();
  await expect(
    page.getByRole('menuitem', { name: 'Show Entity History' }),
  ).toBeDisabled();
});

test('entity history lists the edits made to the page, and closes', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  // Later, so that the edit is a change of its own and not part of the seeding.
  await page.clock.setFixedTime(new Date(loaded.getTime() + 60_000));
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  // In one go: what is typed across the turn of a second is two changes.
  await page.keyboard.insertText(' and audited');
  await page.keyboard.press('Escape');

  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Show Entity History' }).click();
  const pane = page.getByRole('region', { name: 'Entity history' });
  await expect(pane.getByRole('status')).toHaveText(
    'History has not been compacted: every change is kept.',
  );
  await expect(pane.getByRole('listitem')).not.toHaveCount(0);
  await expect(pane).toContainText(/\d+ edits? by/);

  // The newest is the edit just made, and is to this page alone.
  const newest = pane.getByRole('listitem').first();
  await newest.getByRole('button', { name: 'Show changes' }).click();
  await expect(newest.getByRole('insertion')).toHaveText(' and audited');
  // The oldest made the whole graph, of which only this page is shown.
  const oldest = pane.locator('div > ul > li').filter({
    hasText: 'with blocks created',
  });
  await oldest.last().getByRole('button', { name: 'Show changes' }).click();
  await expect(oldest.last()).toContainText('Added');
  await expect(oldest.last()).toContainText(
    /\d+ blocks changed in other entities\./,
  );

  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Hide Entity History' }).click();
  await expect(pane).toHaveCount(0);
});

test('changes left open are not carried over to another entity', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Show Entity History' }).click();
  // The change that made the whole graph is in the history of every entity.
  const oldest = page
    .getByRole('region', { name: 'Entity history' })
    .locator('div > ul > li')
    .filter({ hasText: 'with blocks created' })
    .last();
  await oldest.getByRole('button', { name: 'Show changes' }).click();
  await expect(oldest).toContainText('Local-first');

  await page
    .locator('main article')
    .getByRole('link', { name: 'Loro', exact: true })
    .first()
    .click();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Loro');
  await expect(
    oldest.getByRole('button', { name: 'Show changes' }),
  ).toBeVisible();
  await expect(oldest).not.toContainText('Local-first');
});
