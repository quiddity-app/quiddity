import { expect, test, openEntity } from './fixtures';

// How the app behaves for someone who isn't using a mouse, or doesn't want
// motion: a focus ring, targets big enough for a finger, and nothing that is
// only there on hover.

test("keyboard focus draws a solid ring, which the browser's own would not", async ({
  page,
}) => {
  await page.goto('/devices/');
  await expect(
    page.getByRole('heading', { name: 'Devices', level: 1 }),
  ).toBeVisible();
  await page.keyboard.press('Tab');
  const ring = await page.evaluate(() => {
    const style = getComputedStyle(document.activeElement!);
    return {
      style: style.outlineStyle,
      width: style.outlineWidth,
      offset: style.outlineOffset,
    };
  });
  expect(ring).toEqual({ style: 'solid', width: '2px', offset: '2px' });
});

test('the add-block row shows on hover with a mouse', async ({ page }) => {
  await openEntity(page, 'Reading list');
  const add = page
    .locator('main')
    .getByRole('button', { name: '+ Add a block' });
  await expect(add).toHaveCSS('opacity', '0');
  await add.hover();
  await expect(add).toHaveCSS('opacity', '1');
});

test('nothing moves when the person asks for less motion', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/devices/');
  await expect(page.locator('aside').first()).toHaveCSS(
    'transition-duration',
    '0s',
  );
});

test.describe('on a touch screen', () => {
  test.use({ hasTouch: true, isMobile: true });

  test('the add-block row is there without hover', async ({ page }) => {
    await openEntity(page, 'Reading list');
    const add = page
      .locator('main')
      .getByRole('button', { name: '+ Add a block' });
    await expect(add).toHaveCSS('opacity', '1');
  });

  test('buttons and rows are at least 44px tall', async ({ page }) => {
    await page.goto('/all/');
    const heights = await Promise.all(
      [
        page
          .locator('main')
          .getByRole('searchbox', { name: 'Filter entities by title' }),
        page.getByRole('button', { name: /^Search/ }),
        page.getByRole('button', { name: 'More' }),
      ].map(async (target) => (await target.boundingBox())!.height),
    );
    for (const height of heights) {
      expect(height).toBeGreaterThanOrEqual(44);
    }
  });
});

test.describe('the navigation drawer on a narrow screen', () => {
  test.use({ viewport: { width: 390, height: 800 } });

  test.beforeEach(async ({ page }) => {
    await page.goto('/settings/');
    await expect(
      page.getByRole('heading', { name: 'Settings', level: 1 }),
    ).toBeVisible();
  });

  test('is out of the tab order while it is closed', async ({ page }) => {
    await expect(page.locator('nav')).toBeHidden();
    await page.keyboard.press('Tab');
    await expect(
      page.getByRole('button', { name: 'Open navigation' }),
    ).toBeFocused();
  });

  test('takes the focus, keeps it from the page, and gives it back on Escape', async ({
    page,
  }) => {
    const button = page.getByRole('button', { name: 'Open navigation' });
    await button.press('Enter');
    const nav = page.getByRole('navigation');
    await expect(nav.getByRole('link', { name: 'Journals' })).toBeFocused();
    // Playwright's roles see through `inert`, so it is looked for by name.
    await expect(page.locator('[inert] main')).toHaveCount(1);
    await page.keyboard.press('Escape');
    await expect(nav).toBeHidden();
    await expect(button).toBeFocused();
    await expect(button).toHaveAttribute('aria-expanded', 'false');
  });

  test('closes when a link in it is followed', async ({ page }) => {
    const button = page.getByRole('button', { name: 'Open navigation' });
    await button.press('Enter');
    await page
      .getByRole('navigation')
      .getByRole('link', { name: 'All entities' })
      .press('Enter');
    await expect(
      page.getByRole('heading', { name: 'All entities', level: 1 }),
    ).toBeVisible();
    await expect(page.locator('nav')).toBeHidden();
    await expect(button).toBeFocused();
  });

  test('stays open for the menu of graphs', async ({ page }) => {
    await page.goto('/settings/?graphs');
    await page.getByRole('button', { name: 'Open navigation' }).press('Enter');
    await page
      .getByRole('complementary')
      .getByRole('button', { name: /^Graph: / })
      .click();
    const menu = page.getByRole('menu', { name: 'Graphs' });
    await expect(menu).toBeVisible();
    // Escape closes one layer at a time.
    await page.keyboard.press('Escape');
    await expect(menu).toBeHidden();
    await expect(page.getByRole('navigation')).toBeVisible();
  });

  test('makes way for search, which can be typed in', async ({ page }) => {
    const button = page.getByRole('button', { name: 'Open navigation' });
    await button.press('Enter');
    await expect(page.locator('[inert] main')).toHaveCount(1);
    await page.keyboard.press('Control+k');
    await expect(page.locator('nav')).toBeHidden();
    await expect(page.getByRole('combobox', { name: 'Search' })).toBeFocused();
    await page.keyboard.press('Escape');
    await expect(button).toBeFocused();
  });

  test('leaves the page usable if the window grows past needing it', async ({
    page,
  }) => {
    await page.getByRole('button', { name: 'Open navigation' }).press('Enter');
    await expect(page.locator('[inert] main')).toHaveCount(1);
    await page.setViewportSize({ width: 1200, height: 800 });
    await expect(page.locator('[inert]')).toHaveCount(0);
  });
});
