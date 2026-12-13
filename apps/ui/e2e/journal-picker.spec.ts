import { DEFAULT_DAY_FORMAT, formatDay } from '../lib/day-format';

import { expect, test } from './fixtures';

/** What a journal's heading says for `day`: the day, in the default format. */
const titled = (day: string): string =>
  formatDay(day, DEFAULT_DAY_FORMAT) ?? day;

/** `YYYY-MM-DD` for the `day`th of the month `back` months before this one. */
function monthsAgo(back: number, day: number): string {
  const d = new Date();
  d.setMonth(d.getMonth() - back, day);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

test.describe('with room in the margin', () => {
  test.use({ viewport: { width: 1920, height: 1000 } });

  test('the calendar is beside the journals, and there is no button', async ({
    page,
  }) => {
    await page.goto('/journals/');
    await expect(
      page.getByRole('group', { name: 'Journal calendar' }),
    ).toBeVisible();
    await expect(
      page.getByRole('button', { name: 'Choose a day' }),
    ).toBeHidden();
  });

  test('it follows the room the page leaves as the window changes', async ({
    page,
  }) => {
    await page.goto('/journals/');
    const calendar = page.getByRole('group', { name: 'Journal calendar' });
    const button = page.getByRole('button', { name: 'Choose a day' });
    await expect(calendar).toBeVisible();
    await expect(button).toBeHidden();
    await page.setViewportSize({ width: 1100, height: 1000 });
    await expect(calendar).toBeHidden();
    await expect(button).toBeVisible();
    await page.setViewportSize({ width: 1920, height: 1000 });
    await expect(calendar).toBeVisible();
    await expect(button).toBeHidden();
  });

  test('days with nothing in them are dimmed, and can be chosen', async ({
    page,
  }) => {
    await page.goto('/journals/');
    const calendar = page.getByRole('group', { name: 'Journal calendar' });
    // The made-up graph has the last thirty days, so this month has some.
    await expect(
      calendar.locator('[data-day]:not([data-empty])'),
    ).not.toHaveCount(0);
    await calendar.getByRole('button', { name: 'Previous month' }).click();
    await calendar.getByRole('button', { name: 'Previous month' }).click();
    // Two months back there is nothing at all.
    const days = calendar.locator('[data-day]');
    await expect(days.first()).toHaveAttribute('data-empty', '');
    await expect(calendar.locator('[data-day]:not([data-empty])')).toHaveCount(
      0,
    );

    const day = monthsAgo(2, 15);
    await calendar.locator(`[data-day="${day}"]`).click();
    await expect(page).toHaveURL(/\/entity\//);
    await expect(
      page.getByRole('heading', { level: 1, name: titled(day) }),
    ).toBeVisible();
    // It is still beside the page, now at that day, and the day is marked.
    await expect(calendar.locator(`[data-day="${day}"]`)).toHaveAttribute(
      'aria-current',
      'date',
    );
  });

  test('a distant month is reached by choosing it, not stepping to it', async ({
    page,
  }) => {
    await page.goto('/journals/');
    const calendar = page.getByRole('group', { name: 'Journal calendar' });
    await calendar.getByRole('textbox', { name: 'Year' }).fill('1972');
    await calendar
      .getByRole('combobox', { name: 'Month' })
      .selectOption({ label: 'March' });
    await expect(calendar.getByRole('textbox', { name: 'Year' })).toHaveValue(
      '1972',
    );
    await expect(calendar.locator('[data-day]')).toHaveCount(31);
    await calendar.locator('[data-day="1972-03-14"]').click();
    await expect(
      page.getByRole('heading', { level: 1, name: titled('1972-03-14') }),
    ).toBeVisible();
    await calendar.getByRole('button', { name: 'Next year' }).click();
    await expect(calendar.getByRole('textbox', { name: 'Year' })).toHaveValue(
      '1973',
    );
    await expect(calendar.getByRole('combobox', { name: 'Month' })).toHaveValue(
      '2',
    );
  });

  test('it stops at the last year it can write', async ({ page }) => {
    await page.goto('/journals/');
    const calendar = page.getByRole('group', { name: 'Journal calendar' });
    await calendar.getByRole('textbox', { name: 'Year' }).fill('9999');
    await calendar.getByRole('combobox', { name: 'Month' }).selectOption('11');
    await expect(
      calendar.getByRole('button', { name: 'Next month' }),
    ).toBeDisabled();
    await expect(
      calendar.getByRole('button', { name: 'Next year' }),
    ).toBeDisabled();
    await expect(calendar.locator('[data-day]')).toHaveCount(31);
  });

  test('a day with a journal opens it', async ({ page }) => {
    await page.goto('/journals/');
    const calendar = page.getByRole('group', { name: 'Journal calendar' });
    const day = calendar.locator('[data-day]:not([data-empty])').first();
    const date = await day.getAttribute('data-day');
    expect(date).toBeTruthy();
    await day.click();
    await expect(
      page.getByRole('heading', { level: 1, name: titled(date ?? '') }),
    ).toBeVisible();
  });

  test('arrow keys move between days, and a page key between months', async ({
    page,
  }) => {
    await page.goto('/journals/');
    const calendar = page.getByRole('group', { name: 'Journal calendar' });
    const today = calendar.locator('[data-day][tabindex="0"]');
    await expect(today).toHaveCount(1);
    await today.focus();
    const from = await today.getAttribute('data-day');
    await page.keyboard.press('PageUp');
    const back = calendar.locator('[data-day][tabindex="0"]');
    await expect(back).toBeFocused();
    expect(await back.getAttribute('data-day')).not.toBe(from);
    await page.keyboard.press('ArrowRight');
    await expect(calendar.locator('[data-day][tabindex="0"]')).toBeFocused();
  });
});

test.describe('without room in the margin', () => {
  test('a button in the strip opens the calendar', async ({ page }) => {
    await page.goto('/journals/');
    await expect(
      page.getByRole('group', { name: 'Journal calendar' }),
    ).toBeHidden();
    const button = page.getByRole('button', { name: 'Choose a day' });
    await button.click();
    const dialog = page.getByRole('dialog', { name: 'Journal calendar' });
    await expect(dialog).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();
    await expect(button).toBeFocused();

    await button.click();
    const day = monthsAgo(0, 1);
    await dialog.locator(`[data-day="${day}"]`).click();
    await expect(dialog).toBeHidden();
    await expect(
      page.getByRole('heading', { level: 1, name: titled(day) }),
    ).toBeVisible();
  });

  test('the pop-out stays inside a narrow screen', async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 700 });
    await page.goto('/journals/');
    await page.getByRole('button', { name: 'Choose a day' }).click();
    const box = await page
      .getByRole('dialog', { name: 'Journal calendar' })
      .boundingBox();
    expect(box?.x).toBeGreaterThanOrEqual(0);
    expect((box?.x ?? 0) + (box?.width ?? 0)).toBeLessThanOrEqual(360);
  });

  test('there is no calendar on a page that is no journal', async ({
    page,
  }) => {
    await page.goto('/all/');
    await expect(
      page.getByRole('button', { name: 'Choose a day' }),
    ).toHaveCount(0);
    await expect(
      page.getByRole('group', { name: 'Journal calendar' }),
    ).toHaveCount(0);
  });
});
