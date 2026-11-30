/**
 * Rejects if `work` hasn't settled within `ms`, with a message that says what
 * was being waited for. `work` is not cancelled, only no longer waited for:
 * a call to the shell that never returns would otherwise hold up everything
 * queued behind it for good, with nothing to say so.
 */
export function withTimeout<T>(
  work: Promise<T>,
  ms: number,
  what: string,
): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const timer = setTimeout(() => {
      reject(new Error(`${what} didn't answer in ${String(ms / 1000)}s`));
    }, ms);
    work.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      (error: unknown) => {
        clearTimeout(timer);
        reject(error instanceof Error ? error : new Error(String(error)));
      },
    );
  });
}
