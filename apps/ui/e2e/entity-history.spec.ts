import { expect, openEntity, test } from './fixtures';

// The entity history is the right pane's audit log for the main entity, shown
// from the More menu beside the page graph.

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
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  await page.keyboard.type(' and audited');
  await page.keyboard.press('Escape');

  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Show Entity History' }).click();
  const pane = page.getByRole('region', { name: 'Entity history' });
  await expect(pane.getByRole('status')).toHaveText(
    'History has not been compacted: every change is kept.',
  );
  await expect(pane.getByRole('listitem')).not.toHaveCount(0);
  await expect(pane).toContainText(/\d+ edits? by/);

  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Hide Entity History' }).click();
  await expect(pane).toHaveCount(0);
});
