import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { MARKER, isClean, readRun, render, syncIssue } from "./mutants-report.mjs";

const caught = ["a.rs:1:1: replace a with b", "CaughtMutant"];
const missed = ["a.rs:2:1: replace c with d", "MissedMutant"];
const timeout = ["b.rs:3:1: replace e with f", "Timeout"];

// A shard's artifact, as cargo-mutants and the workflow leave it.
function shard(
  root,
  index,
  { results = [caught], listed = results.length, code = "0", baseline = "Success" } = {},
) {
  const directory = join(root, `mutants-shard-${index}`);
  mkdirSync(directory);
  const outcomes = [
    { scenario: "Baseline", summary: baseline },
    ...results.map(([name, summary]) => ({ scenario: { Mutant: { name } }, summary })),
  ];
  writeFileSync(join(directory, "outcomes.json"), JSON.stringify({ outcomes }));
  writeFileSync(join(directory, "mutants.json"), JSON.stringify(Array(listed).fill({})));
  if (code !== null) writeFileSync(join(directory, "exit-code"), `${code}\n`);
}

const artifacts = () => mkdtempSync(join(tmpdir(), "mutants-"));

test("every shard finishing with nothing missed is clean, timeouts and all", () => {
  const root = artifacts();
  shard(root, 0);
  shard(root, 1, { results: [timeout], code: "3" });
  const run = readRun(root, 2);
  assert.ok(isClean(run));
  assert.equal(run.tested, 2);
  assert.deepEqual(run.timeouts, [timeout[0]]);
});

test("a survivor makes the run unclean and is listed", () => {
  const root = artifacts();
  shard(root, 0, { results: [caught, missed], code: "2" });
  const run = readRun(root, 1);
  assert.ok(!isClean(run));
  const body = render(run, { runUrl: "https://example.test/1", commit: "abc" });
  assert.match(body, /`a\.rs`: 1/);
  assert.ok(body.includes(missed[0]));
  assert.ok(!body.includes(caught[0]));
});

test("a shard that can't be believed is never a pass", () => {
  for (const [broken, why] of [
    [null, /no report/],
    [{ baseline: "Failure", results: [], code: "4" }, /unmutated/],
    [{ code: null }, /before it finished/],
    [{ code: "1" }, /status 1/],
    [{ listed: 2 }, /1 of 2/],
    [{ results: [] }, /0 of 0/],
  ]) {
    const root = artifacts();
    shard(root, 0);
    if (broken) shard(root, 1, broken);
    const run = readRun(root, 2);
    assert.ok(!isClean(run));
    assert.equal(run.problems.length, 1);
    assert.match(run.problems[0], why);
  }
  assert.ok(!isClean(readRun(artifacts(), 0)));
});

test("a long report is cut to what GitHub accepts", () => {
  const names = Array.from({ length: 2000 }, (_, i) => `a.rs:${i}:1: replace x with y`);
  const body = render(
    { problems: [], tested: 2000, missed: names, timeouts: [] },
    { runUrl: "u", commit: "c" },
  );
  assert.ok(body.length < 65536);
  assert.ok(body.startsWith(MARKER));
  assert.match(body, /Too long/);
});

// What `syncIssue` asks of GitHub, given the issues already open.
function calls(run, open) {
  const made = [];
  const api = (method, path, body) => {
    made.push([method, path.split("?")[0], body]);
    return method === "GET" ? open : {};
  };
  syncIssue(run, "body", { repo: "o/r", runUrl: "u", api });
  return made.slice(1).map(([method, path, body]) => [method, path, body.state]);
}

test("one issue is opened, updated while unclean and closed when clean", () => {
  const clean = { problems: [], missed: [] };
  const dirty = { problems: [], missed: ["x"] };
  const ours = [{ number: 7, body: `${MARKER}\n` }];
  const other = [{ number: 6, body: "something else" }];
  assert.deepEqual(calls(clean, other), []);
  assert.deepEqual(calls(dirty, other), [["POST", "repos/o/r/issues", undefined]]);
  assert.deepEqual(calls(dirty, ours), [
    ["PATCH", "repos/o/r/issues/7", undefined],
    ["POST", "repos/o/r/issues/7/comments", undefined],
  ]);
  assert.deepEqual(calls(clean, ours), [
    ["PATCH", "repos/o/r/issues/7", "closed"],
    ["POST", "repos/o/r/issues/7/comments", undefined],
  ]);
});
