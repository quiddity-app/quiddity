#!/usr/bin/env node
// Turns a Playwright JSON report into SonarCloud's generic test execution
// format (https://docs.sonarsource.com/sonarqube-cloud/enriching/test-coverage/generic-test-data/),
// since Sonar reads neither Playwright's reports nor JUnit's.
//
// usage: sonar-tests.mjs <playwright-report.json> <test directory>... > sonar-tests.xml
//
// Playwright names a spec's file relative to its project's test directory, and
// the projects have different ones, so each name is tried under every
// directory given and the first that exists is used. Sonar wants paths
// relative to the repository root.

import { existsSync, readFileSync } from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const escape = (text) =>
  String(text).replace(
    /[<>&"'\u0000-\u0008\u000B\u000C\u000E-\u001F]/g,
    (c) =>
      ({ '<': '&lt;', '>': '&gt;', '&': '&amp;', '"': '&quot;', "'": '&apos;' })[c] ?? '',
  );

/** Every test in a report, with its file, title, outcome and duration. */
export function* tests(suite, titles = []) {
  const own = suite.title && !suite.file ? [...titles, suite.title] : titles;
  for (const spec of suite.specs ?? []) {
    for (const test of spec.tests ?? []) {
      const results = test.results ?? [];
      const last = results.at(-1);
      yield {
        file: spec.file,
        name: [...own, spec.title].join(' › '),
        duration: results.reduce((sum, r) => sum + (r.duration ?? 0), 0),
        status: test.status,
        message: last?.error?.message ?? last?.errors?.[0]?.message ?? '',
      };
    }
  }
  for (const child of suite.suites ?? []) {
    yield* tests(child, own);
  }
}

/** Sonar's name for what happened: Playwright's `expected` and `flaky` both passed in the end. */
function outcome(status) {
  switch (status) {
    case 'expected':
    case 'flaky':
      return 'passed';
    case 'skipped':
      return 'skipped';
    case 'unexpected':
      return 'failed';
    default:
      return 'error';
  }
}

export function convert(report, directories, root) {
  const files = new Map();
  for (const suite of report.suites ?? []) {
    for (const test of tests(suite)) {
      const found = directories
        .map((directory) => join(directory, test.file))
        .find((path) => existsSync(path));
      const path = relative(root, found ?? join(directories[0], test.file));
      if (!files.has(path)) files.set(path, []);
      files.get(path).push(test);
    }
  }
  const out = ['<testExecutions version="1">'];
  for (const [path, list] of [...files].sort(([a], [b]) => a.localeCompare(b))) {
    out.push(`  <file path="${escape(path)}">`);
    for (const test of list) {
      const head = `    <testCase name="${escape(test.name)}" duration="${Math.round(test.duration)}"`;
      switch (outcome(test.status)) {
        case 'passed':
          out.push(`${head}/>`);
          break;
        case 'skipped':
          out.push(`${head}><skipped message="skipped"/></testCase>`);
          break;
        case 'failed':
          out.push(`${head}><failure message="${escape(test.message.split('\n')[0])}"/></testCase>`);
          break;
        default:
          out.push(`${head}><error message="${escape(test.message.split('\n')[0] || test.status)}"/></testCase>`);
      }
    }
    out.push('  </file>');
  }
  out.push('</testExecutions>', '');
  return out.join('\n');
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [reportPath, ...directories] = process.argv.slice(2);
  if (!reportPath || directories.length === 0) {
    console.error('usage: sonar-tests.mjs <playwright-report.json> <test directory>...');
    process.exit(2);
  }
  const report = JSON.parse(readFileSync(reportPath, 'utf8'));
  process.stdout.write(convert(report, directories.map((d) => resolve(d)), process.cwd()));
}
