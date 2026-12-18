import { expect, test } from '@playwright/test';

import { isShellStarting, whenShellReady } from '../lib/shell-ready';

// No page needed: this is the retry on its own, in Node.

const NOT_MANAGED =
  'state not managed for field `state` on command `load_graph`. You must call `.manage()` before using this command';

// The shell rejects with plain strings, not `Error`s, so these do too.
function refuse(): Promise<never> {
  // eslint-disable-next-line @typescript-eslint/prefer-promise-reject-errors -- that is what the shell does
  return Promise.reject(NOT_MANAGED);
}

test('recognises the refusal, as a string or an error', () => {
  expect(isShellStarting(NOT_MANAGED)).toBe(true);
  expect(isShellStarting(new Error(NOT_MANAGED))).toBe(true);
  expect(isShellStarting('the graph is locked')).toBe(false);
});

test('a call refused while the shell starts is made again until it works', async () => {
  let calls = 0;
  const answer = await whenShellReady(() => {
    calls += 1;
    return calls < 4 ? refuse() : Promise.resolve('graph');
  });
  expect(answer).toBe('graph');
  expect(calls).toBe(4);
});

test('any other failure is passed on at once', async () => {
  let calls = 0;
  await expect(
    whenShellReady(() => {
      calls += 1;
      return Promise.reject(new Error('disk full'));
    }),
  ).rejects.toThrow('disk full');
  expect(calls).toBe(1);
});

test('a shell that never gets ready is given up on, with its own refusal', async () => {
  await expect(whenShellReady(refuse, 200)).rejects.toBe(NOT_MANAGED);
});
