import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { parseTimes as parse, render } from "./git-times.mjs";

// The log in the tests is written as lines, tab separated, and made NUL
// separated as git does with -z.
const parseTimes = (log) =>
  parse(log.split("\n").filter(Boolean).map((l) => (l.startsWith("@") ? l : "\n" + l)).join("\0").replaceAll("\t", "\0") + "\0");

test("the first commit made a file and the latest changed it", () => {
  const times = parseTimes("@300\n\nM\ta.md\n@200\n\nM\ta.md\nA\tb.md\n@100\n\nA\ta.md\n");
  assert.deepEqual(times.get("a.md"), { created: 100, modified: 300 });
  assert.deepEqual(times.get("b.md"), { created: 200, modified: 200 });
});

test("a renamed file keeps the history it had under its old name", () => {
  const times = parseTimes("@300\n\nR100\told.md\tnew.md\n@200\n\nM\told.md\n@100\n\nA\told.md\n");
  assert.deepEqual([...times.keys()], ["new.md"]);
  assert.deepEqual(times.get("new.md"), { created: 100, modified: 300 });
});

test("a file added again after it was deleted is dated from the second time", () => {
  const times = parseTimes("@300\n\nA\ta.md\n@200\n\nD\ta.md\n@100\n\nA\ta.md\n");
  assert.deepEqual(times.get("a.md"), { created: 300, modified: 300 });
});

test("a copy is a file of its own, and files that aren't Markdown are left out", () => {
  const times = parseTimes("@200\n\nC100\ta.md\tb.md\nA\tc.png\n@100\n\nA\ta.md\n");
  assert.deepEqual(times.get("b.md"), { created: 200, modified: 200 });
  assert.deepEqual(times.get("a.md"), { created: 100, modified: 100 });
  assert.equal(times.has("c.png"), false);
});

test("what a file is called now decides whether it is Markdown, whatever case", () => {
  const times = parseTimes("@200\n\nR100\told.txt\tnew.md\nA\tUPPER.MD\n@100\n\nA\told.txt\n");
  assert.deepEqual(times.get("new.md"), { created: 100, modified: 200 });
  assert.deepEqual(times.get("UPPER.MD"), { created: 200, modified: 200 });
});

test("a renamed file that was deleted and added again doesn't pass its past on", () => {
  const times = parseTimes("@400\n\nA\tb.md\n@300\n\nD\tb.md\n@200\n\nR100\ta.md\tb.md\n@100\n\nA\ta.md\n");
  assert.deepEqual(times.get("b.md"), { created: 400, modified: 400 });
});

test("names that would break the lines are left out", () => {
  const at = { created: 1, modified: 1 };
  const times = new Map([["a\nb.md", at], ["c\td.md", at], ["ok.md", at]]);
  assert.equal(render(times, () => true), "1\t1\tok.md\n");
});

test("a path reused after its file was renamed away isn't dated from the old file", () => {
  const times = parseTimes("@1300\n\nD\tb.md\n@1200\n\nA\ta.md\n@1100\n\nR100\ta.md\tb.md\n@1000\n\nA\ta.md\n");
  assert.deepEqual(times.get("a.md"), { created: 1200, modified: 1200 });
});

test("a live rename keeps its history when another file once shared the old name", () => {
  const times = parseTimes(
    "@1400\n\nD\tc.md\n@1300\n\nR100\ta.md\tc.md\n@1200\n\nA\ta.md\n@1100\n\nR100\ta.md\tb.md\n@1000\n\nA\ta.md\n",
  );
  assert.deepEqual(times.get("b.md"), { created: 1000, modified: 1100 });
});

test("only the files that are still there are listed, in order, tab separated", () => {
  const times = parseTimes("@2\n\nA\tb.md\nA\tgone.md\n@1\n\nA\ta.md\n");
  assert.equal(render(times, (n) => n !== "gone.md"), "1\t1\ta.md\n2\t2\tb.md\n");
});

// Git commands aimed at a temporary repository must not follow a GIT_DIR or
// the like inherited from whatever runs the tests, such as a hook.
const env = Object.fromEntries(
  Object.entries(process.env).filter(
    ([k]) => !["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE"].includes(k),
  ),
);

const script = fileURLToPath(new URL("./git-times.mjs", import.meta.url));

function repo() {
  const dir = mkdtempSync(join(tmpdir(), "git-times-"));
  const git = (...args) =>
    execFileSync("git", ["-C", dir, ...args], {
      env: { ...env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_SYSTEM: "/dev/null" },
    });
  git("init", "-q", "-b", "main");
  const commit = (at, message) => {
    git("add", "-A");
    const date = `@${at} +0000`;
    execFileSync("git", ["-C", dir, "-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", message], {
      env: { ...env, GIT_AUTHOR_DATE: date, GIT_COMMITTER_DATE: "1999999999 +0000", GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_SYSTEM: "/dev/null" },
    });
  };
  return { dir, git, commit };
}

test("the script reads a real history, by author time, through a rename", () => {
  const { dir, commit } = repo();
  try {
    mkdirSync(join(dir, "docs"));
    writeFileSync(join(dir, "docs", "Old name.md"), "- one\n");
    commit(1_000_000_000, "add");
    writeFileSync(join(dir, "docs", "Old name.md"), "- one\n- two\n");
    commit(2_000_000_000, "edit");
    renameSync(join(dir, "docs", "Old name.md"), join(dir, "docs", "New name.md"));
    commit(3_000_000_000, "rename");
    const out = execFileSync("node", [script], { cwd: dir, encoding: "utf8", env });
    assert.equal(out, "1000000000\t3000000000\tNew name.md\n");
  } finally {
    rmSync(dir, { recursive: true });
  }
});

test("names git would quote are read as they are", () => {
  const times = parseTimes('@100\n\nA\tq"x\\y é.md\n');
  assert.deepEqual([...times.keys()], ['q"x\\y é.md']);
});

test("a shallow clone prints nothing, since every file would have one date", () => {
  const { dir, commit } = repo();
  const copy = mkdtempSync(join(tmpdir(), "git-times-clone-"));
  try {
    mkdirSync(join(dir, "docs"));
    writeFileSync(join(dir, "docs", "a.md"), "- one\n");
    commit(1_000_000_000, "add");
    writeFileSync(join(dir, "docs", "a.md"), "- two\n");
    commit(2_000_000_000, "edit");
    execFileSync("git", ["clone", "-q", "--depth=1", `file://${dir}`, copy], { env });
    const result = execFileSync("node", [script], { cwd: copy, encoding: "utf8", env, stdio: ["ignore", "pipe", "ignore"] });
    assert.equal(result, "");
  } finally {
    rmSync(dir, { recursive: true });
    rmSync(copy, { recursive: true });
  }
});
