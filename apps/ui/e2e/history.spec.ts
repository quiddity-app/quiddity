import { expect, test, openEntity } from './fixtures';

const heading = (page: import('@playwright/test').Page, name: string) =>
  page.getByRole('heading', { name, level: 1 });

for (const { label, back, forward } of [
  {
    label: 'Alt with the arrows',
    back: 'Alt+ArrowLeft',
    forward: 'Alt+ArrowRight',
  },
  { label: 'the square brackets', back: 'Control+[', forward: 'Control+]' },
]) {
  test(`${label} step the main pane and leave the side panel alone`, async ({
    page,
  }) => {
    await openEntity(page, 'Quiddity');
    // Go somewhere else in the main pane, then open a card at the side.
    await page
      .locator('main article > ul')
      .getByRole('link', { name: 'Loro' })
      .first()
      .click();
    await expect(heading(page, 'Loro')).toBeVisible();
    await page.locator('nav').getByRole('link', { name: 'Journals' }).click();
    await expect(page).toHaveURL(/\/journals\/$/);
    await page
      .locator('main')
      .getByRole('link')
      .first()
      .click({ modifiers: ['Shift'] });
    await expect(page).toHaveURL(/open=/);
    const open = new URL(page.url()).searchParams.get('open');

    await page.keyboard.press(back);
    await expect(heading(page, 'Loro')).toBeVisible();
    expect(new URL(page.url()).searchParams.get('open')).toBe(open);

    await page.keyboard.press(back);
    await expect(heading(page, 'Quiddity')).toBeVisible();
    expect(new URL(page.url()).searchParams.get('open')).toBe(open);

    await page.keyboard.press(forward);
    await expect(heading(page, 'Loro')).toBeVisible();
    expect(new URL(page.url()).searchParams.get('open')).toBe(open);
  });
}

test("opening and closing a card isn't a step, so forward still works after one", async ({
  page,
}) => {
  const links = page.locator('main article > ul');
  await openEntity(page, 'Quiddity');
  await links.getByRole('link', { name: 'Loro' }).first().click();
  await expect(heading(page, 'Loro')).toBeVisible();
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(heading(page, 'Quiddity')).toBeVisible();

  await links
    .getByRole('link', { name: 'Loro' })
    .first()
    .click({ modifiers: ['Shift'] });
  await expect(page).toHaveURL(/open=/);
  await page.getByRole('link', { name: 'Close all' }).click();
  await expect(page).not.toHaveURL(/open=/);

  await page.keyboard.press('Alt+ArrowRight');
  await expect(heading(page, 'Loro')).toBeVisible();
});

test('back pressed the moment a page appears goes back one page, not two', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  // Pressed from the page itself, as soon as the heading is there: a key sent
  // from here nearly always arrives too late to be early.
  await page.evaluate(() => {
    const watcher = new MutationObserver(() => {
      if (document.querySelector('main h1')?.textContent === 'Loro') {
        watcher.disconnect();
        document.body.dataset.pressed = '';
        document.body.dispatchEvent(
          new KeyboardEvent('keydown', {
            key: 'ArrowLeft',
            altKey: true,
            bubbles: true,
            cancelable: true,
          }),
        );
      }
    });
    watcher.observe(document.body, {
      childList: true,
      subtree: true,
      characterData: true,
      attributes: true,
    });
  });
  await page
    .locator('main article > ul')
    .getByRole('link', { name: 'Loro' })
    .first()
    .click();
  // The page is still the first one until the link has been followed.
  await expect(page.locator('body[data-pressed]')).toBeAttached();
  await expect(heading(page, 'Quiddity')).toBeVisible();
  // It had left: the page it went back from is the one ahead.
  await page.keyboard.press('Alt+ArrowRight');
  await expect(heading(page, 'Loro')).toBeVisible();
});

test("in an editor the keys stay with the editor and don't leave the page", async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  await page
    .locator('main article > ul')
    .getByRole('link', { name: 'Loro' })
    .first()
    .click();
  await expect(heading(page, 'Loro')).toBeVisible();
  await page.locator('nav').getByRole('link', { name: 'Journals' }).click();
  await expect(page).toHaveURL(/\/journals\/$/);
  await page.locator('main [data-block-text]').first().click();
  const editor = page.locator('.cm-content').first();
  await expect(editor).toBeFocused();

  // Navigation is asynchronous, so a URL that hasn't moved yet proves nothing:
  // ask instead whether the page took the key from the editor.
  await page.evaluate(() => {
    const w = window as unknown as { taken: boolean[] };
    w.taken = [];
    window.addEventListener(
      'keydown',
      (e) => {
        // A chord also sends a keydown for its modifier.
        if (!['Alt', 'Control', 'Meta', 'Shift'].includes(e.key)) {
          w.taken.push(e.defaultPrevented);
        }
      },
      { capture: true },
    );
  });
  for (const key of [
    'Alt+ArrowLeft',
    'Control+[',
    'Control+]',
    'Alt+ArrowRight',
  ]) {
    await page.keyboard.press(key);
  }
  expect(
    await page.evaluate(
      () => (window as unknown as { taken: boolean[] }).taken,
    ),
  ).toEqual([false, false, false, false]);
  await expect(page).toHaveURL(/\/journals\/$/);
  await expect(editor).toBeFocused();
});

test('every page is a step: Settings, then Virtual entities, then an entity, and back through them', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  await page.keyboard.type(' and [[Fresh]]');
  await page.keyboard.press('Escape');

  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Settings', exact: true }).click();
  await page
    .locator('main')
    .getByRole('link', { name: 'Virtual entities', exact: true })
    .click();
  await expect(heading(page, 'Virtual entities')).toBeVisible();
  await page.locator('main a[href*="/entity/"]').first().click();
  await expect(page).toHaveURL(/\/entity\//);

  await page.keyboard.press('Alt+ArrowLeft');
  await expect(heading(page, 'Virtual entities')).toBeVisible();
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(heading(page, 'Settings')).toBeVisible();
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(heading(page, 'Quiddity')).toBeVisible();
});

test('back skips an entity that has since been deleted', async ({ page }) => {
  await openEntity(page, 'Quiddity');
  await page
    .locator('main article > ul')
    .getByRole('link', { name: 'Loro' })
    .first()
    .click();
  await expect(heading(page, 'Loro')).toBeVisible();
  await page.getByRole('button', { name: 'More' }).click();
  await page.getByRole('menuitem', { name: 'Delete Entity' }).click();
  await page
    .getByRole('alertdialog')
    .getByRole('button', { name: 'Delete' })
    .click();
  await expect(heading(page, 'Loro')).toHaveCount(0);
  await page.getByRole('link', { name: 'Journals' }).click();
  await expect(page).toHaveURL(/\/journals\/$/);

  // Loro has gone, so Back passes over it to where the person was before.
  await page.keyboard.press('Alt+ArrowLeft');
  await expect(heading(page, 'Quiddity')).toBeVisible();
  await expect(page.getByText(/couldn.t load|not found/i)).toHaveCount(0);
});

test('back to a disambiguation page shows the same page again', async ({
  page,
}) => {
  await openEntity(page, 'Quiddity');
  await page.locator('main article > ul').getByText('Local-first').click();
  await page.keyboard.press('End');
  await page.keyboard.type(
    ' [[Mercury #type(planet)]] [[Mercury #type(metal)]] [[Mercury]]',
  );
  await page.keyboard.press('Escape');
  await page
    .locator('main article > ul')
    .getByRole('link', { name: 'Mercury' })
    .last()
    .click();
  await expect(page.getByRole('heading', { name: /Which/ })).toContainText(
    'Mercury',
  );
  await page
    .locator('[data-candidate]')
    .filter({ hasText: 'metal' })
    .getByRole('link', { name: 'Mercury' })
    .click();
  // The disambiguation heading also says Mercury, so wait for the entity itself.
  await expect(page).toHaveURL(/\/entity\//);
  await expect(
    page.getByRole('heading', { name: 'Mercury', exact: true, level: 1 }),
  ).toBeVisible();

  await page.keyboard.press('Alt+ArrowLeft');
  await expect(page.getByRole('heading', { name: /Which/ })).toContainText(
    'Mercury',
  );
  await expect(page.locator('[data-candidate]')).toHaveCount(2);
});
