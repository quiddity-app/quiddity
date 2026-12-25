import assert from "node:assert/strict";
import { test } from "node:test";

import { isX86_64, newerInstruction } from "./cpu-baseline.mjs";

test("an AVX instruction is found, and old ones that look like it aren't", () => {
  assert.equal(newerInstruction(" 10:\tmov    %eax,%ebx\n 12:\tvmovd  %eax,%xmm0\n"), "vmovd");
  assert.equal(newerInstruction(" 10:\tmovd   %eax,%xmm0\n 14:\tverw   (%rax)\n"), null);
});

test("what x86-64-v2 adds is found, and SSE2 that looks like it isn't", () => {
  for (const newer of ["pblendw", "pshufb", "movddup", "popcnt", "roundsd", "pmovzxbw"]) {
    assert.equal(newerInstruction(` 10:\t${newer} %xmm1,%xmm0\n`), newer);
  }
  for (const old of ["pmaxsw", "pminub", "pinsrw", "pextrw", "pcmpeqd", "pshufd", "movdqa"]) {
    assert.equal(newerInstruction(` 10:\t${old} %xmm1,%xmm0\n`), null);
  }
});

test("only x86-64 ELF files are read as such", () => {
  const header = Buffer.alloc(20);
  header.write("\x7fELF", "latin1");
  header.writeUInt16LE(62, 18);
  assert.ok(isX86_64(header));
  header.writeUInt16LE(183, 18);
  assert.ok(!isX86_64(header));
});
