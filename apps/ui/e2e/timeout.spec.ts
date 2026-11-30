import { expect, test } from '@playwright/test';

import { withTimeout } from '../lib/timeout';

// No page needed: this is the timeout on its own, in Node.

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

test('work that finishes in time gives its answer', async () => {
  expect(
    await withTimeout(
      sleep(10).then(() => 7),
      500,
      'it',
    ),
  ).toBe(7);
});

test('work that fails in time fails with its own error', async () => {
  await expect(
    withTimeout(Promise.reject(new Error('disk full')), 500, 'it'),
  ).rejects.toThrow('disk full');
});

test('work that never finishes is given up on, and named', async () => {
  const started = Date.now();
  await expect(
    withTimeout(new Promise(() => {}), 50, 'the shell'),
  ).rejects.toThrow("the shell didn't answer in 0.05s");
  expect(Date.now() - started).toBeLessThan(2000);
});

test('work that finishes after it was given up on changes nothing', async () => {
  const late = withTimeout(
    sleep(80).then(() => 'late'),
    20,
    'it',
  );
  await expect(late).rejects.toThrow("it didn't answer");
  // Settling afterwards must not throw an unhandled rejection or resolve it.
  await sleep(120);
});
