/**
 * What the page is waiting for while it starts, and what failed, kept outside
 * React so that it survives the tree above it failing: a start that errors
 * unmounts the very components that were waiting.
 */
export interface BootProgress {
  /** What is still being waited for, oldest first. */
  readonly waiting: readonly string[];
  /** The first thing that failed, as the person should read it. */
  readonly failed: { readonly what: string; readonly message: string } | null;
  /** When the page began waiting, in `performance.now()` milliseconds. */
  readonly since: number;
  /** Whether the shell couldn't open the graph at all, which the recovery
   * screen says for itself, so nothing else need. */
  readonly unopened: boolean;
}

let progress: BootProgress = {
  waiting: [],
  failed: null,
  since: 0,
  unopened: false,
};
const listeners = new Set<() => void>();

function set(next: Partial<BootProgress>) {
  progress = { ...progress, ...next };
  for (const listener of listeners) {
    listener();
  }
}

export function subscribeBootProgress(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function bootProgress(): BootProgress {
  return progress;
}

export function noteUnopened() {
  set({ unopened: true });
}

/**
 * Says what `work` is, for as long as it runs, and keeps what went wrong if it
 * fails. Gives back `work` itself, so the caller sees what it would have.
 */
export function trackBoot<T>(what: string, work: Promise<T>): Promise<T> {
  set({
    waiting: [...progress.waiting, what],
    since: progress.waiting.length === 0 ? performance.now() : progress.since,
  });
  const done = () => {
    set({ waiting: progress.waiting.filter((item) => item !== what) });
  };
  work.then(done, (error: unknown) => {
    done();
    if (!progress.failed) {
      set({
        failed: {
          what,
          message: error instanceof Error ? error.message : String(error),
        },
      });
    }
  });
  return work;
}
