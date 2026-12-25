#!/usr/bin/env node
// Copies what pdf.js fetches while it draws into `apps/ui/public/pdfjs`, which
// is generated and not committed: a PDF may need a character map, a symbol font
// or an image decoder that isn't in it. They ship with the app, so that a PDF
// opens offline and nothing is asked of a CDN. See docs/PDFs.md.
//
// Only what drawing a page in a browser needs. Left out are the interpreter for
// a PDF's own JavaScript, which is never run, and the Liberation fonts (GPL),
// which pdf.js wants only where it can't use the system's. What is added here
// needs its licence adding to `NESTED` in licenses.mjs.
//
//     node scripts/pdf-assets.mjs
import { cpSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ASSETS = [
  "cmaps",
  "standard_fonts/FoxitDingbats.pfb",
  "standard_fonts/FoxitSymbol.pfb",
  "wasm/jbig2.wasm",
  "wasm/openjpeg.wasm",
  "wasm/qcms_bg.wasm",
];

const ui = join(dirname(fileURLToPath(import.meta.url)), "../apps/ui");
const from = dirname(createRequire(join(ui, "package.json")).resolve("pdfjs-dist/package.json"));
const to = join(ui, "public/pdfjs");
rmSync(to, { recursive: true, force: true });
for (const asset of ASSETS) {
  // Fails the build if an update to pdf.js has moved one.
  cpSync(join(from, asset), join(to, asset), { recursive: true });
}
