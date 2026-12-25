#!/usr/bin/env node
// Fails if anything under the given paths needs a newer C or C++ library than
// the oldest system the Linux release is for, Debian 12. See docs/Releases.md.
//
// What a binary needs comes from the system it was linked on, not from its
// source, so a build moved to a newer system raises the floor without a word.
// This reads the versions each ELF file asks of glibc and libstdc++ (the two
// that no bundle carries) and compares them with what Debian 12 has. A weak
// reference counts too: the loader lets it pass, but warns of it at each start.
//
//     node scripts/glibc-floor.mjs target/release/bundle target/release/quiddity-node

import { execFileSync } from "node:child_process";
import { closeSync, openSync, readSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

/** The newest version of each that Debian 12 provides. */
export const FLOOR = { GLIBC: "2.36", GLIBCXX: "3.4.30", CXXABI: "1.3.13" };

/** Whether version `a` is later than version `b`, part by part as numbers. */
export function later(a, b) {
  const [x, y] = [a, b].map((v) => v.split(".").map(Number));
  for (let i = 0; i < Math.max(x.length, y.length); i++) {
    const difference = (x[i] ?? 0) - (y[i] ?? 0);
    if (difference !== 0) return difference > 0;
  }
  return false;
}

// A line of the "version needs" section of `readelf -V`. The versions a library
// defines are listed another way, and aren't matched.
const NEED = /Name: (GLIBC|GLIBCXX|CXXABI)_([0-9.]+)\s+Flags: .*Version: \d+/g;

/** The versions in `readelfOutput` that are beyond the floor, such as `GLIBC_2.38`. */
export function beyondFloor(readelfOutput) {
  return [...readelfOutput.matchAll(NEED)]
    .filter(([, library, version]) => later(version, FLOOR[library]))
    .map(([, library, version]) => `${library}_${version}`);
}

function isElf(path) {
  const magic = Buffer.alloc(4);
  const file = openSync(path, "r");
  try {
    readSync(file, magic, 0, 4, 0);
  } finally {
    closeSync(file);
  }
  return magic.equals(Buffer.from("\x7fELF", "latin1"));
}

/** Every file at or under `path`. Links are left: what they point to is found too. */
function filesUnder(path) {
  if (!statSync(path).isDirectory()) return [path];
  return readdirSync(path, { withFileTypes: true, recursive: true })
    .filter((entry) => entry.isFile())
    .map((entry) => join(entry.parentPath, entry.name));
}

function main(paths) {
  const binaries = paths.flatMap(filesUnder).filter(isElf);
  if (binaries.length === 0) {
    throw new Error(`there is no ELF file in ${paths.join(" ") || "no paths"}`);
  }
  let failed = 0;
  for (const binary of binaries) {
    const needs = beyondFloor(
      execFileSync("/usr/bin/readelf", ["-W", "-V", binary], { encoding: "utf8", maxBuffer: 1 << 28 }),
    );
    if (needs.length > 0) {
      failed++;
      console.error(`::error::${binary} needs ${needs.join(", ")}`);
    }
  }
  console.log(`${binaries.length} binaries checked, ${failed} beyond Debian 12`);
  if (failed > 0) process.exitCode = 1;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2));
}
