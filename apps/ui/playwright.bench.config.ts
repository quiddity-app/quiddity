import { defineConfig, devices } from '@playwright/test';

/**
 * Browser benchmarks (`pnpm ui bench`), against the static export (`pnpm ui
 * build` first). They are timings, so they are not part of `test:e2e`, and run
 * one at a time so that they don't share the CPU.
 */
export default defineConfig({
  testDir: 'bench',
  testMatch: '*.bench.ts',
  globalSetup: './bench/results.ts',
  workers: 1,
  reporter: 'list',
  timeout: 600_000,
  webServer: {
    command: 'pnpm exec serve out --listen 4175 --no-clipboard',
    url: 'http://localhost:4175',
    reuseExistingServer: !process.env.CI,
  },
  use: {
    ...devices['Desktop Chrome'],
    baseURL: 'http://localhost:4175',
  },
});
