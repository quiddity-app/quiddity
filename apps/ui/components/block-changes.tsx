'use client';

import { useState, type ReactNode } from 'react';

import { EntityLink } from './entity-link';
import { Button, ErrorLine, textLinkClass } from './ui';

import type {
  AuditEvent,
  BlockChanged,
  ChangeContents,
  EntityId,
  EntityThen,
  PlaceThen,
} from '@/lib/model';

import { useGraph } from '@/lib/use-graph';
import { wordDiff } from '@/lib/word-diff';

/** Blocks drawn at first, and added by "Show more". */
const ROWS = 50;

const textClass = 'whitespace-pre-wrap break-words';
const addedClass = `${textClass} bg-surface-added`;
const removedClass = `${textClass} bg-surface-removed`;

/** A block's text, or words for its having none. */
function Text({ text }: Readonly<{ text: string }>) {
  return text.trim() === '' ? (
    <span className="text-ink-secondary">an empty block</span>
  ) : (
    <span className={textClass}>{text}</span>
  );
}

function EntityName({ entity }: Readonly<{ entity: EntityThen }>) {
  const title = entity.title || 'Untitled';
  return entity.live ? (
    <EntityLink id={entity.id} className={textLinkClass}>
      {title}
    </EntityLink>
  ) : (
    <span title="No longer in the graph">{title}</span>
  );
}

/** Where a block was, to follow "from" or "to". */
function Where({ place }: Readonly<{ place: PlaceThen }>) {
  const { entity, parent } = place;
  if (!parent) {
    return 'a page of its own';
  }
  return (
    <>
      {parent.id === entity.id ? (
        'the top level of '
      ) : (
        <>under “{parent.text.split('\n', 1)[0]}” in </>
      )}
      <EntityName entity={entity} />
    </>
  );
}

/** What happened to one block. Each kind says so in a word, so that nothing
 * rests on colour. */
function Change({ change }: Readonly<{ change: BlockChanged['change'] }>) {
  switch (change.kind) {
    case 'added': {
      return (
        <>
          <span className="text-ink-secondary">Added</span>{' '}
          <ins className={`${addedClass} no-underline`}>
            <Text text={change.text} />
          </ins>
        </>
      );
    }
    case 'removed': {
      return (
        <>
          <span className="text-ink-secondary">Removed</span>{' '}
          <del className={`${removedClass} no-underline`}>
            <Text text={change.text} />
          </del>
        </>
      );
    }
    case 'edited': {
      return (
        <>
          <span className="text-ink-secondary">Edited</span>{' '}
          {wordDiff(change.from, change.to).map(({ kind, text }, i) => {
            switch (kind) {
              case 'same': {
                return (
                  <span key={i} className={textClass}>
                    {text}
                  </span>
                );
              }
              case 'added': {
                return (
                  <ins key={i} className={addedClass}>
                    {text}
                  </ins>
                );
              }
              case 'removed': {
                return (
                  <del key={i} className={removedClass}>
                    {text}
                  </del>
                );
              }
            }
          })}
        </>
      );
    }
    case 'moved': {
      const { text, from, to } = change;
      return from.parent?.id === to.parent?.id ? (
        <>
          <span className="text-ink-secondary">Reordered</span>{' '}
          <Text text={text} />
        </>
      ) : (
        <>
          <span className="text-ink-secondary">Moved</span> <Text text={text} />{' '}
          <span className="text-ink-secondary">
            from <Where place={from} /> to <Where place={to} />
          </span>
        </>
      );
    }
    case 'trashed': {
      return (
        <span className="text-ink-secondary">
          Deleted, with everything on it
        </span>
      );
    }
    case 'restored': {
      return (
        <span className="text-ink-secondary">
          Put back, with everything on it
        </span>
      );
    }
  }
}

/** Neighbouring changes in the same entity, together. */
function byEntity(changes: BlockChanged[]): BlockChanged[][] {
  const groups: BlockChanged[][] = [];
  for (const change of changes) {
    const last = groups.at(-1);
    if (last?.[0]?.entity.id === change.entity.id) {
      last.push(change);
    } else {
      groups.push([change]);
    }
  }
  return groups;
}

/** The blocks a change touched, under the entity each is in. */
function BlockChanges({
  contents,
  only,
  note,
}: Readonly<{
  contents: ChangeContents;
  only: EntityId | undefined;
  note: ReactNode;
}>) {
  const [shown, setShown] = useState(ROWS);
  const { changes, total, elsewhere } = contents;
  return (
    <div className="mt-1 border-l-2 border-border pl-3">
      {note ? <p className="text-ink-secondary">{note}</p> : null}
      {total + elsewhere === 0 ? (
        <p className="text-ink-secondary">No block was different afterwards.</p>
      ) : null}
      {byEntity(changes.slice(0, shown)).map((group) => (
        <div key={`${group[0]!.block}:${group[0]!.change.kind}`}>
          {group[0]!.entity.id === only ? null : (
            <p className="font-medium">
              <EntityName entity={group[0]!.entity} />
            </p>
          )}
          <ul>
            {group.map(({ block, change }) => (
              <li key={`${block}:${change.kind}`} className="py-0.5">
                <Change change={change} />
              </li>
            ))}
          </ul>
        </div>
      ))}
      {shown < changes.length ? (
        <Button compact onClick={() => setShown((n) => n + ROWS)}>
          Show more
        </Button>
      ) : null}
      {shown >= changes.length && changes.length < total ? (
        <p className="text-ink-secondary">
          The first {changes.length} of {total} blocks.
        </p>
      ) : null}
      {elsewhere > 0 ? (
        <p className="text-ink-secondary">
          {elsewhere === 1
            ? '1 block changed in another entity.'
            : `${elsewhere} blocks changed in other entities.`}
        </p>
      ) : null}
    </div>
  );
}

type Read =
  | { state: 'closed' }
  | { state: 'loading' }
  | { state: 'failed'; reason: string }
  | { state: 'read'; answer: ChangesRead };

/** What a change did, and anything there is to say of how that was measured. */
export interface ChangesRead {
  contents: ChangeContents;
  note?: ReactNode;
}

/**
 * A button that opens what a change did, which `load` reads: all of it, or
 * only what it did in the entity `only`. It is read when it is opened, since
 * that is slow for an old one, and what a change did doesn't change, so an edit
 * doesn't read it again. Whether it can be read here is for the caller to ask.
 */
export function ShowChanges({
  load,
  only,
}: Readonly<{ load: () => Promise<ChangesRead>; only?: EntityId }>) {
  const [read, setRead] = useState<Read>({ state: 'closed' });
  const open = async () => {
    setRead({ state: 'loading' });
    try {
      setRead({ state: 'read', answer: await load() });
    } catch (error) {
      const reason = error instanceof Error ? error.message : String(error);
      setRead({ state: 'failed', reason });
    }
  };
  return (
    <>
      <Button
        compact
        disabled={read.state === 'loading'}
        aria-expanded={read.state === 'read'}
        onClick={() => {
          if (read.state === 'read') {
            setRead({ state: 'closed' });
          } else {
            void open();
          }
        }}
      >
        {read.state === 'read' ? 'Hide changes' : 'Show changes'}
      </Button>
      {read.state === 'loading' ? (
        <p className="text-ink-secondary">Reading…</p>
      ) : null}
      {read.state === 'failed' ? <ErrorLine>{read.reason}</ErrorLine> : null}
      {read.state === 'read' ? (
        <BlockChanges
          contents={read.answer.contents}
          note={read.answer.note}
          only={only}
        />
      ) : null}
    </>
  );
}

/** What a change in the op log did, where that is offered. */
export function ShowEvent({
  event,
  only,
}: Readonly<{ event: AuditEvent; only?: EntityId }>) {
  const graph = useGraph();
  return graph.can('change-contents') ? (
    <ShowChanges
      only={only}
      load={async () => ({
        contents: await graph.changeContents(event, only),
      })}
    />
  ) : null;
}
