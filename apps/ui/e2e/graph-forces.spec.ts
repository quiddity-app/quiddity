import { expect, test } from '@playwright/test';

import {
  DEFAULT_FORCES,
  FORCE_CONTROLS,
  loadForces,
  saveForces,
} from '../lib/graph-forces';

// `localStorage` stands in for the browser's, as it is in Node.
const store = new Map<string, string>();
Object.assign(globalThis, {
  localStorage: {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => store.set(k, v),
  },
});

test.beforeEach(() => {
  store.clear();
});

test('a device that has chosen nothing gets the defaults', () => {
  expect(loadForces()).toEqual(DEFAULT_FORCES);
});

test('what was chosen is remembered', () => {
  saveForces({ ...DEFAULT_FORCES, repulsion: 90 });
  expect(loadForces()).toEqual({ ...DEFAULT_FORCES, repulsion: 90 });
});

test('a stored value that is out of range, or not a number, is ignored', () => {
  store.set(
    'quiddity.graph-forces',
    JSON.stringify({ repulsion: 1e9, linkDistance: 'far', centring: 0.1 }),
  );
  expect(loadForces()).toEqual({ ...DEFAULT_FORCES, centring: 0.1 });
  store.set('quiddity.graph-forces', '{nonsense');
  expect(loadForces()).toEqual(DEFAULT_FORCES);
});

test('every default is within its slider', () => {
  for (const { key, min, max } of FORCE_CONTROLS) {
    expect(DEFAULT_FORCES[key]).toBeGreaterThanOrEqual(min);
    expect(DEFAULT_FORCES[key]).toBeLessThanOrEqual(max);
  }
});

test('every slider says what it does', () => {
  for (const { help } of FORCE_CONTROLS) {
    expect(help.length).toBeGreaterThan(40);
  }
});

test('the end that sets the slack is remembered, and a stranger is ignored', () => {
  saveForces({ ...DEFAULT_FORCES, slackEnd: 'greater' });
  expect(loadForces().slackEnd).toBe('greater');
  store.set('quiddity.graph-forces', JSON.stringify({ slackEnd: 'both' }));
  expect(loadForces()).toEqual(DEFAULT_FORCES);
});

test('the pin on the busiest entities is remembered, and a stranger is ignored', () => {
  expect(DEFAULT_FORCES.hubPin).toBe('free');
  saveForces({ ...DEFAULT_FORCES, hubPin: 'pinned' });
  expect(loadForces().hubPin).toBe('pinned');
  store.set('quiddity.graph-forces', JSON.stringify({ hubPin: 'yes' }));
  expect(loadForces()).toEqual(DEFAULT_FORCES);
});
