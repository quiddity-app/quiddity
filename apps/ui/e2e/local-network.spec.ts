import { expect, test } from './fixtures';

import type { Page } from '@playwright/test';

const requests = (page: Page) =>
  page.evaluate(() => window.__quiddityRemote?.localNetworkRequests ?? 0);

test('a system that does not ask has no section for the local network', async ({
  page,
}) => {
  await page.goto('/devices/');
  // The page asked after the local network before this, so it has its answer.
  await page.getByLabel('Device ID').fill('ab12'.repeat(16));
  await page.getByRole('button', { name: 'Add device' }).click();
  await expect(page.getByRole('status')).toContainText('Added');
  await expect(
    page.getByRole('heading', { name: 'Local network' }),
  ).toHaveCount(0);
});

test('the local network is allowed from the Devices page', async ({ page }) => {
  await page.goto('/devices/?localNetwork=askable');
  const section = page.getByRole('region', { name: 'Local network' });
  await expect(section.getByRole('status')).toHaveText('Not allowed');
  await section.getByRole('button', { name: 'Allow' }).click();
  await expect(section.getByRole('status')).toHaveText('Allowed');
});

test('adding a device asks for the local network', async ({ page }) => {
  await page.goto('/devices/?localNetwork=askable');
  const status = page
    .getByRole('region', { name: 'Local network' })
    .getByRole('status');
  await expect(status).toHaveText('Not allowed');
  // Nothing to find yet, so the launch left it alone.
  expect(await requests(page)).toBe(0);
  await page.getByLabel('Device ID').fill('ab12'.repeat(16));
  await page.getByRole('button', { name: 'Add device' }).click();
  await expect(status).toHaveText('Allowed');
});

test('one refused for good is sent to the settings', async ({ page }) => {
  await page.goto('/devices/?localNetwork=refused');
  const section = page.getByRole('region', { name: 'Local network' });
  await expect(section).toContainText('Nearby devices');
  await expect(section.getByRole('button')).toHaveCount(0);
});

test('a launch with another device to find asks for the local network', async ({
  page,
}) => {
  await page.goto('/devices/?localNetwork=askable&paired');
  await expect(
    page.getByRole('heading', { name: 'Local network' }),
  ).toBeVisible();
  await expect.poll(() => requests(page)).toBe(1);
});
