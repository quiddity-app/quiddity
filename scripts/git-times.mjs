#!/usr/bin/env node
// Says when each Markdown file under docs/ was made and last changed,
// from the git history, for `quiddity-node import --times`.
//
// One line a file: seconds since the epoch of the commit that added it, the
// same for the latest commit that touched it, and its path relative to docs/,
// separated by tabs. A file's history is followed through renames.
// Author times are used, not committer times: PRs are rebase-merged, which
// rewrites the committer's but not the author's.
//
// In a shallow clone every file would seem to date from the one commit that
// is there, so it prints nothing, with a warning, and the import dates the
// pages by the clock as it does without this.
//
//     node scripts/git-times.mjs > times.tsv

import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

/**
 * The times from `git log --name-status -z --format=@%at`, newest commit
 * first, paths relative to the directory.
 * @returns {Map<string, {created: number, modified: number}>}
 */
export function parseTimes(log) {
  /** @type {Map<string, {created: number, modified: number}>} */
  const times = new Map();
  // Where a file now called X was called at the commits further back.
  /** @type {Map<string, string>} */
  const nowCalled = new Map();
  // Names whose older history belongs to a file that was deleted.
  const ended = new Set();
  let at = 0;
  const touch = (name) => {
    if (ended.has(name)) return;
    const now = nowCalled.get(name) ?? name;
    // What the file is called now decides whether it is Markdown, as the
    // importer reads it, not what it was called then.
    if (!/\.md$/i.test(now)) return;
    const t = times.get(now);
    if (t) t.created = at;
    else times.set(now, { created: at, modified: at });
  };
  // NUL separated, so that a name needs no quoting: `@time`, then for each
  // file a status and one name, or two for a rename or copy.
  const tokens = log.split("\0");
  for (let i = 0; i < tokens.length; i++) {
    const token = tokens[i].replace(/^\n/, "");
    if (/^@\d+$/.test(token)) {
      at = Number(token.slice(1));
    } else if (/^[RC]\d*$/.test(token)) {
      const [from, to] = [tokens[i + 1], tokens[i + 2]];
      i += 2;
      // A copy leaves the original in place, to be dated by its own history.
      // A file that was deleted and added again is a new one: its history
      // stops at the deletion, so a rename into a name that ended carries
      // nothing back.
      if (token[0] === "R") {
        if (ended.has(to)) ended.add(from);
        else {
          // This name is a live file's, here, whatever else once had it.
          ended.delete(from);
          nowCalled.set(from, nowCalled.get(to) ?? to);
        }
      }
      touch(to);
    } else if (/^[A-Z]$/.test(token)) {
      const name = tokens[++i];
      // Going back, a file's addition comes before what it was deleted from:
      // what is before the deletion is another file's.
      if (token === "D") ended.add(name);
      else touch(name);
    }
  }
  return times;
}

/** The lines of the output, for the files that are still there. */
export function render(times, exists) {
  return [...times]
    // A tab or a line break in a name would break the lines: those pages are
    // left to the import's own dating.
    .filter(([name]) => !/[\t\r\n]/.test(name) && exists(name))
    .sort(([a], [b]) => (a < b ? -1 : 1))
    .map(([name, t]) => `${t.created}\t${t.modified}\t${name}\n`)
    .join("");
}

// A fixed name: git is run from wherever the build's PATH finds it, as in
// scripts/journals.mjs, and the directory is not an argument.
const DIR = "docs";

function git(args) {
  // The runner's PATH, and arguments that are all fixed here.
  return execFileSync("git", ["-c", "core.quotepath=false", ...args], { // NOSONAR
    encoding: "utf8",
    maxBuffer: 1 << 30,
  });
}

function main() {
  const dir = DIR;
  if (git(["rev-parse", "--is-shallow-repository"]).trim() === "true") {
    console.error("git-times: a shallow clone has no history to date pages from; use fetch-depth: 0");
    return;
  }
  const log = git([
    "log", "--no-merges", "-M", "--name-status", "-z", "--format=@%at", "--no-show-signature",
    `--relative=${dir}`, "--", dir,
  ]);
  process.stdout.write(render(parseTimes(log), (name) => existsSync(join(dir, name))));
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) main();
