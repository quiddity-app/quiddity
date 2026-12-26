// Judges a full mutation run (.github/workflows/mutants.yml) from what its
// shards uploaded, and keeps one issue open while the run doesn't come out
// clean.
//
// A run is clean only if every shard finished and nothing survived. A shard
// that is missing, cut short or failed its baseline says nothing about the
// code it should have tested, so it must never read as a pass.
//
// Timeouts are listed but don't make a run unclean: the mutant was noticed
// (see AGENTS.md).
//
// Usage: node scripts/mutants-report.mjs <artifacts directory> <shard count>
// With PUBLISH=true, opens, updates or closes the issue with `gh`.

import { execFileSync } from "node:child_process";
import { appendFileSync, existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

// Finds the workflow's own issue again, whatever it has been retitled to.
export const MARKER = "<!-- full-mutation-run -->";
const TITLE = "Full mutation run is not clean";
// GitHub refuses a body over 65536 characters.
const BODY_LIMIT = 60000;

// cargo-mutants' exit codes for a run that got to the end: all caught, some
// missed, some timed out.
const FINISHED = new Set(["0", "2", "3"]);

function read(path) {
  return existsSync(path) ? readFileSync(path, "utf8") : null;
}

/** What one shard's `mutants.out` says, or why it can't be believed. */
export function readShard(directory) {
  const code = read(join(directory, "exit-code"))?.trim();
  const outcomesText = read(join(directory, "outcomes.json"));
  const mutantsText = read(join(directory, "mutants.json"));
  const found = { problem: null, tested: 0, missed: [], timeouts: [] };
  let outcomes, mutants;
  try {
    outcomes = JSON.parse(outcomesText).outcomes;
    mutants = JSON.parse(mutantsText);
    for (const { scenario, summary } of outcomes) {
      if (scenario === "Baseline") continue;
      found.tested += 1;
      if (summary === "MissedMutant") found.missed.push(scenario.Mutant.name);
      if (summary === "Timeout") found.timeouts.push(scenario.Mutant.name);
    }
  } catch {
    found.problem = "no report, or one that can't be read";
    return found;
  }
  const baseline = outcomes.find(({ scenario }) => scenario === "Baseline");
  if (baseline?.summary !== "Success") {
    found.problem = "the unmutated tree did not build and pass its tests";
  } else if (code === undefined) {
    found.problem = "cancelled or timed out before it finished";
  } else if (!FINISHED.has(code)) {
    found.problem = `cargo mutants exited with status ${code}`;
  } else if (found.tested !== mutants.length || mutants.length === 0) {
    found.problem = `tested ${found.tested} of ${mutants.length} mutants`;
  }
  return found;
}

/** The whole run: every shard there should be, whether or not it reported. */
export function readRun(artifacts, count) {
  const run = { problems: [], tested: 0, missed: [], timeouts: [] };
  for (let shard = 0; shard < count; shard += 1) {
    const found = readShard(join(artifacts, `mutants-shard-${shard}`));
    if (found.problem) run.problems.push(`Shard ${shard}: ${found.problem}.`);
    run.tested += found.tested;
    run.missed.push(...found.missed);
    run.timeouts.push(...found.timeouts);
  }
  if (count < 1) run.problems.push("No shards were expected.");
  return run;
}

export function isClean(run) {
  return run.problems.length === 0 && run.missed.length === 0;
}

// `file:line:column: what changed`, in the order a reader would work through.
function byPlace(names) {
  return names.toSorted((a, b) => a.localeCompare(b, "en", { numeric: true }));
}

function perFile(names) {
  const counts = new Map();
  for (const name of names) {
    const file = name.split(":", 1)[0];
    counts.set(file, (counts.get(file) ?? 0) + 1);
  }
  return [...counts].toSorted(([, a], [, b]) => b - a);
}

/** The report, as Markdown: the issue's body and the job's summary. */
export function render(run, { runUrl, commit }) {
  const lines = [
    MARKER,
    `[The run](${runUrl}) over \`${commit}\` tested ${run.tested} mutants: ` +
      `${run.missed.length} survived, ${run.timeouts.length} timed out.`,
    "",
  ];
  if (run.problems.length > 0) {
    lines.push("## The run is incomplete", "");
    lines.push(...run.problems.map((problem) => `- ${problem}`), "");
  }
  if (run.missed.length > 0) {
    lines.push("## Survivors by file", "");
    lines.push(
      ...perFile(run.missed).map(([file, n]) => `- \`${file}\`: ${n}`),
      "",
    );
  }
  for (const [heading, names] of [
    ["Survivors", run.missed],
    ["Timeouts (caught, so they don't fail the run)", run.timeouts],
  ]) {
    if (names.length === 0) continue;
    lines.push(`## ${heading}`, "");
    lines.push(...byPlace(names).map((name) => `- \`${name}\``), "");
  }
  const body = lines.join("\n");
  if (body.length <= BODY_LIMIT) return body;
  const cut = body.slice(0, body.lastIndexOf("\n", BODY_LIMIT));
  return `${cut}\n\nToo long to list here: the run's artifacts have the rest.\n`;
}

// `gh api`, with a JSON body on stdin. `gh` is taken from PATH: the workflow
// runs this on a fresh runner, whose PATH is its own.
function ghApi(method, path, body) {
  const args = ["api", "--method", method, path];
  if (body) args.push("--input", "-");
  const out = execFileSync("gh", args, { // NOSONAR
    input: body ? JSON.stringify(body) : undefined,
    encoding: "utf8",
    maxBuffer: 1 << 26,
  });
  return JSON.parse(out);
}

/** Opens or updates the one issue for an unclean run, and closes it after a clean one. */
export function syncIssue(run, body, { repo, runUrl, api = ghApi }) {
  // Only an issue the workflow opened: anyone can write the marker in one.
  const open = api(
    "GET",
    `repos/${repo}/issues?state=open&creator=github-actions%5Bbot%5D&per_page=100`,
  ).find((issue) => issue.body?.includes(MARKER));
  if (!open) {
    if (!isClean(run))
      api("POST", `repos/${repo}/issues`, { title: TITLE, body });
    return;
  }
  const issue = `repos/${repo}/issues/${open.number}`;
  api(
    "PATCH",
    issue,
    isClean(run) ? { state: "closed", state_reason: "completed" } : { body },
  );
  // Editing a body notifies nobody, so every run also leaves a comment, once
  // what it says has happened.
  api("POST", `${issue}/comments`, {
    body: isClean(run)
      ? `[This run](${runUrl}) was clean.`
      : `[This run](${runUrl}) was not clean: ${run.missed.length} survivors, ` +
        `${run.problems.length} shards incomplete. The description is up to date.`,
  });
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [artifacts, count] = process.argv.slice(2);
  const repo = process.env.GITHUB_REPOSITORY;
  const runUrl = `${process.env.GITHUB_SERVER_URL}/${repo}/actions/runs/${process.env.GITHUB_RUN_ID}`;
  const run = readRun(artifacts, Number(count));
  const body = render(run, { runUrl, commit: process.env.GITHUB_SHA });
  if (process.env.GITHUB_STEP_SUMMARY) {
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, body);
  }
  console.log(body);
  if (process.env.PUBLISH === "true") syncIssue(run, body, { repo, runUrl });
  process.exitCode = isClean(run) ? 0 : 1;
}
