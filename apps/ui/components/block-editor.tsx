'use client';

import {
  useEffect,
  useLayoutEffect,
  useRef,
  useSyncExternalStore,
} from 'react';

import { defaultKeymap, insertNewline } from '@codemirror/commands';
import { EditorState, Prec } from '@codemirror/state';
import { EditorView, keymap, type KeyBinding } from '@codemirror/view';
import { useRouter } from 'next/navigation';

import { useEditing, type Caret, type Editing } from './editing-context';
import { useView } from './use-view';

import type { Graph } from '@/lib/graph';

import { actionsMenu } from '@/lib/actions';
import { autoBrackets } from '@/lib/auto-brackets';
import { fromGraph } from '@/lib/cm-annotations';
import { completion } from '@/lib/completion';
import { aliasActions } from '@/lib/alias-actions';
import { linkActions } from '@/lib/link-actions';
import { propertyActions } from '@/lib/property-actions';
import { moveKeyName } from '@/lib/move-keys';

const isHighSurrogate = (s: string, i: number) => {
  const c = s.charCodeAt(i);
  return c >= 0xd8_00 && c <= 0xdb_ff;
};

/** Makes the editor show what the graph has for the block. */
function resync(editor: EditorView, graph: Graph, id: string) {
  let text: string;
  try {
    text = graph.blockText(id);
  } catch {
    return; // Deleted; this editor is about to go.
  }
  const now = editor.state.doc.toString();
  if (text === now) {
    return;
  }
  editor.dispatch({
    changes: diff(now, text),
    annotations: fromGraph.of(true),
  });
}

/** The smallest edit that turns `from` into `to`. */
function diff(from: string, to: string) {
  let start = 0;
  while (
    start < from.length &&
    start < to.length &&
    from[start] === to[start]
  ) {
    start++;
  }
  if (start > 0 && isHighSurrogate(from, start - 1)) {
    start--;
  }
  let endFrom = from.length;
  let endTo = to.length;
  while (
    endFrom > start &&
    endTo > start &&
    from[endFrom - 1] === to[endTo - 1]
  ) {
    endFrom--;
    endTo--;
  }
  if (
    endFrom < from.length &&
    endFrom > 0 &&
    isHighSurrogate(from, endFrom - 1)
  ) {
    endFrom++;
    endTo++;
  }
  return { from: start, to: endFrom, insert: to.slice(start, endTo) };
}

/**
 * What can be done to a block from its editor, by key or by the toolbar on a
 * touch screen. Each says where editing continues before it changes the
 * structure, since the block is remounted by it.
 */
export function blockCommands(id: string, editing: () => Editing) {
  const head = (view: EditorView) => view.state.selection.main.head;
  const restructure =
    (
      act: (graph: Editing['graph']) => boolean,
      done: string,
      refused: string,
    ) =>
    (view: EditorView) => {
      const { graph, edit, announce } = editing();
      edit(id, head(view));
      announce(act(graph) ? done : refused);
      return true;
    };
  return {
    indent: restructure((g) => g.indent(id), 'Indented', "Can't indent"),
    outdent: restructure((g) => g.outdent(id), 'Outdented', "Can't outdent"),
    moveUp: restructure(
      (g) => g.moveSibling(id, -1),
      'Moved up',
      "Can't move up",
    ),
    moveDown: restructure(
      (g) => g.moveSibling(id, 1),
      'Moved down',
      "Can't move down",
    ),
  };
}

/**
 * The outliner's keys. Each acts on the graph, then says where editing
 * continues; the blocks it moved are remounted by React, so the caret travels
 * as part of the state rather than in the editor.
 */
function outlinerKeys(
  id: string,
  latest: { current: Editing },
  properties: { current: boolean },
): KeyBinding[] {
  const head = (view: EditorView) => view.state.selection.main.head;
  const collapsed = (view: EditorView) => view.state.selection.main.empty;
  const neighbour = (delta: -1 | 1) => {
    const { order } = latest.current;
    return order[order.indexOf(id) + delta];
  };
  const go = (to: string | undefined, caret: Caret) => {
    if (to === undefined) {
      return false;
    }
    latest.current.edit(to, caret);
    return true;
  };
  const commands = blockCommands(id, () => latest.current);
  // In an excerpt only the text changes: the blocks around this one aren't all
  // shown, so a key that would change the structure does nothing there.
  const fixed = () => latest.current.extent === 'excerpt';
  return [
    {
      key: 'Enter',
      run: (view) => {
        if (fixed()) {
          latest.current.stop(id);
          return true;
        }
        if (!collapsed(view)) {
          return false;
        }
        const { graph, edit } = latest.current;
        // In the properties block each property is a line, so Enter starts
        // another, until it is pressed on the empty last line: that line was
        // only waiting for a property, so it goes and the body begins.
        if (properties.current && view.state.doc.length > 0) {
          const line = view.state.doc.lineAt(head(view));
          if (line.number !== view.state.doc.lines || line.length > 0) {
            return insertNewline(view);
          }
          view.dispatch({ changes: { from: line.from - 1, to: line.to } });
          edit(graph.split(id, view.state.doc.length), 'start');
          return true;
        }
        // Enter in an empty block steps out a level, as in most outliners;
        // at the top level there is nowhere to go, so it splits as usual.
        if (view.state.doc.length === 0) {
          edit(id, 0);
          if (graph.outdent(id)) {
            return true;
          }
        }
        // At the start of a block with text the new block is an empty one
        // before it, so the caret stays where it is.
        const atStart = head(view) === 0 && view.state.doc.length > 0;
        if (atStart) {
          edit(id, 0);
        }
        const created = graph.split(id, head(view));
        if (!atStart) {
          edit(created, 'start');
        }
        return true;
      },
    },
    { key: 'Shift-Enter', run: insertNewline },
    { key: 'Tab', run: (view) => !fixed() && commands.indent(view) },
    { key: 'Shift-Tab', run: (view) => !fixed() && commands.outdent(view) },
    {
      key: 'Backspace',
      run: (view) => {
        if (!collapsed(view) || head(view) !== 0) {
          return false;
        }
        if (fixed()) {
          return true;
        }
        const { graph, edit } = latest.current;
        const merged = graph.mergeIntoPrevious(id);
        if (merged) {
          edit(merged.into, merged.at);
        }
        return true;
      },
    },
    {
      key: 'ArrowUp',
      run: (view) =>
        collapsed(view) && view.state.doc.lineAt(head(view)).number === 1
          ? go(neighbour(-1), 'end')
          : false,
    },
    {
      key: 'ArrowDown',
      run: (view) =>
        collapsed(view) &&
        view.state.doc.lineAt(head(view)).number === view.state.doc.lines
          ? go(neighbour(1), 'start')
          : false,
    },
    {
      key: 'ArrowLeft',
      run: (view) =>
        collapsed(view) && head(view) === 0 ? go(neighbour(-1), 'end') : false,
    },
    {
      key: 'ArrowRight',
      run: (view) =>
        collapsed(view) && head(view) === view.state.doc.length
          ? go(neighbour(1), 'start')
          : false,
    },
    {
      key: moveKeyName('ArrowUp'),
      run: (view) => fixed() || commands.moveUp(view),
    },
    {
      key: moveKeyName('ArrowDown'),
      run: (view) => fixed() || commands.moveDown(view),
    },
    {
      key: 'Escape',
      run: () => {
        latest.current.stop(id);
        return true;
      },
    },
    // Undo is the graph's, so it covers structure and other blocks too.
    {
      key: 'Mod-z',
      run: () => {
        latest.current.graph.undo();
        return true;
      },
    },
    {
      key: 'Mod-Shift-z',
      run: () => {
        latest.current.graph.redo();
        return true;
      },
    },
    {
      key: 'Mod-y',
      run: () => {
        latest.current.graph.redo();
        return true;
      },
    },
  ];
}

/**
 * A block's Markdown as a CodeMirror editor bound to the graph: what is typed
 * goes into the block's text as the splice that was typed, and changes that
 * arrive from elsewhere are applied to the editor as the smallest edit.
 */
export function BlockEditor({
  id,
  caret,
  properties,
}: Readonly<{
  id: string;
  caret: Caret;
  /** Whether this is its entity's properties block, which is completed. */
  properties: boolean;
}>) {
  const editing = useEditing()!;
  const { graph } = editing;
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const router = useRouter();
  const nav = useView();
  const go = useRef({ router, nav });
  go.current = { router, nav };
  // The key handlers outlive a render, so they read the latest state from here.
  const latest = useRef(editing);
  latest.current = editing;
  // Read by the completion source, which outlives a render: a block can become
  // a properties block while it is being edited.
  const isProperties = useRef(properties);
  isProperties.current = properties;
  // Removing a focused editor fires a blur, which isn't the user leaving it.
  // React removes the DOM before it runs ordinary effects' cleanups, but after
  // layout effects', so this flag is set in time.
  const closing = useRef(false);
  useLayoutEffect(() => {
    closing.current = false;
    return () => {
      closing.current = true;
    };
  }, []);

  useEffect(() => {
    const doc = graph.blockText(id);
    let anchor = 0;
    if (caret === 'end') {
      anchor = doc.length;
    } else if (caret !== 'start') {
      anchor = Math.min(caret, doc.length);
    }
    const editor = new EditorView({
      parent: host.current!,
      state: EditorState.create({
        doc,
        selection: { anchor },
        extensions: [
          EditorView.lineWrapping,
          // CodeMirror turns the platform's spell checker off by default; blocks
          // are prose, so let it underline.
          EditorView.contentAttributes.of({ spellcheck: 'true' }),
          autoBrackets(),
          // Before the completion list, so that an open menu has the arrows and
          // Enter; with none open it takes only Alt-Enter. What it offers is
          // from the providers: another kind of action is another entry here.
          Prec.highest(
            actionsMenu([
              linkActions({
                choices: (key) => graph.linkChoices(key),
                pick: (pick) => graph.pick(pick),
              }),
              aliasActions({
                active: () => isProperties.current,
                choices: (pos) => graph.aliasChoices(id, pos),
                rename: (entity, name) => {
                  graph.renameEntity(entity, name);
                },
              }),
              propertyActions({
                active: () => isProperties.current,
                suggest: (limit) => graph.suggestProperties(id, limit),
              }),
            ]),
          ),
          // Before the outliner's keys: in a link the arrows and Enter are the
          // list's, and so is Enter where an entry is marked in a properties block.
          Prec.highest(
            completion({
              search: (query, limit) => graph.searchTitles(query, limit),
              pick: (pick) => graph.pick(pick),
              follow: (key) => {
                let target: string;
                try {
                  target = graph.followLink(key);
                } catch {
                  // Empty, which goes nowhere, or ambiguous, which has a page to choose on.
                  if (graph.linkMatches(key).length < 2) {
                    return;
                  }
                  const { nav, router } = go.current;
                  router.push(
                    nav.href({
                      path: '/disambiguate/',
                      main: null,
                      open: nav.open,
                      search: nav.search,
                      link: key,
                    }),
                  );
                  return;
                }
                go.current.router.push(go.current.nav.toMain(target));
              },
              properties: {
                keys: (query, limit) => graph.propertyKeys(query, limit),
                values: (key, query, limit) =>
                  graph.propertyValues(key, query, limit),
                takesRefs: (key) => graph.propertyTakesRefs(key),
                active: () => isProperties.current,
              },
            }),
          ),
          Prec.highest(keymap.of(outlinerKeys(id, latest, isProperties))),
          keymap.of(defaultKeymap),
          EditorView.updateListener.of((update) => {
            if (!update.docChanged) {
              return;
            }
            if (update.transactions.some((t) => t.annotation(fromGraph))) {
              return;
            }
            const changes: [number, number, string][] = [];
            update.changes.iterChanges((from, to, _fromB, _toB, inserted) =>
              changes.push([from, to, inserted.toString()]),
            );
            // Each change is in terms of the document before them all, so
            // from the end backwards they stay valid.
            try {
              for (const [from, to, insert] of changes.reverse()) {
                graph.spliceText(id, from, to - from, insert);
              }
            } catch (error) {
              // The block is gone or moved on under us (another device), so
              // the editor is ahead of the replica: show what the replica has
              // rather than let later offsets drift.
              console.warn("Couldn't apply typing to the graph", error);
              // CodeMirror won't take a dispatch while it is still updating.
              queueMicrotask(() => resync(update.view, graph, id));
              latest.current.announce('That block changed elsewhere');
            }
          }),
          EditorView.domEventHandlers({
            // Losing the window's focus isn't leaving the block.
            blur: () => {
              if (!closing.current && document.hasFocus()) {
                latest.current.stop(id);
              }
            },
            // An outline pastes as blocks, and one bullet as its text; anything
            // else is left to the editor as the text it is.
            paste: (event, view) => {
              const text = event.clipboardData?.getData('text/plain');
              if (!text) {
                return false;
              }
              const pasted = graph.classifyPaste(text);
              // An excerpt changes no structure, so an outline goes in as the
              // text it is.
              if (
                pasted.kind === 'plain' ||
                (pasted.kind !== 'block' && latest.current.extent === 'excerpt')
              ) {
                return false;
              }
              event.preventDefault();
              if (pasted.kind === 'block') {
                view.dispatch({
                  ...view.state.replaceSelection(pasted.text),
                  userEvent: 'input.paste',
                  scrollIntoView: true,
                });
                return true;
              }
              // The block's own text is saved first: it may be about to go.
              graph.settle();
              const made = graph.pasteIntoBlock(id, text);
              const last = made.at(-1);
              if (last !== undefined) {
                latest.current.edit(last, 'end');
              }
              latest.current.announce(`${made.length} blocks pasted`);
              return true;
            },
          }),
          EditorView.theme({
            '&': { backgroundColor: 'transparent', color: 'inherit' },
            '&.cm-focused': { outline: 'none' },
            '.cm-scroller': { fontFamily: 'inherit', lineHeight: 'inherit' },
            '.cm-content': { padding: '0', caretColor: 'currentColor' },
            '.cm-line': { padding: '0' },
            // The defaults assume a light background.
            '.cm-cursor, .cm-dropCursor': { borderLeftColor: 'currentColor' },
            '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground':
              {
                background: 'var(--selection)',
              },
          }),
        ],
      }),
    });
    view.current = editor;
    // The editor is new, so focusing it would have the browser scroll to it by
    // its own rules (engines differ, and some jump). Take focus quietly and
    // have CodeMirror bring the caret into view in whatever scrolls the page,
    // with room below so the caret isn't left against the edge.
    editor.contentDOM.focus({ preventScroll: true });
    editor.dispatch({
      effects: EditorView.scrollIntoView(editor.state.selection.main, {
        y: 'nearest',
        yMargin: 48,
      }),
    });
    return () => {
      editor.destroy();
      view.current = null;
    };
    // The caret is only where editing starts.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [graph, id]);

  // Follow the graph. Compared with the graph's own text rather than what was
  // last rendered, which can lag a keystroke behind.
  const revision = useSyncExternalStore(
    graph.subscribe,
    graph.getRevision,
    graph.getRevision,
  );
  useEffect(() => {
    const editor = view.current;
    if (!editor) {
      return;
    }
    resync(editor, graph, id);
  }, [graph, id, revision]);

  return <div ref={host} className="whitespace-pre-wrap break-words" />;
}
