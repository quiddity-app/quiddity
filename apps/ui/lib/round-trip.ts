// Times the crossing between the page and the app's shell, which decides how
// much the page may ask of the shell for each key pressed
// (`docs/Optimistic rendering.md`).

import type { Invoke } from './updates';

/** How many calls each size is timed over. */
export const rounds = 50;

/** The sizes of answer timed: about one block, and about a long page. */
const sizes = [
  { name: '100 B', bytes: 100 },
  { name: '100 kB', bytes: 100_000 },
] as const;

/** The middle and the worst of some timings, in milliseconds. */
export function spread(times: readonly number[]) {
  const sorted = [...times].sort((a, b) => a - b);
  const half = sorted.length / 2;
  return {
    median: (sorted[Math.ceil(half) - 1]! + sorted[Math.floor(half)]!) / 2,
    slowest: sorted.at(-1)!,
  };
}

/** Calls the shell over and over, one call at a time, and says what it took:
 * a line to read or paste for each size of answer. */
export async function timeRoundTrips(
  invoke: Invoke,
  now: () => number = () => performance.now(),
): Promise<string> {
  const lines = [];
  for (const { name, bytes } of sizes) {
    const times = [];
    for (let round = 0; round < rounds; round += 1) {
      const from = now();
      await invoke('round_trip', { bytes });
      times.push(now() - from);
    }
    const { median, slowest } = spread(times);
    lines.push(
      `${name}: median ${median.toFixed(1)} ms, slowest ${slowest.toFixed(1)} ms`,
    );
  }
  return lines.join('\n');
}
