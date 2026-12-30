import type { Entry, Target } from './completion';
import type { KeyHit, ValueHit } from './model';
import type { EditorState } from '@codemirror/state';

/** How many entries the list offers. */
const MAX_HITS = 8;

/** What the list is made from. */
export interface PropertySource {
  keys(query: string, limit: number): Promise<KeyHit[]>;
  values(key: string, query: string, limit: number): Promise<ValueHit[]>;
  /** Whether the key holds references, so pages are offered for its value. */
  takesRefs(key: string): Promise<boolean>;
  /** Whether to offer anything in this block: only an entity's properties block. */
  active(): boolean;
}

/** A line that is already a key and its value: `key:: partial`. A key can have
 * spaces, so it is everything before the first `::`. */
const withValue = /^(\s*)([^\s:#[\]()][^:]*?)::([ \t]*)(.*)$/;

/** A line that is only the start of a key. A `#` is a tag and a `[` a link,
 * which have their own completion. */
const startOfKey = /^(\s*)([^\s:#[\]()][^:]*)$/;

function useCount(uses: number): string {
  if (uses === 0) {
    return 'defined';
  }
  return `${uses} ${uses === 1 ? 'use' : 'uses'}`;
}

function entry(insert: string, label: string, note: string | undefined): Entry {
  return {
    insert,
    label,
    skip: 0,
    ranges: [],
    target: null,
    note: note ?? '',
    detail: '',
    pick: null,
  };
}

/**
 * What is being completed at `pos` in an entity's properties block: the key
 * being typed, which is one the graph already uses, or the value after a key's
 * `::`, one the key already has. A reference property's value is a list, so
 * only what follows the last comma is completed, with `pages` (written as
 * links); an item already in brackets is the link's. Nothing is offered
 * anywhere else, or in a block that isn't one.
 */
export function propertyTarget(
  source: PropertySource,
  state: EditorState,
  pos: number,
  pages: (typed: string) => Promise<Entry[]>,
): Target | null {
  if (!source.active()) {
    return null;
  }
  const line = state.doc.lineAt(pos);
  const before = line.text.slice(0, pos - line.from);

  const value = withValue.exec(before);
  if (value) {
    const [, lead, key, gap] = value as unknown as [
      string,
      string,
      string,
      string,
    ];
    const valueFrom = line.from + lead.length + key.length + 2 + gap.length;
    const name = key.trim();
    return {
      from: valueFrom,
      to: pos,
      nameEnd: pos,
      mode: 'highlight',
      needsText: false,
      label: 'Values',
      scope: `values:${name}`,
      // Whether the key holds references is asked here, once the keystroke is
      // drawn, and not when the target is found: it brings the index up to
      // date, which an edit in a properties block costs a rebuild of.
      list: async (text, request) => {
        if (!(await source.takesRefs(name))) {
          const hits = await source.values(name, text, MAX_HITS);
          return hits.map((hit) =>
            entry(hit.value, hit.value, hit.uses > 1 ? `${hit.uses} uses` : ''),
          );
        }
        // A reference property's value is a list, so only what follows the
        // last comma is completed. An item already in brackets is the link's.
        const comma = text.lastIndexOf(',');
        const item = text.slice(comma + 1);
        const query = item.trimStart();
        if (
          query.startsWith('[') ||
          (query.trim() === '' && request === 'typing')
        ) {
          return [];
        }
        const skip = comma + 1 + (item.length - query.length);
        const entries = await pages(query);
        return entries.map((hit) => ({ ...hit, skip }));
      },
    };
  }

  // An empty line has no key yet, but Ctrl-Space can still ask for one.
  const start = startOfKey.exec(before);
  let from = pos;
  if (start) {
    from = line.from + start[1]!.length;
  } else if (before.trim() !== '') {
    return null;
  }
  return {
    from,
    to: pos,
    nameEnd: pos,
    mode: 'highlight',
    needsText: true,
    label: 'Keys',
    scope: 'keys',
    list: async (text) => {
      const hits = await source.keys(text, MAX_HITS);
      return hits.map((hit) =>
        entry(`${hit.key}:: `, hit.key, useCount(hit.uses)),
      );
    },
  };
}
