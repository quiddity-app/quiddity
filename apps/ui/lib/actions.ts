import { StateEffect, StateField, type EditorState } from '@codemirror/state';
import {
  EditorView,
  keymap,
  showTooltip,
  type KeyBinding,
  type Tooltip,
} from '@codemirror/view';

import { popupTheme } from './completion';

/** One thing the menu can do at the caret. */
export interface Action {
  /** Says which action this is, for tests and for a menu that is drawn again. */
  id: string;
  /** What it does, in the words the person will look for. Entity text is
   * untrusted, so it only ever goes in as text. */
  label: string;
  /** A word or two beside the label: what sort of thing it is. */
  note?: string;
  /** A line below it: what tells it from the others. */
  detail?: string;
  /** Does it. The menu is closed first, so the editor is as the person left it. */
  run(view: EditorView): void;
}

/** Where the menu was asked for. */
export interface ActionContext {
  state: EditorState;
  /** The caret. */
  pos: number;
}

/**
 * Offers actions for the text at the caret, or none. A provider owns one kind
 * of context (a link, a properties block) and returns nothing anywhere else,
 * so a new kind of action is a new provider in the list the editor is given:
 * the menu itself doesn't change. It is asked when the menu is opened, not
 * while typing, so it may read the graph freely.
 */
export type ActionProvider = (context: ActionContext) => readonly Action[];

interface Open {
  actions: readonly Action[];
  /** Where it was asked for, which is where it is drawn. */
  pos: number;
  selected: number;
}

const open = StateEffect.define<{ actions: readonly Action[]; pos: number }>();
const select = StateEffect.define<number>();
const close = StateEffect.define();

/** How many menus have been made, to give each its ids. */
let menus = 0;

/**
 * The actions menu: Alt-Enter (Option-Enter on a Mac) lists what the
 * providers offer at the caret, arrow keys move through it, Enter or a click
 * does one, and Escape, a click elsewhere or any edit or move of the caret
 * closes it. Alt-Enter again closes it too.
 *
 * Its keys take precedence only while it is open, so it must come before the
 * completion list in the editor's extensions; with no menu open the only key
 * it takes is Alt-Enter.
 */
export function actionsMenu(providers: readonly ActionProvider[]) {
  const listId = `cm-actions-${++menus}`;

  const field = StateField.define<Open | null>({
    create: () => null,
    update(before, tr) {
      let now = before;
      for (const e of tr.effects) {
        if (e.is(open)) {
          now = { ...e.value, selected: 0 };
        } else if (e.is(select) && now) {
          now = { ...now, selected: e.value };
        } else if (e.is(close)) {
          now = null;
        }
      }
      // What it offered was for the text and caret it was asked at.
      if (now === before && (tr.docChanged || tr.selection)) {
        return null;
      }
      return now;
    },
    provide: (f) => showTooltip.from(f, (state) => tooltip(state)),
  });

  function tooltip(menu: Open | null): Tooltip | null {
    if (!menu) {
      return null;
    }
    return {
      pos: menu.pos,
      above: false,
      create(view) {
        const dom = document.createElement('div');
        dom.className = 'cm-actions';
        dom.id = listId;
        dom.setAttribute('role', 'menu');
        dom.setAttribute('aria-label', 'Actions');
        // An entity with many aliases makes a long menu.
        dom.style.cssText = 'max-height:min(20rem,50vh);overflow-y:auto;';
        let marked: HTMLElement | undefined;
        if (menu.actions.length === 0) {
          const none = document.createElement('div');
          none.setAttribute('role', 'none');
          none.className = 'cm-actions-none';
          none.style.cssText = 'padding:0.125rem 0.5rem;opacity:0.7;';
          none.textContent = 'No actions here';
          dom.append(none);
        }
        for (const [index, action] of menu.actions.entries()) {
          const el = row(
            action,
            index === menu.selected,
            `${listId}-${index}`,
            () => {
              run(view, index);
            },
          );
          if (index === menu.selected) {
            marked = el;
          }
          dom.append(el);
        }
        return {
          dom,
          // The menu is drawn again when the mark moves, so bring it into view.
          mount: () => {
            marked?.scrollIntoView({ block: 'nearest' });
          },
        };
      },
    };
  }

  const current = (view: EditorView) => view.state.field(field);

  function run(view: EditorView, index: number) {
    const action = current(view)?.actions[index];
    if (!action) {
      return;
    }
    view.dispatch({ effects: close.of(null) });
    action.run(view);
  }

  const move = (delta: 1 | -1) => (view: EditorView) => {
    const menu = current(view);
    if (!menu) {
      return false;
    }
    const count = menu.actions.length;
    if (count > 0) {
      view.dispatch({
        effects: select.of((menu.selected + delta + count) % count),
      });
    }
    return true;
  };

  const keys: KeyBinding[] = [
    {
      key: 'Alt-Enter',
      run: (view) => {
        if (current(view)) {
          view.dispatch({ effects: close.of(null) });
          return true;
        }
        const pos = view.state.selection.main.head;
        const context = { state: view.state, pos };
        view.dispatch({
          effects: open.of({
            actions: providers.flatMap((p) => p(context)),
            pos,
          }),
        });
        return true;
      },
    },
    { key: 'ArrowDown', run: move(1) },
    { key: 'ArrowUp', run: move(-1) },
    {
      key: 'Enter',
      run: (view) => {
        const menu = current(view);
        if (!menu) {
          return false;
        }
        run(view, menu.selected);
        return true;
      },
    },
    {
      key: 'Escape',
      run: (view) => {
        if (!current(view)) {
          return false;
        }
        view.dispatch({ effects: close.of(null) });
        return true;
      },
    },
  ];

  return [
    field,
    keymap.of(keys),
    // Focus stays in the editor, so which action Enter would do is said there.
    EditorView.contentAttributes.from(field, (menu): Record<string, string> =>
      menu && menu.actions.length > 0
        ? {
            'aria-controls': listId,
            'aria-activedescendant': `${listId}-${menu.selected}`,
          }
        : {},
    ),
    EditorView.domEventHandlers({
      blur: (_event, view) => {
        if (current(view)) {
          view.dispatch({ effects: close.of(null) });
        }
      },
    }),
    popupTheme('.cm-tooltip.cm-actions'),
  ];
}

/** One action: the label, a note beside it and a line of detail below. */
function row(
  action: Action,
  selected: boolean,
  id: string,
  onChoose: () => void,
): HTMLElement {
  const el = document.createElement('div');
  el.id = id;
  el.setAttribute('role', 'menuitem');
  el.dataset.action = action.id;
  el.setAttribute('aria-current', String(selected));
  // 44px high on a touch screen, which `coarse:` is for (docs/Design language.md).
  el.className = 'cm-action flex flex-col justify-center coarse:min-h-11';
  el.style.cssText = `padding:0.125rem 0.5rem;border-radius:0.25rem;cursor:pointer;${
    selected ? 'background:var(--surface-hover);' : ''
  }`;
  // Keeps the focus in the editor.
  el.addEventListener('mousedown', (e) => {
    e.preventDefault();
  });
  el.addEventListener('click', onChoose);

  const title = document.createElement('div');
  title.style.cssText =
    'white-space:nowrap;overflow:hidden;text-overflow:ellipsis;';
  title.textContent = action.label;
  if (action.note) {
    const note = document.createElement('span');
    note.textContent = action.note;
    note.className = 'cm-action-note';
    note.style.cssText = 'opacity:0.7;margin-left:0.25rem;';
    title.append(note);
  }
  el.append(title);

  if (action.detail) {
    const detail = document.createElement('div');
    detail.className = 'cm-action-detail';
    detail.style.cssText =
      'opacity:0.6;font-size:0.75rem;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;';
    detail.textContent = action.detail;
    el.append(detail);
  }
  return el;
}
