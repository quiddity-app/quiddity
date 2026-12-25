#!/usr/bin/env node
// Fails if the C in an x86-64 Linux binary was compiled for a newer processor
// than the first 64-bit ones. See docs/Releases.md.
//
// A compiler's default target is its distribution's choice, and GitHub's Ubuntu
// 26.04 runner builds for x86-64-v3, so a release built on it died with an
// illegal instruction on older processors. The whole binary can't be searched:
// Rust crates and C libraries rightly carry newer instructions, behind a check
// of the processor. SQLite makes no such check, so any such instruction in its
// interpreter was put there by the compiler, for every processor.
//
//     node scripts/cpu-baseline.mjs target/release/quiddity-node

import { execFileSync } from "node:child_process";
import { closeSync, openSync, readSync } from "node:fs";
import { pathToFileURL } from "node:url";

const PROBE = "sqlite3VdbeExec";

// What a compiler may use beyond the baseline: AVX and later, which are written
// with a `v` prefix (`verr` and `verw` are old), and what x86-64-v2 adds, which
// is SSE3, SSSE3, SSE4 and a few others.
const NEWER = new RegExp(
  ":\\t(" +
    [
      "v(?!err\\b|erw\\b)[a-z0-9]+",
      // SSE3
      "addsubp[sd]|h(add|sub)p[sd]|lddqu|movddup|movs[hl]dup|fisttp[a-z]*",
      // SSSE3
      "pabs[bwd]|palignr|ph(add|sub)(w|d|sw)|pmaddubsw|pmulhrsw|pshufb|psign[bwd]",
      // SSE4.1
      "blendv?p[sd]|dpp[sd]|extractps|insertps|movntdqa|mpsadbw|packusdw|pblendv?[bw]",
      "pcmpeqq|pextr[bdq]|phminposuw|pinsr[bdq]|p(max|min)(sb|sd|uw|ud)",
      "pmov[sz]x[a-z]+|pmuldq|pmulld|ptest|round[sp][sd]",
      // SSE4.2 and the rest of x86-64-v2
      "pcmp[ei]str[im]|pcmpgtq|crc32[a-z]*|popcnt[a-z]*|cmpxchg16b",
    ].join("|") +
    ")\\b",
);

/** The first newer instruction in `disassembly`, or null. */
export function newerInstruction(disassembly) {
  return NEWER.exec(disassembly)?.[1] ?? null;
}

/** Whether these first bytes of a file are an x86-64 ELF's. */
export function isX86_64(header) {
  return header.subarray(0, 4).toString("latin1") === "\x7fELF" && header.readUInt16LE(18) === 62;
}

function main(paths) {
  if (paths.length === 0) throw new Error("name the binaries to check");
  for (const path of paths) {
    const header = Buffer.alloc(20);
    const file = openSync(path, "r");
    try {
      readSync(file, header, 0, header.length, 0);
    } finally {
      closeSync(file);
    }
    if (!isX86_64(header)) {
      console.log(`${path} isn't for x86-64: not checked`);
      continue;
    }
    const disassembly = execFileSync(
      "/usr/bin/objdump",
      ["-d", "--no-show-raw-insn", `--disassemble=${PROBE}`, path],
      { encoding: "utf8", maxBuffer: 1 << 28 },
    );
    // Without the function there is nothing to say, so that isn't a pass.
    if (!disassembly.includes(`<${PROBE}>:`)) {
      throw new Error(`${path} has no ${PROBE} to check`);
    }
    const found = newerInstruction(disassembly);
    if (found === null) {
      console.log(`${path}: ${PROBE} is compiled for any x86-64 processor`);
    } else {
      console.error(`::error::${path} needs a newer processor: ${PROBE} has ${found}`);
      process.exitCode = 1;
    }
  }
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  main(process.argv.slice(2));
}
