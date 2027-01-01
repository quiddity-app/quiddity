import { rounds, spread, timeRoundTrips } from '../lib/round-trip';

import { expect, test } from './fixtures';

test('the middle and the worst of some timings', () => {
  expect(spread([5])).toEqual({ median: 5, slowest: 5 });
  expect(spread([9, 1, 2])).toEqual({ median: 2, slowest: 9 });
  expect(spread([4, 10, 1, 2])).toEqual({ median: 3, slowest: 10 });
});

test('each size is timed over the same number of calls, one at a time', async () => {
  const asked: unknown[] = [];
  let clock = 0;
  const report = await timeRoundTrips(
    (command, args) => {
      asked.push([command, args]);
      clock += 2;
      return Promise.resolve('' as never);
    },
    () => clock,
  );
  expect(asked).toHaveLength(2 * rounds);
  expect(asked[0]).toEqual(['round_trip', { bytes: 100 }]);
  expect(asked.at(-1)).toEqual(['round_trip', { bytes: 100_000 }]);
  expect(report).toBe(
    '100 B: median 2.0 ms, slowest 2.0 ms\n100 kB: median 2.0 ms, slowest 2.0 ms',
  );
});

test('a browser has no shell to time', async ({ page }) => {
  await page.goto('/settings/');
  await expect(page.getByRole('heading', { name: 'Debugging' })).toBeVisible();
  await expect(
    page.getByRole('button', { name: 'Time the round trip' }),
  ).toHaveCount(0);
});

test.describe('in the shell', () => {
  // There is no graph behind this shell, which the page reports.
  test.use({ allowedErrors: [/./] });

  test('the button says what the calls took', async ({ page }) => {
    await page.addInitScript(() => {
      Object.assign(window, {
        __TAURI_INTERNALS__: {
          transformCallback: () => 1,
          invoke: (command: string) =>
            command === 'round_trip'
              ? Promise.resolve('x')
              : new Promise(() => {}),
        },
      });
    });
    await page.goto('/settings/');
    await page.getByRole('button', { name: 'Time the round trip' }).click();
    await expect(page.getByText(/100 kB: median [\d.]+ ms/)).toBeVisible();
  });
});
