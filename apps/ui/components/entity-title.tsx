'use client';

import { useCallback, useEffect, useId, useRef, useState } from 'react';

import { Skeleton } from './boundary';
import { useMenu } from './use-menu';

import type { EntityId } from '@/lib/model';

import { useDisplayTitle } from '@/lib/day-format';
import { useGraph, useWatch } from '@/lib/use-graph';

const itemClass =
  'block w-full truncate rounded px-3 py-1.5 text-left text-sm hover:bg-surface-hover focus:bg-surface-hover coarse:py-3';

/**
 * The heading of the entity in the main pane, which can be renamed in place:
 * Enter, or leaving the field, keeps the new name and Escape drops it. The old
 * name stays as an alias, so links written against it still work. Journals and
 * property entities are identified by their date or name, so theirs is just a
 * heading.
 *
 * Alt-Enter on the heading offers the rename: to a name typed, or to any of
 * the entity's aliases.
 */
export function EditableTitle({ id }: Readonly<{ id: EntityId }>) {
  const graph = useGraph();
  const entity = useWatch({ read: 'entity', id });
  const title = entity?.title ?? '';
  const shown = useDisplayTitle(title);
  const [draft, setDraft] = useState<string | null>(null);
  const field = useRef<HTMLInputElement>(null);
  const [aliases, setAliases] = useState<string[] | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLSpanElement>(null);
  const menuId = useId();
  const closeMenu = useCallback(() => {
    setAliases(null);
  }, []);
  useMenu({
    open: aliases !== null,
    close: closeMenu,
    button,
    menu,
  });
  const editing = draft !== null;
  // Focus the field when renaming starts, not on every keystroke: the focus
  // handler selects the whole name.
  useEffect(() => {
    if (editing) {
      field.current?.focus();
    }
  }, [editing]);
  if (!entity) {
    return <Skeleton className="h-8 w-1/3" />;
  }
  if (!entity.renamable) {
    // A day drawn in a format still says which day it is, for what reads the
    // page without running it: the published site's check among them.
    return shown === title ? (
      <>{title}</>
    ) : (
      <time dateTime={title}>{shown}</time>
    );
  }

  const finish = (keep: boolean) => {
    const name = draft?.trim();
    setDraft(null);
    if (keep && name && name !== title) {
      graph.renameEntity(id, name);
    }
  };

  return draft === null ? (
    <span className="relative block">
      <button
        ref={button}
        type="button"
        title="Rename"
        aria-haspopup="menu"
        aria-expanded={aliases !== null}
        aria-controls={aliases === null ? undefined : menuId}
        className="cursor-text text-left hover:underline hover:decoration-dotted"
        onClick={() => {
          setAliases(null);
          setDraft(title);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && e.altKey) {
            // Not the click Enter makes of a button: that renames by typing.
            e.preventDefault();
            if (aliases === null) {
              void graph.answer(() => graph.aliasNames(id)).then(setAliases);
            } else {
              closeMenu();
            }
          }
        }}
      >
        {title}
      </button>
      {aliases !== null && (
        <span
          ref={menu}
          id={menuId}
          role="menu"
          aria-label="Rename"
          className="absolute left-0 top-full z-(--z-overlay) mt-1 block min-w-48 rounded-lg border border-border bg-surface p-1 text-base font-normal shadow-overlay"
        >
          <button
            type="button"
            role="menuitem"
            className={itemClass}
            onClick={() => {
              setAliases(null);
              setDraft(title);
            }}
          >
            Rename…
          </button>
          {aliases.map((alias) => (
            <button
              key={alias}
              type="button"
              role="menuitem"
              className={itemClass}
              onClick={() => {
                setAliases(null);
                graph.renameEntity(id, alias);
                button.current?.focus();
              }}
            >
              Rename to {alias}
            </button>
          ))}
        </span>
      )}
    </span>
  ) : (
    <input
      ref={field}
      aria-label="Name"
      value={draft}
      className="w-full rounded bg-transparent outline outline-1 outline-edit-outline"
      onChange={(e) => {
        setDraft(e.target.value);
      }}
      onFocus={(e) => {
        e.target.select();
      }}
      onBlur={() => {
        finish(true);
      }}
      onKeyDown={(e) => {
        if (e.key === 'Enter') {
          finish(true);
        } else if (e.key === 'Escape') {
          finish(false);
        }
      }}
    />
  );
}
