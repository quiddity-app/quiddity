'use client';

import { useContext, type CSSProperties } from 'react';

import { BlockEditor } from './block-editor';
import { EditableOutline } from './editing';
import { EditingContext, type Editing } from './editing-context';
import { Skeleton } from './boundary';
import { RenderedBlock, splitBlock } from './rendered-block';

import type { Block, EntityId, ResolvedLink } from '@/lib/model';

import { startsNumbered } from '@/lib/remark-quiddity';
import { useOutline, useWatch } from '@/lib/use-graph';

/** How many blocks down the chain of last children goes from `block`. */
function lastChain(block: Block): number {
  const last = block.children.at(-1);
  return last === undefined ? 0 : 1 + lastChain(last);
}

/**
 * A block's rendered text, which starts an edit when clicked or when Enter is
 * pressed on it, if the outline can be edited.
 */
function BlockText({
  block,
  links,
  editing,
  selected,
}: Readonly<{
  block: Block;
  links: Record<string, ResolvedLink>;
  editing: Editing | null;
  selected: boolean;
}>) {
  return (
    <div
      data-block-text
      // The block's own text, not its children's, so a selected parent and
      // child aren't painted twice.
      data-selected={selected ? '' : undefined}
      className={`min-h-[1.5em] break-words [&>*+*]:mt-1 ${editing ? 'cursor-text' : ''} ${selected ? 'rounded bg-selection' : ''}`}
      tabIndex={editing ? 0 : undefined}
      onClick={(e) => {
        // Links and chips do their own thing, and so do a PDF and selecting
        // text.
        const target = e.target as HTMLElement;
        if (
          !editing ||
          target.closest('a, button, input, [data-own-selection]')
        ) {
          return;
        }
        if (window.getSelection()?.toString()) {
          return;
        }
        editing.edit(block.id, 'end');
      }}
      onKeyDown={(e) => {
        if (editing && e.target === e.currentTarget && e.key === 'Enter') {
          e.preventDefault();
          editing.edit(block.id, 'end');
        }
      }}
    >
      <RenderedBlock block={block} links={links} />
    </div>
  );
}

/** One block: its text, rendered or being edited, then its children. */
function BlockRow({
  block,
  links,
}: Readonly<{ block: Block; links: Record<string, ResolvedLink> }>) {
  const editing = useContext(EditingContext);
  const current = editing?.current;
  // What the page calls it, which outlasts the store naming one made here.
  const name = editing?.graph.nameOf(block.id) ?? block.id;
  const isEditing = current?.id === name;
  const selected = editing?.selected.has(block.id) ?? false;
  // A block of nothing but properties is drawn as text lines, which need no bullet.
  // The bullet's place stays, so the lines line up with the text around them.
  const { prose, lineProps } = splitBlock(block);
  // A file has its bullet like any block: it is not only properties.
  const propsOnly =
    !isEditing && !block.blob && prose.trim() === '' && lineProps.length > 0;
  // A number of the block's own does the bullet's work. It is drawn where it is
  // typed, so nothing moves when editing starts.
  const numbered = !block.blob && startsNumbered(prose);
  return (
    <li
      // The track joining this block's bullet to its next sibling's runs down
      // the bullet's column, 4px short of each dot. `--bullet-top` is where the
      // dot's top edge is in the row, measured (0.867em less 1.5px: the first
      // baseline less half the x-height, with the text's padding). The track
      // starts 4px below the dot, which is 6px tall, and ends 4px above the
      // next one: the 4px between rows cancels the 4px of clearance, so it runs
      // past this row's bottom by exactly the dot's offset. The last sibling
      // has no next dot, so its track ends at the baseline of the last line in
      // the block, however deep: `--foot` is what lies between that baseline
      // and the row's bottom, which is the descent below it plus 2px of padding
      // for each block the chain of last children passes through. A block of a
      // single line ends above where its track would start, so it has none:
      // the bottom edge is above the top and the box has no height. A file's
      // dot sits at a fixed place instead. The properties block has no track:
      // it is a tinted panel of its own, not a bullet in the outline.
      className={`relative flex items-baseline gap-2 after:absolute after:w-px after:bg-track after:content-[''] after:top-[calc(var(--bullet-top)+10px)] not-last:after:-bottom-(--bullet-top) last:after:bottom-(--foot) [--descent:0.385em] ${
        block.partial ? 'after:hidden' : ''
      } ${
        block.blob
          ? '[--bullet-top:13px]'
          : '[--bullet-top:calc(0.867em-1.5px)]'
      } ${block.propertiesBlock ? 'rounded bg-surface-properties px-2 after:hidden' : 'after:left-[2.5px]'}`}
      style={
        {
          '--foot': `calc(${2 * (lastChain(block) + 1)}px + var(--descent))`,
        } as CSSProperties
      }
      data-properties-block={block.propertiesBlock ? '' : undefined}
      data-block-id={editing ? block.id : undefined}
      data-outline={editing?.scope}
    >
      <span
        aria-hidden
        data-bullet
        // The row aligns on baselines, and an empty box's baseline is its bottom
        // edge (margins don't move it), so the dot starts with its foot on the
        // baseline. Shifting it up by half the font's x-height (`ex`, so it
        // follows the font) less its own radius puts it level with the middle
        // of the first line's lowercase letters. A relative offset, not a
        // margin, since only that leaves the alignment alone. A file is drawn
        // above its caption, so its first baseline is the foot of the image:
        // that dot stays beside the top instead.
        className={`size-1.5 shrink-0 rounded-full bg-bullet ${
          block.blob
            ? 'mt-3.25 self-start'
            : 'relative bottom-[calc(0.5ex-3px)]'
        } ${propsOnly || numbered ? 'invisible' : ''}`}
      />
      <div className="min-w-0 flex-1 py-0.5">
        {isEditing ? (
          <BlockEditor
            id={name}
            caret={current.caret}
            properties={
              block.propertiesBlock || (editing?.isOffered(name) ?? false)
            }
          />
        ) : (
          <BlockText
            block={block}
            links={links}
            editing={editing}
            selected={selected}
          />
        )}
        {block.children.length > 0 && (
          <div className="mt-1">
            <Outline blocks={block.children} links={links} />
          </div>
        )}
        {block.cut && (
          <p className="mt-1 text-sm text-ink-muted">
            There is more under this, nested too deeply to show. Outdent it to
            see more.
          </p>
        )}
      </div>
    </li>
  );
}

/** Blocks as an outline. Editable if inside an `EditableOutline`. */
export function Outline({
  blocks,
  links,
  shows,
}: Readonly<{
  blocks: Block[];
  links: Record<string, ResolvedLink>;
  /** The entity these are all the blocks of, if they are one's: it is marked,
   * so that it can be told whether an entity is on show (`step-notice.tsx`). */
  shows?: EntityId;
}>) {
  const editing = useContext(EditingContext);
  return (
    <ul className="space-y-1" data-entity={shows}>
      {blocks.map((block) => (
        <BlockRow
          key={editing?.graph.nameOf(block.id) ?? block.id}
          block={block}
          links={links}
        />
      ))}
    </ul>
  );
}

/** An entity's blocks, editable in place. Throws if there is no such entity. */
export function EntityBody({ id }: Readonly<{ id: EntityId }>) {
  const entity = useOutline(id);
  if (entity === undefined) {
    // Not "empty", which nothing says yet.
    return (
      <div
        className="space-y-3"
        role="status"
        aria-label="Loading"
        data-outline-pending
      >
        <Skeleton className="h-4 w-full" />
        <Skeleton className="h-4 w-2/3" />
      </div>
    );
  }
  return (
    <EditableOutline
      entityId={id}
      shows={entity.id}
      blocks={entity.blocks}
      links={entity.links}
    />
  );
}

export function EntityTitle({ id }: Readonly<{ id: EntityId }>) {
  return <>{useWatch({ read: 'entity', id })?.title}</>;
}
