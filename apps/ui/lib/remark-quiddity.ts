import { visit } from 'unist-util-visit';

import type { PhrasingContent, Root } from 'mdast';

/** Stands in for an inline property in the text the Markdown parser sees. */
export const PROP_OPEN = '';
export const PROP_CLOSE = '';

// `[label](dest)` where dest is an entity link or block reference. Markdown
// reads these itself unless the name has a space, so the text node is searched
// for them too; the label here is plain text, as the Markdown parser has
// already taken the formatted ones. A `[[` inside `[[` starts the link again,
// and `((` straight after a word is a call, as the parser of the block's text
// has it.
const TOKEN = new RegExp(
  String.raw`\[([^\[\]]+)\]\(\s*(?:\[\[([^\]]+)\]\]|\(\(([^)\s]+)\)\))\s*\)|` +
    String.raw`\[\[((?:(?!\[\[)[^\]])+)\]\]|(?<![\p{L}\p{M}\p{N}_])\(\(([^)]+)\)\)|` +
    String.raw`${PROP_OPEN}(\d+)${PROP_CLOSE}`,
  'gu',
);

const custom = (
  name: string,
  properties: Record<string, string>,
  text: string,
): PhrasingContent => ({
  type: 'text',
  value: text,
  data: { hName: name, hProperties: properties },
});

/** A numbered item's number as written, with its `.` or `)`. */
const MARKER = /^\s*(\d{1,9}[.)])/;

/** Whether a block's text opens with a numbered item, whose number then stands
 * where the block's bullet would. */
export const startsNumbered = (text: string): boolean =>
  /^ {0,3}\d{1,9}[.)](?:\s|$)/.test(text);

export function remarkQuiddity() {
  return (tree: Root, file: { value: unknown }) => {
    // Markdown counts on from a list's first number; each item keeps the one it
    // was written with.
    const source = String(file.value);
    visit(tree, 'listItem', (node) => {
      const start = node.position?.start.offset;
      const marker =
        start === undefined
          ? undefined
          : MARKER.exec(source.slice(start, start + 16))?.[1];
      if (marker) {
        node.data = { hProperties: { dataMarker: marker } };
      }
    });
    // Markdown links whose destination is an entity or a block, such as
    // `[text]([[Name]])`, keep their formatted children.
    visit(tree, 'link', (node) => {
      const entity = /^\[\[(.+)\]\]$/.exec(node.url);
      const block = /^\(\(([^\s()]+)\)\)$/.exec(node.url);
      if (!entity && !block) {
        return;
      }
      node.data = {
        hName: 'quiddity-to',
        hProperties: entity
          ? { kind: 'entity', to: entity[1]! }
          : { kind: 'block', to: block![1]! },
      };
    });
    visit(tree, 'text', (node, index, parent) => {
      if (!parent || index === undefined) {
        return;
      }
      const parts: PhrasingContent[] = [];
      let last = 0;
      for (const m of node.value.matchAll(TOKEN)) {
        if (m.index > last) {
          parts.push({ type: 'text', value: node.value.slice(last, m.index) });
        }
        if (m[1] !== undefined) {
          const props =
            m[2] === undefined
              ? { kind: 'block', to: m[3]! }
              : { kind: 'entity', to: m[2] };
          parts.push(custom('quiddity-to', props, m[1]));
        } else if (m[4] !== undefined) {
          parts.push(custom('quiddity-link', { name: m[4] }, m[4]));
        } else if (m[5] === undefined) {
          parts.push(custom('quiddity-prop', { index: m[6]! }, ''));
        } else {
          parts.push(custom('quiddity-ref', { id: m[5] }, m[0]));
        }
        last = m.index + m[0].length;
      }
      if (parts.length === 0) {
        return;
      }
      if (last < node.value.length) {
        parts.push({ type: 'text', value: node.value.slice(last) });
      }
      parent.children.splice(index, 1, ...parts);
      return index + parts.length;
    });
  };
}
