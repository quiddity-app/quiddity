'use client';

import { useState } from 'react';

import { ShowChanges, ShowEvent } from './block-changes';
import { Region, Skeleton } from './boundary';
import { EntityLink } from './entity-link';
import {
  Button,
  ErrorLine,
  linkClass,
  textLinkClass,
  Page,
  pageTitle,
  sectionTitle,
} from './ui';

import type { AuditCommit, AuditLog, AuditNode } from '@/lib/model';

import { shortId } from '@/lib/device-id';
import { useDeferredRead, useGraph } from '@/lib/use-graph';

/** Rows drawn at first, and added by "Show more". */
const ROWS = 50;

const when = new Intl.DateTimeFormat(undefined, {
  dateStyle: 'medium',
  timeStyle: 'short',
});

/** `1 edit`, `2 edits`. */
export function count(n: number, one: string, many: string): string {
  return `${n} ${n === 1 ? one : many}`;
}

export function time(at: string | null): string {
  return at ? when.format(new Date(at)) : 'no time recorded';
}

const th = 'px-3 py-1 coarse:py-3 font-medium';
const cell = 'px-3 py-1 coarse:py-3';
const numeric = `${cell} text-right tabular-nums`;

/** What a node is called: its device's name if anyone gave it one, else the device or the node's ID. */
export function nodeName(node: AuditNode): string {
  return (
    node.deviceName ??
    (node.device ? shortId(node.device) : `Node ${node.node}`)
  );
}

/** Says what the report can and can't see, which is what history is kept. */
function Retention({ log }: Readonly<{ log: AuditLog }>) {
  const dropped = log.nodes.reduce((n, node) => n + node.droppedOps, 0);
  const folded = log.nodes.reduce((n, node) => n + node.commitsFolded, 0);
  return (
    <section aria-labelledby="retention" className="mb-8">
      <h2 id="retention" className={sectionTitle}>
        What is kept
      </h2>
      <p role="status" className="mb-2 font-medium">
        {log.compacted
          ? `History has been compacted: ${count(dropped, 'earlier operation has', 'earlier operations have')} been dropped.`
          : 'History has not been compacted: every change is kept.'}
      </p>
      <p className="text-ink-secondary">
        This lists the changes this device still holds. Compaction drops the
        oldest first once every device that is waited for has them, and tidying
        folds commits together, so older work shows less detail, or none.{' '}
        {folded > 0
          ? `Tidying has folded ${count(folded, 'commit', 'commits')} away.`
          : null}
      </p>
    </section>
  );
}

function Nodes({ log }: Readonly<{ log: AuditLog }>) {
  return (
    <section aria-labelledby="by-node" className="mb-8">
      <h2 id="by-node" className={sectionTitle}>
        By node
      </h2>
      <p className="mb-2 text-ink-secondary">
        A node is one replica that edited: a device starts a new one when it
        restarts. A change that edits text and moves a block counts in both
        columns.
      </p>
      {log.nodes.length === 0 ? (
        <p>None.</p>
      ) : (
        <table className="w-full border-collapse text-left">
          <thead>
            <tr className="border-b border-border">
              <th scope="col" className={th}>
                Node
              </th>
              <th scope="col" className={`${th} text-right`}>
                Text edits
              </th>
              <th scope="col" className={`${th} text-right`}>
                Structure
              </th>
              <th scope="col" className={`${th} text-right`}>
                Other
              </th>
              <th scope="col" className={th}>
                First – last
              </th>
              <th scope="col" className={`${th} text-right`}>
                Dropped
              </th>
              <th scope="col" className={`${th} text-right`}>
                Commits kept / folded
              </th>
            </tr>
          </thead>
          <tbody>
            {log.nodes.map((node) => (
              <tr key={node.node} className="border-b border-border">
                <th scope="row" className={`${cell} font-normal`}>
                  {nodeName(node)}
                  <code className="block break-all font-mono text-sm text-ink-secondary">
                    {node.node}
                  </code>
                </th>
                <td className={numeric}>{node.text}</td>
                <td className={numeric}>{node.structure}</td>
                <td className={numeric}>{node.bookkeeping}</td>
                <td className={cell}>
                  {node.first ? (
                    <>
                      {time(node.first)} – {time(node.last)}
                    </>
                  ) : (
                    'no time recorded'
                  )}
                </td>
                <td
                  className={numeric}
                  title="Operations compaction has thrown away from the start of this node's work."
                >
                  {node.droppedOps}
                </td>
                <td className={numeric}>
                  {node.commitsKept} / {node.commitsFolded}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}

function Entities({ log }: Readonly<{ log: AuditLog }>) {
  const [shown, setShown] = useState(ROWS);
  const names = new Map(log.nodes.map((n) => [n.node, nodeName(n)]));
  return (
    <section aria-labelledby="by-entity" className="mb-8">
      <h2 id="by-entity" className={sectionTitle}>
        By entity
      </h2>
      <p className="mb-2 text-ink-secondary">
        Entities with a text edit in the retained changes, or a commit still in
        history. Creating, moving and deleting blocks is not attributed to an
        entity: the op log doesn’t say which.
      </p>
      {log.entities.length === 0 ? (
        <p>None.</p>
      ) : (
        <>
          <table className="w-full border-collapse text-left">
            <thead>
              <tr className="border-b border-border">
                <th scope="col" className={th}>
                  Entity
                </th>
                <th scope="col" className={`${th} text-right`}>
                  Edits
                </th>
                <th scope="col" className={th}>
                  By
                </th>
                <th scope="col" className={th}>
                  Last edited
                </th>
                <th scope="col" className={`${th} text-right`}>
                  Commits kept
                </th>
              </tr>
            </thead>
            <tbody>
              {log.entities.slice(0, shown).map((entity) => (
                <tr key={entity.id} className="border-b border-border">
                  <th scope="row" className={`${cell} font-normal`}>
                    {entity.live ? (
                      <EntityLink id={entity.id} className={linkClass}>
                        {entity.title}
                      </EntityLink>
                    ) : (
                      <span title="No longer in the graph">{entity.title}</span>
                    )}
                  </th>
                  <td className={numeric}>{entity.edits}</td>
                  <td className={cell}>
                    {entity.nodes.map((n) => names.get(n) ?? n).join(', ')}
                  </td>
                  <td className={cell}>{time(entity.last)}</td>
                  <td className={numeric}>{entity.commitsKept}</td>
                </tr>
              ))}
            </tbody>
          </table>
          {shown < log.entities.length ? (
            <p className="mt-3 flex items-center gap-3">
              <span className="text-ink-secondary">
                {shown} of {log.entities.length}
              </span>
              <Button onClick={() => setShown((n) => n + ROWS)}>
                Show more
              </Button>
            </p>
          ) : null}
        </>
      )}
    </section>
  );
}

function Recent({ log }: Readonly<{ log: AuditLog }>) {
  const [shown, setShown] = useState(ROWS);
  const names = new Map(log.nodes.map((n) => [n.node, nodeName(n)]));
  return (
    <section aria-labelledby="recent" className="mb-8">
      <h2 id="recent" className={sectionTitle}>
        Changes
      </h2>
      <p className="mb-2 text-ink-secondary">
        {log.events.length < log.eventsTotal
          ? `The newest ${log.events.length} of ${log.eventsTotal} retained changes.`
          : `${count(log.eventsTotal, 'retained change', 'retained changes')}.`}{' '}
        Changes that only keep the books are left out.
      </p>
      {log.events.length === 0 ? (
        <p>None.</p>
      ) : (
        <>
          <ul>
            {log.events.slice(0, shown).map((event) => (
              <li
                key={`${event.node}:${event.counter}:${event.ops}`}
                className="border-b border-border py-1 coarse:py-3"
              >
                <span className="text-ink-secondary">{time(event.at)}</span>{' '}
                {names.get(event.node) ?? event.node}{' '}
                {event.entities.length > 0 ? (
                  <>
                    edited{' '}
                    {event.entities.map((entity, i) => (
                      <span key={entity.id}>
                        {i > 0 ? ', ' : null}
                        <EntityLink id={entity.id} className={textLinkClass}>
                          {entity.title}
                        </EntityLink>
                      </span>
                    ))}
                    {event.structure
                      ? ', and created, moved or deleted blocks'
                      : null}
                  </>
                ) : (
                  'created, moved or deleted blocks'
                )}{' '}
                <ShowEvent event={event} />
              </li>
            ))}
          </ul>
          {shown < log.events.length ? (
            <p className="mt-3 flex items-center gap-3">
              <span className="text-ink-secondary">
                {shown} of {log.events.length}
              </span>
              <Button onClick={() => setShown((n) => n + ROWS)}>
                Show more
              </Button>
            </p>
          ) : null}
        </>
      )}
    </section>
  );
}

/**
 * What a commit changed, read by the shell from the blobs kept for it, which
 * are there after compaction has dropped the changes themselves.
 */
function ShowCommit({ commit }: Readonly<{ commit: AuditCommit }>) {
  const graph = useGraph();
  return graph.can('commit-contents') && commit.hasContent ? (
    <ShowChanges
      load={async () => {
        const { from, contents } = await graph.commitChanges(commit.key);
        const note = from
          ? 'Since the commit before it.'
          : 'It has no commit before it, so everything it holds is new.';
        return { contents, note };
      }}
    />
  ) : null;
}

/** Commits are records in the document, so they are listed even where compaction has dropped the changes. */
function Commits({ log }: Readonly<{ log: AuditLog }>) {
  const [shown, setShown] = useState(ROWS);
  const names = new Map(log.nodes.map((n) => [n.node, nodeName(n)]));
  return (
    <section aria-labelledby="commits" className="mb-8">
      <h2 id="commits" className={sectionTitle}>
        Commits kept
      </h2>
      <p className="mb-2 text-ink-secondary">
        {log.commits.length < log.commitsTotal
          ? `The newest ${log.commits.length} of ${log.commitsTotal} commits.`
          : `${log.commitsTotal} ${log.commitsTotal === 1 ? 'commit' : 'commits'}.`}{' '}
        These records outlast the changes they were cut from, so they show what
        compaction has dropped. Those marked “changes dropped” can only be read
        from their written content, where there is any.
      </p>
      {log.commits.length === 0 ? (
        <p>None.</p>
      ) : (
        <>
          <ul>
            {log.commits.slice(0, shown).map((commit) => (
              <li
                key={commit.key}
                className="border-b border-border py-1 coarse:py-3"
              >
                <span className="text-ink-secondary">{time(commit.at)}</span>{' '}
                {commit.deviceName ??
                  (commit.device ? shortId(commit.device) : null) ??
                  names.get(commit.node) ??
                  commit.node}{' '}
                {commit.entity ? (
                  <EntityLink id={commit.entity.id} className={textLinkClass}>
                    {commit.entity.title}
                  </EntityLink>
                ) : (
                  'several entities'
                )}
                {commit.beginsSession ? ', began a session' : null}
                {commit.dropped ? ', changes dropped' : null}
                {commit.hasContent ? ', content written' : null}{' '}
                <ShowCommit commit={commit} />
              </li>
            ))}
          </ul>
          {shown < log.commits.length ? (
            <p className="mt-3 flex items-center gap-3">
              <span className="text-ink-secondary">
                {shown} of {log.commits.length}
              </span>
              <Button onClick={() => setShown((n) => n + ROWS)}>
                Show more
              </Button>
            </p>
          ) : null}
        </>
      )}
    </section>
  );
}

function Log() {
  const graph = useGraph();
  return graph.can('audit-log') ? (
    <Report />
  ) : (
    <p>The history of a graph is only shown in the app.</p>
  );
}

function Report() {
  const log = useDeferredRead((g) => g.audit(), []);
  if (!log) {
    return <Skeleton className="h-4 w-1/2" />;
  }
  return (
    <>
      <Retention log={log} />
      <Nodes log={log} />
      <Entities log={log} />
      <Commits log={log} />
      <Recent log={log} />
    </>
  );
}

/** The retained history, by node and by entity, and what compaction has dropped. Read-only. */
export function AuditLogPage() {
  return (
    <Page width="table">
      <h1 className={pageTitle}>Audit log</h1>
      <Region
        pending={<Skeleton className="h-4 w-1/2" />}
        failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
      >
        <Log />
      </Region>
    </Page>
  );
}
