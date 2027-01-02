import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';

/**
 * Bencher's JSON format (BMF version 1): a benchmark's name, then a list of its
 * variants (there is one), each with its measures and the metrics of each.
 * Metrics have the names Criterion's results do (`median`) or Bencher's own
 * (`p95`, and `value` for a single number that isn't a statistic).
 */
export type Results = Record<
  string,
  { measures: { latency: Record<string, number> } }[]
>;

/** Where every benchmark file's results are put together, for one report. */
const FILE = 'bench-results/bench.json';

/** Adds results to the report, keeping what is already there. */
export function report(results: Results) {
  mkdirSync('bench-results', { recursive: true });
  let before: Results = {};
  try {
    before = JSON.parse(readFileSync(FILE, 'utf8')) as Results;
  } catch {
    // The first to report.
  }
  writeFileSync(FILE, JSON.stringify({ ...before, ...results }, null, 2));
}

/** Playwright's global setup: a run reports only what it measured. */
export default function clear() {
  rmSync(FILE, { force: true });
}
