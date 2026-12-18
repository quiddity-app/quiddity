/**
 * Calls to the shell that wait for it to finish starting.
 *
 * On Android the webview loads while the shell is still in its `setup`, which
 * opens the graph and puts it on the network before it manages the state the
 * commands need. A command that arrives first is refused with "state not
 * managed … You must call `.manage()` before using this command", which isn't
 * a failure, only too early: the same call a moment later works. So that
 * refusal is waited out, and anything else is the caller's.
 */

const NOT_YET = /state not managed/i;

/** Long enough for a slow first start, short enough that a real bug shows. */
const GIVE_UP_MS = 60_000;

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/** Whether the shell refused because it hasn't finished starting. */
export function isShellStarting(error: unknown): boolean {
  // The shell rejects with plain strings, not `Error`s.
  return NOT_YET.test(error instanceof Error ? error.message : String(error));
}

/**
 * Runs `call`, again each time the shell says it isn't ready, backing off from
 * 50 ms to half a second, until `giveUpMs` have passed, when the last refusal
 * is passed on.
 */
export async function whenShellReady<T>(
  call: () => Promise<T>,
  giveUpMs = GIVE_UP_MS,
): Promise<T> {
  const started = Date.now();
  for (let wait = 50; ; wait = Math.min(wait * 2, 500)) {
    try {
      return await call();
    } catch (error) {
      if (!isShellStarting(error) || Date.now() - started >= giveUpMs) {
        throw error;
      }
      await sleep(wait);
    }
  }
}
