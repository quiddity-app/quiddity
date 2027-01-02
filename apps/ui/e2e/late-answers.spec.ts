import {
  clickAway,
  editor,
  expect,
  openEntity,
  openSearch,
  searched,
  test,
} from './fixtures';

import type { Page } from '@playwright/test';

// The replica in the page answers at once. A store on the other side of IPC
// won't, so these hold the answers back and let them go when they choose to.

const hold = (page: Page) =>
  page.evaluate(() => window.__quiddityRemote!.holdAnswers());
const release = (page: Page) =>
  page.evaluate(() => window.__quiddityRemote!.releaseAnswers());

async function typeAtEnd(page: Page, text: string) {
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  await page.keyboard.type(text);
}

test.beforeEach(async ({ page }) => {
  await openEntity(page, 'Quiddity');
});

test('a character is on screen before anything has answered it', async ({
  page,
}) => {
  await hold(page);
  await typeAtEnd(page, ' [[Lor');
  await expect(editor(page)).toContainText('[[Lor]]');
  await searched(page);
  await expect(page.getByRole('option')).toHaveCount(0);

  await release(page);
  await expect(page.getByRole('option').first()).toContainText('Loro');
});

test('a key pressed before the list is there is the text’s, and chooses nothing', async ({
  page,
}) => {
  await hold(page);
  await typeAtEnd(page, ' [[Lor');
  await page.keyboard.press('ArrowDown');

  // With no list to move through it went to the next block, and nothing was
  // written into the link that was left.
  await expect(editor(page)).toContainText('Built on');
  await release(page);
  await clickAway(page);
  const outline = page.locator('main article > ul');
  await expect(outline).toContainText('second brain. Lor');
  await expect(page.getByRole('option')).toHaveCount(0);
});

test('an answer to what has since changed is not shown', async ({ page }) => {
  await hold(page);
  await typeAtEnd(page, ' [[Lor');
  await searched(page);
  await page.keyboard.press('Backspace');
  await page.keyboard.press('Backspace');
  await page.keyboard.press('Backspace');
  await page.keyboard.type('Read');
  await release(page);
  await expect(page.getByRole('option').first()).toContainText('Reading list');
  await expect(page.getByRole('option', { name: /^Loro/ })).toHaveCount(0);
});

test('nothing is chosen from a list that is behind what is typed', async ({
  page,
}) => {
  await typeAtEnd(page, ' [[Lor');
  const options = page.getByRole('option');
  await expect(options.first()).toContainText('Loro');

  await hold(page);
  await page.keyboard.type('x');
  await page.keyboard.press('ArrowDown');
  await expect(editor(page)).toContainText('[[Lorx]]');
  await release(page);
});

test('Enter takes nothing from a list of keys that is behind what is typed', async ({
  page,
}) => {
  await openEntity(page, 'CRDT');
  await page
    .locator('main article [data-properties-block] [data-block-text]')
    .first()
    .click();
  await page.keyboard.press('End');
  await page.keyboard.press('Shift+Enter');
  await page.keyboard.type('mer');
  const list = page.getByRole('listbox');
  await expect(list.getByRole('option', { name: /^merges/ })).toBeVisible();

  await hold(page);
  await page.keyboard.type('g');
  await page.keyboard.press('Enter');
  await expect(editor(page)).toContainText('merg');
  await expect(editor(page)).not.toContainText('merges:: merg');

  await release(page);
  await expect(list.getByRole('option', { name: /^merges/ })).toBeVisible();
  await searched(page);
  await page.keyboard.press('Enter');
  await expect(editor(page)).toContainText('merg');
  await expect(list).toHaveCount(0);
  await clickAway(page);
});

test('search shows what it finds when it is found', async ({ page }) => {
  await hold(page);
  await openSearch(page);
  await page.keyboard.type('Loro');
  const panel = page.getByRole('dialog', { name: 'Search' });
  await searched(page);
  // Only the offer to make one is there, which needs no answer.
  await expect(panel.getByRole('option')).toHaveText([/^Create entity/]);

  await release(page);
  await expect(panel.getByRole('option').first()).toContainText('Loro');
});

test('references stay up while newer ones are fetched', async ({ page }) => {
  await openEntity(page, 'Loro');
  const linked = page.getByRole('region', { name: 'Linked references' });
  await expect(linked).toContainText('Built on');

  await hold(page);
  await page.evaluate(() =>
    window.__quiddityRemote!.typeBefore(
      'Quiddity',
      'Built on [[Loro]] and [[iroh]].',
      'Built',
      'Proudly ',
    ),
  );
  await searched(page);
  await expect(linked).toContainText('Built on');
  await expect(linked).not.toContainText('Proudly');

  await release(page);
  await expect(linked).toContainText('Proudly Built on');
});

test('references to the page before are not shown on the next', async ({
  page,
}) => {
  const linked = page.getByRole('region', { name: 'Linked references' });
  await expect(linked).toContainText('Worked on');

  await hold(page);
  await page
    .locator('main article > ul')
    .getByRole('link', { name: 'iroh' })
    .click();
  await expect(
    page.getByRole('heading', { name: 'iroh', level: 1 }),
  ).toBeVisible();
  await expect(linked).toHaveCount(0);

  await release(page);
  await expect(linked).toContainText('Built on');
});

async function openFromSettings(page: Page, name: string) {
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Settings', exact: true }).click();
  await hold(page);
  await page.locator('main').getByRole('link', { name, exact: true }).click();
  await expect(page.getByRole('heading', { name, level: 1 })).toBeVisible();
}

// Each of these screens only reads. Until the answer comes it says nothing of
// what is there, least of all that there is nothing.
for (const [name, answered] of [
  ['Graph counts', 'Blocks'],
  ['Virtual entities', 'Links'],
  ['Audit log', 'By node'],
] as const) {
  test(`${name} is filled in when the answer comes`, async ({ page }) => {
    await openFromSettings(page, name);
    const main = page.locator('main');
    await searched(page);
    await expect(main.getByText(answered).first()).toHaveCount(0);

    await release(page);
    await expect(main.getByText(answered).first()).toBeVisible();
  });
}

test('all entities are listed when the answer comes', async ({ page }) => {
  await hold(page);
  await page.locator('nav').getByRole('link', { name: 'All entities' }).click();
  await expect(
    page.getByRole('heading', { name: 'All entities', level: 1 }),
  ).toBeVisible();
  await searched(page);
  await expect(page.locator('main tbody tr')).toHaveCount(0);

  await release(page);
  await expect(page.locator('main tbody tr').first()).toBeVisible();
});

test('the trash keeps its list until a newer one comes', async ({ page }) => {
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Delete' }).click();
  await page
    .getByRole('alertdialog')
    .getByRole('button', { name: 'Delete' })
    .click();

  await hold(page);
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Trash' }).click();
  await searched(page);
  await expect(page.getByText('Nothing here.')).toHaveCount(0);
  const items = page.locator('main li');
  await expect(items).toHaveCount(0);
  await release(page);
  await expect(items).toContainText('Quiddity');

  await hold(page);
  await page.getByRole('button', { name: 'Put back Quiddity' }).click();
  await searched(page);
  await expect(items).toHaveCount(1);

  await release(page);
  await expect(items).toHaveCount(0);
});

test('the graph is drawn when the answer comes', async ({ page }) => {
  await hold(page);
  await page.locator('nav').getByRole('link', { name: 'Graph' }).click();
  await expect(page).toHaveURL(/\/graph\//);
  await searched(page);
  await expect(page.locator('main canvas')).toHaveCount(0);

  await release(page);
  await expect(page.locator('main canvas')).toBeVisible();
});

test('deleting asks only about what is still there', async ({ page }) => {
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Delete' }).click();
  await page
    .getByRole('alertdialog')
    .getByRole('button', { name: 'Delete' })
    .click();
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Trash' }).click();
  await page.getByRole('button', { name: 'Put back Quiddity' }).click();
  await page.locator('nav').getByRole('link', { name: 'All entities' }).click();
  await page.getByRole('checkbox', { name: 'Select Quiddity' }).check();
  await page.getByRole('button', { name: 'Delete…' }).click();
  const question = page.getByRole('alertdialog');
  await expect(question).toContainText('Quiddity');

  // Undoing puts it back in the trash, with the table yet to hear of it.
  await hold(page);
  await question.getByRole('button', { name: 'Cancel' }).focus();
  await page.keyboard.press('ControlOrMeta+z');
  await expect(question).toHaveCount(0);
  await expect(page.locator('main tbody tr').first()).toBeVisible();

  // The name stays, being linked to, but it is not what was chosen.
  await release(page);
  await expect(
    page.getByRole('checkbox', { name: 'Select Quiddity' }),
  ).not.toBeChecked();
});

test('typing goes to the store when the store is ready for it', async ({
  page,
}) => {
  const pushed = () =>
    page.evaluate(() => window.__quiddityRemote!.typed.length);
  await hold(page);
  await typeAtEnd(page, ' and patient');
  // Long enough for typing that had gone in to have been sent on.
  await page.waitForTimeout(1500);
  expect(await pushed()).toBe(0);

  await release(page);
  await expect.poll(pushed).toBeGreaterThan(0);
  await expect(editor(page)).toContainText('brain. and patient');
});

test('what another device types joins what has yet to be taken', async ({
  page,
}) => {
  await hold(page);
  await typeAtEnd(page, ' and patient');
  await page.evaluate(() =>
    window.__quiddityRemote!.typeBefore(
      'Quiddity',
      'Local-first, multiplayer second brain.',
      'Local',
      'Proudly ',
    ),
  );
  await expect(editor(page)).toContainText(
    'Proudly Local-first, multiplayer second brain. and patient',
  );
  await page.keyboard.type('!');

  await release(page);
  await clickAway(page);
  await expect(page.locator('main article > ul')).toContainText(
    'Proudly Local-first, multiplayer second brain. and patient!',
  );
});

test('what was typed is taken before the block is split', async ({ page }) => {
  await hold(page);
  await typeAtEnd(page, ' and patient');
  await page.keyboard.press('Enter');
  await page.keyboard.type('Next');
  await clickAway(page);
  const outline = page.locator('main article > ul');
  await expect(outline).toContainText('brain. and patient');
  await expect(outline).toContainText('Next');
});

/** Copies a block and its child, and pastes them with the answers held. */
async function pasteHeld(page: Page) {
  const outline = page.locator('main article > ul');
  const copies = outline.getByText('Open questions', { exact: true });
  await copies.click();
  for (let i = 0; i < 3; i++) {
    await page.keyboard.press('Control+a');
  }
  await page.keyboard.press('Control+c');
  const drawn = () =>
    outline
      .locator('[data-block-id]')
      .evaluateAll((rows) =>
        rows.map((row) => (row as HTMLElement).dataset.blockId),
      );
  const before = await drawn();

  await hold(page);
  await page.keyboard.press('Control+v');
  const said = page.locator('main [role=status][aria-live=polite]').first();
  await expect(said).toHaveText('2 blocks pasted');
  return { copies, said, drawn, before };
}

test('what was just pasted can be deleted before it is drawn', async ({
  page,
}) => {
  const { copies, said, drawn, before } = await pasteHeld(page);
  await page.keyboard.press('Backspace');
  await expect(said).toHaveText('2 blocks deleted');

  await release(page);
  await expect(copies).toHaveCount(1);
  expect(await drawn()).toEqual(before);
});

test('a paste undone before it is drawn is no longer selected', async ({
  page,
}) => {
  const { copies, said, drawn, before } = await pasteHeld(page);
  await page.keyboard.press('Control+z');
  await page.keyboard.press('Backspace');

  await release(page);
  await expect(copies).toHaveCount(1);
  await expect(said).not.toHaveText('2 blocks deleted');
  expect(await drawn()).toEqual(before);
});
