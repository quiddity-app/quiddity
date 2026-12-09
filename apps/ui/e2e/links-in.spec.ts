import { expect, test } from '@playwright/test';

import { linksIn } from '../lib/completion';

/** The text of each link in `line`, between its brackets. */
const spans = (line: string) =>
  linksIn(line).map((l) => line.slice(l.from, l.to));

test('a link ends at the first ]] outside its qualifiers', () => {
  expect(linksIn('a [[b]] c [[d]]')).toEqual([
    { from: 4, to: 5, nameEnd: 5 },
    { from: 12, to: 13, nameEnd: 13 },
  ]);
});

test('a qualifier may hold a link, which is part of the outer one', () => {
  const line = '[[Mercury #class([[planet]])]] after';
  const found = linksIn(line);
  expect(found).toHaveLength(1);
  const link = found[0]!;
  expect(line.slice(link.from, link.to)).toBe('Mercury #class([[planet]])');
  expect(line.slice(link.nameEnd, link.to)).toBe('#class([[planet]])');
});

test('quoted text and lists in a qualifier nest', () => {
  for (const inner of ['x #a("]]")', 'x #a([[p]], [[q]])', 'x #a([[p]])#b']) {
    const line = `[[${inner}]]!`;
    expect(spans(line)).toEqual([inner]);
  }
});

test('qualifiers that never close leave the link ending at the first ]]', () => {
  const line = '[[a #b(c]] d';
  expect(spans(line)).toEqual(['a #b(c']);
});

test('a quote in the middle of a value is an ordinary character', () => {
  const line = '[[a #b(6" pipe)]] and [[c #d(7" pipe)]]';
  expect(spans(line)).toEqual(['a #b(6" pipe)', 'c #d(7" pipe)']);
});

test('a closer that matches nothing open is a character', () => {
  const line = '[[Mercury#class(a]]b)]] x';
  expect(spans(line)).toEqual(['Mercury#class(a]]b)']);
});

test('text after a qualifier closes leaves the link ending at the first ]]', () => {
  const line = '[[a #b([[c]]) invalid]] x';
  expect(spans(line)).toEqual(['a #b([[c']);
});
