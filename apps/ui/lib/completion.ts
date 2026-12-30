import {
  Annotation,
  EditorSelection,
  StateEffect,
  StateField,
  type EditorState,
  type Extension,
  type Transaction,
} from '@codemirror/state';
import {
  EditorView,
  ViewPlugin,
  keymap,
  showTooltip,
  type KeyBinding,
  type Tooltip,
  type ViewUpdate,
} from '@codemirror/view';

import { fromAction, fromGraph } from './cm-annotations';
import { propertyTarget, type PropertySource } from './property-completion';

import type { Pick, TitleHit } from './model';

/** The look of a popup list beside the caret (completions, the actions menu),
 * the same layer as the search panel (docs/Design language.md). */
export function popupTheme(selector: string): Extension {
  return EditorView.theme({
    [selector]: {
      backgroundColor: 'var(--surface)',
      color: 'var(--ink)',
      border: '1px solid var(--border)',
      borderRadius: '0.5rem',
      boxShadow: 'var(--shadow-overlay)',
      fontSize: '0.875rem',
      maxWidth: 'min(32rem, 90vw)',
      padding: '0.25rem',
      overflow: 'hidden',
    },
  });
}

/** How many pages the list offers. */
const MAX_HITS = 8;

/** A `[[link]]` in a document: the text between the brackets. */
export interface LinkSpan {
  from: number;
  to: number;
  /** Where the name ends and the qualifiers (`#key(value)`) start. */
  nameEnd: number;
}

const qualifierStart = /[\p{L}\p{N}_[]/u;

/** Where a link that opens at `from` ends, or null if it is never closed.
 * Brackets and parentheses in a qualifier's value, and quoted text, nest
 * inside it, so a value may hold a `]]` (`[[a #b([[c]])]]`). A link whose
 * qualifiers never close is taken to end at the first `]]`, as the parser does. */
function scanLink(
  line: string,
  from: number,
): { to: number; nameEnd: number } | null {
  const nested = scanNested(line, from);
  if (nested) {
    return nested;
  }
  const to = line.indexOf(']]', from);
  if (to === -1) {
    return null;
  }
  const nameEnd = firstQualifier(line, from, to);
  return { to, nameEnd: nameEnd < 0 ? to : nameEnd };
}

/** Where the first `#` that starts a qualifier is in `from` to `to`, or -1. */
function firstQualifier(line: string, from: number, to: number): number {
  for (let i = from; i < to; i++) {
    if (line[i] === '\\') {
      i++;
    } else if (line[i] === '#' && qualifierStart.test(line[i + 1] ?? '')) {
      return i;
    }
  }
  return -1;
}

/** The link that closes at the first `]]` outside any bracket or parenthesis
 * opened since its qualifiers began, and outside quotes. As in the parser, a
 * quote only opens text at the start of a value or list item, so `6" pipe`
 * has none, and a closer that doesn't match the innermost opener is just a
 * character. */
function scanNested(
  line: string,
  from: number,
): { to: number; nameEnd: number } | null {
  const scan: Scan = { nameEnd: -1, open: [], quoted: false, before: '' };
  for (let to = from; to < line.length; to++) {
    const c = line[to]!;
    if (c === '\\') {
      to++;
    } else {
      const result = scanStep(line, to, c, scan);
      if (result !== 'next') {
        return result;
      }
    }
    if (c !== ' ') {
      scan.before = c;
    }
  }
  return null;
}

/** Where `scanNested` has got to. `before` is the last character that wasn't
 * a space. */
interface Scan {
  nameEnd: number;
  open: string[];
  quoted: boolean;
  before: string;
}

/** What one character decides: the link's end, that there is no link, or
 * (`'next'`) nothing yet. */
type Step = 'next' | { to: number; nameEnd: number } | null;

function scanStep(line: string, to: number, c: string, scan: Scan): Step {
  if (scan.quoted) {
    scan.quoted = c !== '"';
    return 'next';
  }
  if (scan.nameEnd !== -1) {
    return scanQualifiers(line, to, c, scan);
  }
  if (c === ']' && line[to + 1] === ']') {
    return { to, nameEnd: to };
  }
  if (c === '#' && qualifierStart.test(line[to + 1] ?? '')) {
    scan.nameEnd = to;
  }
  return 'next';
}

/** One character of the qualifiers, after the link's name. */
function scanQualifiers(line: string, to: number, c: string, scan: Scan): Step {
  if (c === '"' && ['(', '[', ','].includes(scan.before)) {
    scan.quoted = true;
  } else if (c === '(' || c === '[') {
    scan.open.push(c);
  } else if (c === ')' || c === ']') {
    return scanCloser(line, to, c, scan);
  }
  return 'next';
}

/** A `)` or `]` among the qualifiers. */
function scanCloser(line: string, to: number, c: string, scan: Scan): Step {
  const { open } = scan;
  if (open.at(-1) === (c === ')' ? '(' : '[')) {
    open.pop();
    // A qualifier's value closed: only another qualifier or the end of
    // the link may follow, or the parser doesn't read it as one link.
    const next = line[to + 1];
    const endsLink = next === ']' && line[to + 2] === ']';
    return open.length === 0 && c === ')' && next !== '#' && !endsLink
      ? null
      : 'next';
  }
  if (open.length === 0 && c === ']' && line[to + 1] === ']') {
    return { to, nameEnd: scan.nameEnd };
  }
  return 'next';
}

/** The links in one line of text, as offsets into it. A backslash escapes the
 * next character, as it does for the parser. */
export function linksIn(line: string): LinkSpan[] {
  const out: LinkSpan[] = [];
  let i = 0;
  while (i < line.length - 1) {
    if (line[i] === '\\') {
      i += 2;
    } else if (line[i] === '[' && line[i + 1] === '[') {
      const from = i + 2;
      const found = scanLink(line, from);
      if (found) {
        out.push({ from, ...found });
        i = found.to + 2;
      } else {
        i = from; // Never closed, so not a link; there may be one inside.
      }
    } else {
      i++;
    }
  }
  return out;
}

/** The link whose text (or edges) the caret is in. */
export function linkAt(state: EditorState, pos: number): LinkSpan | null {
  const line = state.doc.lineAt(pos);
  const at = pos - line.from;
  const found = linksIn(line.text).find((l) => at >= l.from && at <= l.to);
  if (!found) {
    return null;
  }
  return {
    from: line.from + found.from,
    to: line.from + found.to,
    nameEnd: line.from + found.nameEnd,
  };
}

/** How many completions have been made, to give each list an id of its own. */
let lists = 0;

/** One entry of a list. Page text is untrusted, so it only ever goes in as
 * text. */
export interface Entry {
  /** What choosing it writes. */
  insert: string;
  /** How many characters at the start of what was typed it leaves as they
   * are: a reference property's earlier items, which choosing doesn't touch. */
  skip: number;
  /** What it is called, with `ranges` of it that matched marked. */
  label: string;
  ranges: [number, number][];
  /** The title an alias stands for, which is what a link to it is written with. */
  target: string | null;
  /** A word or two beside the label: qualifiers, or how many use it. */
  note: string;
  /** A line below it: a page's properties. */
  detail: string;
  /** What choosing it counts as having picked, if it is a page. */
  pick: Pick | null;
}

/** How a list is moved through. */
export type Mode =
  /** The entry is written into the text as it is moved to, and "as typed" is
   * a place past either end: a link's name is what was chosen. */
  | 'preview'
  /** The entry is only marked, the first at first, and written when accepted. */
  | 'highlight';

/** What a list is asked for: what has been typed, or Ctrl-Space, which wants
 * entries even where nothing has been typed. */
export type Request = 'typing' | 'asked';

/** What is being completed where the caret is, and what to offer for it. */
export interface Target {
  /** What choosing replaces. */
  from: number;
  to: number;
  /** Where what was typed ends: what is searched for is `from` to here. */
  nameEnd: number;
  mode: Mode;
  /** Whether there is nothing to offer until something is typed (Ctrl-Space
   * asks all the same). */
  needsText: boolean;
  /** What the list is of, for those who can't see it. */
  label: string;
  /** What sort of thing is completed, and for what: a list is only ever kept
   * for a target of the same scope, never for another key's values. */
  scope: string;
  /** The entries for what was typed, best first. */
  list(typed: string, request: Request): Promise<Entry[]>;
}

/** The entry for a page: `insert` is what is written for it. */
export function pageEntry(hit: TitleHit, insert: string): Entry {
  return {
    insert,
    skip: 0,
    label: hit.alias ?? hit.entity.title,
    ranges: hit.ranges,
    target: hit.alias === null ? null : hit.entity.title,
    note: hit.qualifiers,
    detail: hit.properties
      .map((p) => (p.value === null ? `#${p.key}` : `${p.key}: ${p.value}`))
      .join(' · '),
    pick: { entity: hit.entity.id, qualifiers: hit.keys },
  };
}

/** Whether two targets are the same place: the list for one is the other's. */
function sameTarget(a: Target, b: Target): boolean {
  return a.scope === b.scope && a.from === b.from;
}

/** A list offered for what the caret is in. */
interface Open {
  target: Target;
  /** What the user typed, which is what is searched for. */
  typed: string;
  /** What `from` to `to` held before an entry was written into it, which
   * comes back if they leave the list: `typed` and any qualifiers after it. */
  restore: string;
  /** Entries that match, as far as is known: those for an earlier `typed`
   * until the search for this one has run (`fresh`). */
  hits: Entry[];
  /** Whether `hits` are for `typed`. */
  fresh: boolean;
  /** The entry the text was replaced by (`preview`) or that Enter would take
   * (`highlight`), or null. */
  selected: number | null;
  /** Whether Ctrl-Space asked for it, so that it is offered with no text. */
  asked: boolean;
}

/** Marks our own replacement of the link's text. */
const previewing = Annotation.define<boolean>();
const choose = StateEffect.define<number | null>();
const highlight = StateEffect.define<number>();
const dismiss = StateEffect.define();
const ask = StateEffect.define();
/** What a search was for: an answer is only for the list that still says the
 * same. */
interface Query {
  typed: string;
  scope: string;
  asked: boolean;
}

/** What a search found. */
const found = StateEffect.define<Query & { hits: Entry[] }>();

/** Whether `open` is still the list `query` was made from. */
const answers = (open: Open, query: Query) =>
  open.typed === query.typed &&
  open.target.scope === query.scope &&
  open.asked === query.asked;

/** Whether `open` shows rows for something other than what is written now,
 * which nothing may be chosen from. */
const behind = (open: Open) => !open.fresh && open.hits.length > 0;

/** What the caret is in, if it is anywhere that has a list. */
type TargetAt = (state: EditorState, pos: number) => Target | null;

/** What the search and the highlight say about the list that was open. */
function withEffects(before: Open | null, tr: Transaction): Open | null {
  let open = before;
  for (const e of tr.effects) {
    if (e.is(found) && open && answers(open, e.value)) {
      const first = open.target.mode === 'highlight' && e.value.hits.length > 0;
      open = {
        ...open,
        hits: e.value.hits,
        fresh: true,
        selected: first ? 0 : open.selected,
      };
    } else if (e.is(highlight) && open) {
      open = { ...open, selected: e.value };
    }
  }
  return open;
}

/** The list after our own replacement of the link's text: the same list, with
 * its target moved to where the text now is. */
function previewed(open: Open | null, tr: Transaction): Open | null {
  const picked = tr.effects.find((e) => e.is(choose));
  return (
    open && {
      ...open,
      target: {
        ...open.target,
        from: tr.changes.mapPos(open.target.from, -1),
        to: tr.changes.mapPos(open.target.to, 1),
      },
      selected: picked?.value ?? null,
    }
  );
}

/** The list after Ctrl-Space: one for the target, with nothing typed needed. */
function asked(
  open: Open | null,
  tr: Transaction,
  targetAt: TargetAt,
): Open | null {
  const target = targetAt(tr.state, tr.state.selection.main.head);
  // A link being previewed already has the entry in its text: what was
  // typed is what Escape puts back, not what is written now.
  if (
    target &&
    open?.target.mode === 'preview' &&
    sameTarget(open.target, target)
  ) {
    return { ...open, target, asked: true };
  }
  return (
    target && {
      target,
      typed: tr.state.doc.sliceString(target.from, target.nameEnd),
      restore: tr.state.doc.sliceString(target.from, target.to),
      hits: [],
      fresh: false,
      selected: null,
      asked: true,
    }
  );
}

/** The list after the caret or selection moved with no change to the text. */
function moved(
  open: Open | null,
  tr: Transaction,
  targetAt: TargetAt,
): Open | null {
  if (!tr.selection || !open) {
    return open;
  }
  const target = targetAt(tr.state, tr.state.selection.main.head);
  // Moving the caret about within a link is staying in it; anywhere
  // else the list was for the text that was left.
  if (
    !target ||
    open.target.mode === 'highlight' ||
    !sameTarget(open.target, target)
  ) {
    return null;
  }
  return { ...open, target };
}

/** Whether the change reached the target, brackets included. */
function touches(tr: Transaction, target: Target): boolean {
  let touched = false;
  tr.changes.iterChangedRanges((_a, _b, from, to) => {
    if (from <= target.to + 2 && to >= target.from - 2) {
      touched = true;
    }
  });
  return touched;
}

/** The list after text changed somewhere other than where it was typed in: it
 * stays for what it was made from, and goes if that has changed. */
function untouched(open: Open | null, tr: Transaction, target: Target) {
  // The list is for what it was made from: not for another key, and
  // where entries are only marked, not for text that has since changed.
  if (
    open?.target.scope !== target.scope ||
    (target.mode === 'highlight' &&
      tr.state.doc.sliceString(target.from, target.nameEnd) !== open.typed)
  ) {
    return null;
  }
  return { ...open, target };
}

/** The list after text was typed in the target. */
function typedIn(open: Open | null, tr: Transaction, target: Target) {
  const typed = tr.state.doc.sliceString(target.from, target.nameEnd);
  const nothing = typed.trim() === '' && target.needsText;
  return {
    target,
    typed,
    restore: tr.state.doc.sliceString(target.from, target.to),
    // The last answer stays up until the search for this one has run, if it
    // was of the same sort of thing.
    hits: nothing || open?.target.scope !== target.scope ? [] : open.hits,
    fresh: nothing,
    selected: null,
    asked: false,
  };
}

/** The list a transaction leaves: what was open, or what the caret is now in. */
function nextOpen(
  before: Open | null,
  tr: Transaction,
  targetAt: TargetAt,
): Open | null {
  // An action replaced the text, so a list for what it was is moot.
  if (tr.effects.some((e) => e.is(dismiss)) || tr.annotation(fromAction)) {
    return null;
  }
  const open = withEffects(before, tr);
  if (tr.annotation(previewing)) {
    return previewed(open, tr);
  }
  if (tr.effects.some((e) => e.is(ask))) {
    return asked(open, tr, targetAt);
  }
  if (!tr.docChanged) {
    return moved(open, tr, targetAt);
  }
  const target = targetAt(tr.state, tr.state.selection.main.head);
  if (!target) {
    return null;
  }
  // Typed in the item, or the link is new: the brackets are part of what
  // changed. Changes from elsewhere don't open a list.
  if (tr.annotation(fromGraph) || !touches(tr, target)) {
    return untouched(open, tr, target);
  }
  if (tr.state.selection.main.head > target.nameEnd) {
    return null;
  }
  return typedIn(open, tr, target);
}

export interface Completion {
  /** Pages whose titles match, best first, when the store that has them
   * answers. */
  search(query: string, limit: number): Promise<TitleHit[]>;
  /** Counts a page that was chosen. */
  pick(pick: Pick): void;
  /** Goes to the page a link reaches, making it if it goes nowhere. */
  follow(key: string): void;
  /** The keys and values of an entity's properties block. */
  properties: PropertySource;
}

/**
 * Completion in the editor: the page a `[[link]]` names, and in an entity's
 * properties block the keys the graph already uses, a key's values, and the
 * pages a reference property's value lists.
 *
 * The list is offered when the text is typed in (or the link is new), not when
 * the caret merely arrives. In a link, arrow keys or a click move into the list
 * and put the entry in the link, so what is written is what was chosen; Enter
 * accepts whatever is written and steps out of the link. Enter in a link that
 * was not being completed follows it. Elsewhere the first entry is marked,
 * arrow keys move the mark and Enter writes it (or, with nothing offered, is
 * the outliner's). Ctrl-Space asks for a list before anything is typed.
 *
 * The search isn't part of the keystroke: the character is drawn first, and
 * the search runs after, once per frame at most and for what is typed by then,
 * so typing quickly searches for what it has reached rather than for each
 * step on the way. The answer may come later still. One search is out at a
 * time, and the next is for what is typed when it comes back. The list shows
 * the last answer until the new one arrives, and a key that would choose from
 * it does nothing: it never chooses from an answer to something that has since
 * been changed. A key pressed before there is any list is the editor's, as it
 * would be with none. Either key starts the search, if it isn't out.
 */
export function completion(options: Completion): Extension {
  // Ids are the document's, and there may be more than one editor.
  const listId = `cm-completions-${++lists}`;
  /** Pages for what is typed, without the half-written link that is already
   * in the graph (a link to a name nobody has made is an entity, `~name`) and
   * would offer itself. */
  async function pages(
    typed: string,
    insert: (link: string) => string,
  ): Promise<Entry[]> {
    const query = typed.trim();
    const hits = await options.search(query, MAX_HITS);
    return hits
      .filter(
        (hit) =>
          !(hit.entity.id.startsWith('~') && hit.entity.title.trim() === query),
      )
      .map((hit) => pageEntry(hit, insert(hit.link)));
  }

  /** What the caret is in, if it is anywhere that has a list. */
  function targetAt(state: EditorState, pos: number): Target | null {
    const span = linkAt(state, pos);
    if (span) {
      return {
        ...span,
        mode: 'preview',
        needsText: true,
        label: 'Pages',
        scope: 'link',
        list: (typed) => pages(typed, (link) => link),
      };
    }
    return propertyTarget(options.properties, state, pos, (typed) =>
      pages(typed, (link) => `[[${link}]]`),
    );
  }

  const field = StateField.define<Open | null>({
    create: () => null,
    update: (before, tr) => nextOpen(before, tr, targetAt),
    provide: (f) => showTooltip.from(f, (open) => tooltip(open)),
  });

  /** The editors with a search out. */
  const searching = new WeakSet<EditorView>();

  /** Searches for what is typed, if that hasn't been done and no search is
   * out, and puts the answer in the state when it comes. */
  async function find(view: EditorView) {
    const open = view.state.field(field, false);
    if (!open || open.fresh || searching.has(view)) {
      return;
    }
    const query: Query = {
      typed: open.typed,
      scope: open.target.scope,
      asked: open.asked,
    };
    searching.add(view);
    let hits: Entry[] = [];
    try {
      hits = await open.target.list(
        query.typed,
        query.asked ? 'asked' : 'typing',
      );
    } catch (error) {
      console.warn("Couldn't search for completions", error);
    }
    searching.delete(view);
    // Shown or not, this is an update, after which the searcher asks again if
    // what is typed has moved on.
    view.dispatch({ effects: found.of({ ...query, hits }) });
  }

  function chosen(open: Open, index: number) {
    const pick = open.hits[index]?.pick;
    if (pick) {
      options.pick(pick);
    }
  }

  /** Counts the entry a link is left with in `state`, if it still says what
   * the entry wrote: another device may have changed it since. */
  function left(state: EditorState) {
    const open = state.field(field, false);
    if (open?.target.mode !== 'preview' || open.selected === null) {
      return;
    }
    const { from, to } = open.target;
    if (state.sliceDoc(from, to) === open.hits[open.selected]?.insert) {
      chosen(open, open.selected);
    }
  }

  /** Counts the entry a link was left with. Each one moved past is written into
   * the link, so which was chosen is known only when the list goes: by Enter,
   * by the caret leaving, or with the editor. Escape puts back what was typed
   * first, and typing on is no longer the entry. */
  const counter = ViewPlugin.fromClass(
    class {
      constructor(private readonly view: EditorView) {}
      update(update: ViewUpdate) {
        if (!update.state.field(field) && !update.docChanged) {
          left(update.startState);
        }
      }
      destroy() {
        left(this.view.state);
      }
    },
  );

  /** Runs the search once the keystroke that wants it has been drawn: on the
   * next frame, then in a task of its own after it is painted. */
  const searcher = ViewPlugin.fromClass(
    class {
      private frame = 0;
      private timer: ReturnType<typeof setTimeout> | undefined;
      constructor(private readonly view: EditorView) {}
      update(update: ViewUpdate) {
        const open = update.state.field(field);
        if (
          !open ||
          open.fresh ||
          this.frame !== 0 ||
          this.timer !== undefined
        ) {
          return;
        }
        this.frame = requestAnimationFrame(() => {
          this.frame = 0;
          this.timer = setTimeout(() => {
            this.timer = undefined;
            void find(this.view);
          }, 0);
        });
      }
      destroy() {
        cancelAnimationFrame(this.frame);
        clearTimeout(this.timer);
      }
    },
  );

  /** What writing the entry (or, with none, the text as typed) replaces. */
  function replaced(open: Open, index: number | null) {
    const { from, to } = open.target;
    return { from: from + (index === null ? 0 : open.hits[index]!.skip), to };
  }

  /** Writes the entry (or the text as typed) in place of what is being
   * completed, leaving the list open. */
  function pick(view: EditorView, open: Open, index: number | null) {
    const text = index === null ? open.restore : open.hits[index]!.insert;
    const { from, to } = replaced(open, index);
    view.dispatch({
      changes: { from, to, insert: text },
      selection: EditorSelection.cursor(from + text.length),
      annotations: previewing.of(true),
      effects: choose.of(index),
      scrollIntoView: true,
    });
  }

  /** Writes the entry and closes the list. */
  function accept(view: EditorView, open: Open, index: number) {
    const text = open.hits[index]!.insert;
    const { from, to } = replaced(open, index);
    chosen(open, index);
    view.dispatch({
      changes: { from, to, insert: text },
      selection: EditorSelection.cursor(from + text.length),
      effects: dismiss.of(null),
      userEvent: 'input.complete',
      scrollIntoView: true,
    });
  }

  /** What a click on an entry does. */
  function click(view: EditorView, index: number) {
    const open = current(view);
    if (!open) {
      return;
    }
    if (open.target.mode === 'preview') {
      pick(view, open, index);
    } else if (open.fresh) {
      accept(view, open, index);
    } else {
      // The row shown is for text that has since changed: show the right
      // ones, and let the click be made again on those.
      void find(view);
    }
  }

  function tooltip(open: Open | null): Tooltip | null {
    if (!open || open.hits.length === 0) {
      return null;
    }
    return {
      pos: open.target.from,
      above: false,
      create(view) {
        const dom = document.createElement('div');
        dom.className = 'cm-completions';
        dom.id = listId;
        dom.setAttribute('role', 'listbox');
        dom.setAttribute('aria-label', open.target.label);
        for (const [index, hit] of open.hits.entries()) {
          dom.append(
            row(hit, index === open.selected, `${listId}-${index}`, () =>
              click(view, index),
            ),
          );
        }
        return { dom };
      },
    };
  }

  const current = (view: EditorView) => view.state.field(field);

  /** Moves through the entries; in a link, past either end is back to what was
   * typed. */
  const move = (delta: 1 | -1) => (view: EditorView) => {
    // Don't wait for the frame: the list is wanted now.
    void find(view);
    const open = current(view);
    if (!open || open.hits.length === 0) {
      return false;
    }
    if (behind(open)) {
      return true;
    }
    if (open.target.mode === 'highlight') {
      const count = open.hits.length;
      const next = ((open.selected ?? 0) + delta + count) % count;
      view.dispatch({ effects: highlight.of(next) });
      return true;
    }
    const slots = open.hits.length + 1; // The entries, then "as typed".
    const at = open.selected ?? open.hits.length;
    const next = (at + delta + slots) % slots;
    pick(view, open, next === open.hits.length ? null : next);
    return true;
  };

  /** Marks the first or last entry, where entries are only marked. */
  const jump = (end: 'first' | 'last') => (view: EditorView) => {
    void find(view);
    const open = current(view);
    if (open?.target.mode !== 'highlight' || open.hits.length === 0) {
      return false;
    }
    if (behind(open)) {
      return true;
    }
    view.dispatch({
      effects: highlight.of(end === 'first' ? 0 : open.hits.length - 1),
    });
    return true;
  };

  const keys: KeyBinding[] = [
    { key: 'ArrowDown', run: move(1) },
    { key: 'ArrowUp', run: move(-1) },
    { key: 'PageDown', run: jump('last') },
    { key: 'PageUp', run: jump('first') },
    {
      key: 'Ctrl-Space',
      run: (view) => {
        if (!targetAt(view.state, view.state.selection.main.head)) {
          return false;
        }
        view.dispatch({ effects: ask.of(null) });
        return true;
      },
    },
    {
      key: 'Enter',
      run: (view) => {
        const { main } = view.state.selection;
        if (!main.empty) {
          return false;
        }
        if (current(view)?.target.mode === 'highlight') {
          // With nothing offered the key isn't ours: Enter in a properties
          // block starts a line.
          void find(view);
          const open = current(view);
          if (open && behind(open)) {
            return true;
          }
          const index = open?.selected ?? null;
          if (!open || index === null || open.hits.length === 0) {
            return false;
          }
          accept(view, open, index);
          return true;
        }
        const span = linkAt(view.state, main.head);
        if (!span) {
          return false;
        }
        if (current(view)) {
          // Accept what is written, and carry on after the link.
          view.dispatch({
            selection: EditorSelection.cursor(span.to + 2),
            effects: dismiss.of(null),
          });
        } else {
          options.follow(view.state.doc.sliceString(span.from, span.to));
        }
        return true;
      },
    },
    {
      // Puts back what was typed if an entry was chosen, or closes a list
      // that is showing. Otherwise it is the outliner's: leaving the block
      // leaves the list.
      key: 'Escape',
      run: (view) => {
        const open = current(view);
        if (!open) {
          return false;
        }
        if (open.target.mode === 'highlight') {
          if (open.hits.length === 0) {
            return false;
          }
          view.dispatch({ effects: dismiss.of(null) });
          return true;
        }
        if (open.selected === null) {
          return false;
        }
        pick(view, open, null);
        view.dispatch({ effects: dismiss.of(null) });
        return true;
      },
    },
  ];

  return [
    field,
    searcher,
    counter,
    keymap.of(keys),
    // Focus stays in the editor, so which entry Enter would write has to be
    // said there. A link's entry is in its text, which is read as it is.
    EditorView.contentAttributes.from(field, (open): Record<string, string> => {
      if (open?.target.mode !== 'highlight' || open.hits.length === 0) {
        return {};
      }
      return {
        'aria-controls': listId,
        ...(open.selected !== null && {
          'aria-activedescendant': `${listId}-${open.selected}`,
        }),
      };
    }),
    popupTheme('.cm-tooltip.cm-completions'),
  ];
}

/** One entry: the label with what was matched marked, what it will be written
 * as if that isn't what matched, a note, and a line of detail. */
function row(
  hit: Entry,
  selected: boolean,
  id: string,
  onChoose: () => void,
): HTMLElement {
  const el = document.createElement('div');
  el.id = id;
  el.setAttribute('role', 'option');
  el.setAttribute('aria-selected', String(selected));
  el.className = 'cm-completion';
  el.style.cssText = `padding:0.125rem 0.5rem;border-radius:0.25rem;cursor:pointer;${
    selected ? 'background:var(--surface-hover);' : ''
  }`;
  // Keeps the focus in the editor.
  el.addEventListener('mousedown', (e) => e.preventDefault());
  el.addEventListener('click', onChoose);

  const title = document.createElement('div');
  title.style.cssText =
    'white-space:nowrap;overflow:hidden;text-overflow:ellipsis;';
  let at = 0;
  for (const [start, end] of hit.ranges) {
    if (start > at) {
      title.append(hit.label.slice(at, start));
    }
    const mark = document.createElement('mark');
    mark.textContent = hit.label.slice(start, end);
    mark.style.cssText =
      'background:transparent;color:inherit;font-weight:600;text-decoration:underline;';
    title.append(mark);
    at = end;
  }
  title.append(hit.label.slice(at));
  if (hit.target !== null) {
    const target = document.createElement('span');
    target.textContent = `→ ${hit.target}`;
    target.className = 'cm-completion-alias';
    target.style.cssText = 'opacity:0.7;margin-left:0.25rem;';
    title.append(target);
  }
  if (hit.note) {
    const note = document.createElement('span');
    note.textContent = hit.note;
    note.className = 'cm-completion-note';
    note.style.cssText = 'opacity:0.7;margin-left:0.25rem;';
    title.append(note);
  }
  el.append(title);

  if (hit.detail) {
    const detail = document.createElement('div');
    detail.className = 'cm-completion-detail';
    detail.style.cssText =
      'opacity:0.6;font-size:0.75rem;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;';
    detail.textContent = hit.detail;
    el.append(detail);
  }
  return el;
}
