import assert from "node:assert/strict";
import { test } from "node:test";

import { beyondFloor, later } from "./glibc-floor.mjs";

test("versions are compared as numbers, not as text", () => {
  assert.ok(later("2.36", "2.4"));
  assert.ok(!later("2.4", "2.36"));
  assert.ok(later("2.36.1", "2.36"));
  assert.ok(!later("2.36", "2.36"));
});

test("what a binary needs beyond Debian 12 is named, weak or not", () => {
  const output = `
Version definition section '.gnu.version_d' contains 1 entry:
  000000: Rev: 1  Flags: none  Index: 2  Cnt: 1  Name: GLIBC_2.99
Version needs section '.gnu.version_r' contains 2 entries:
  0x0010:   Name: GLIBC_2.36  Flags: none  Version: 4
  0x0020:   Name: GLIBC_2.39  Flags: WEAK  Version: 3
  0x0030:   Name: GLIBCXX_3.4.32  Flags: none  Version: 2
  0x0040:   Name: GLIBCXX_3.4.30  Flags: none  Version: 5
  0x0050:   Name: CXXABI_1.3.13  Flags: none  Version: 6
  0x0060:   Name: CXXABI_1.3.15  Flags: none  Version: 7
`;
  assert.deepEqual(beyondFloor(output), ["GLIBC_2.39", "GLIBCXX_3.4.32", "CXXABI_1.3.15"]);
});
