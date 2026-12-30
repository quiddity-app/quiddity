'use client';

import { useState } from 'react';

import { Region, Skeleton } from './boundary';
import { EntityLink } from './entity-link';
import {
  Button,
  ErrorLine,
  linkClass,
  Page,
  pageTitle,
  sectionTitle,
} from './ui';

import type { Stats } from '@/lib/model';

import { useDeferredRead } from '@/lib/use-graph';

/** Virtual entities drawn at first, and added by "Show more". A graph can link to thousands of names. */
const ROWS = 100;

/** Each number, in the order shown, with what it counts. */
const counts: { key: keyof Stats; label: string; about: string }[] = [
  {
    key: 'blocks',
    label: 'Blocks',
    about: 'Every block, the root of each entity included.',
  },
  {
    key: 'entities',
    label: 'Entities',
    about: 'Those that have been written, merged duplicates not counted.',
  },
  {
    key: 'journals',
    label: 'Journal pages',
    about: "How many of the entities are a day's journal.",
  },
  {
    key: 'mergedDuplicates',
    label: 'Merged duplicates',
    about:
      'Entities made twice, such as a journal on two devices, then merged. Kept, and hidden.',
  },
  { key: 'blobs', label: 'Files', about: 'Blocks that hold a file.' },
  {
    key: 'links',
    label: 'Links to entities',
    about: 'From any block, once for each link.',
  },
  {
    key: 'linksToNowhere',
    label: 'Links to nowhere',
    about: 'To a name nobody has made: the links to virtual entities.',
  },
  {
    key: 'ambiguous',
    label: 'Ambiguous blocks',
    about: 'Blocks with a link that matches more than one entity.',
  },
  {
    key: 'orphans',
    label: 'Orphans',
    about:
      'Entities nothing links to and that link to nothing, journal pages apart.',
  },
];

function Numbers({ stats }: Readonly<{ stats: Stats }>) {
  return (
    <section aria-labelledby="numbers" className="mb-8">
      <h2 id="numbers" className={sectionTitle}>
        The graph
      </h2>
      <dl className="grid grid-cols-[auto_1fr] gap-x-6 gap-y-1">
        {counts.map(({ key, label, about }) => (
          <div key={key} className="contents">
            <dt title={about}>{label}</dt>
            <dd className="tabular-nums">{stats[key] as number}</dd>
          </div>
        ))}
        <div className="contents">
          <dt title="Names that are linked to, or used as a property's key, that no entity has.">
            Virtual entities
          </dt>
          <dd className="tabular-nums">{stats.virtuals.length}</dd>
        </div>
      </dl>
    </section>
  );
}

function Virtuals({ stats }: Readonly<{ stats: Stats }>) {
  const [shown, setShown] = useState(ROWS);
  const th = 'px-3 py-1 coarse:py-3 font-medium';
  const numeric = 'px-3 py-1 coarse:py-3 text-right tabular-nums';
  return (
    <section aria-labelledby="virtuals" className="mb-8">
      <h2 id="virtuals" className={sectionTitle}>
        Virtual entities
      </h2>
      <p className="mb-2 text-ink-secondary">
        Names that are linked to, or used as a property’s key, and that no
        entity has. Nothing is stored for them: each exists while something
        refers to it.
      </p>
      {stats.virtuals.length === 0 ? (
        <p>None.</p>
      ) : (
        <>
          <table className="w-full border-collapse text-left">
            <thead>
              <tr className="border-b border-border">
                <th scope="col" className={th}>
                  Name
                </th>
                <th scope="col" className={th}>
                  ID
                </th>
                <th scope="col" className={`${th} text-right`}>
                  Incoming links
                </th>
                <th scope="col" className={`${th} text-right`}>
                  Linked from
                </th>
                <th scope="col" className={`${th} text-right`}>
                  Used as a key
                </th>
              </tr>
            </thead>
            <tbody>
              {stats.virtuals.slice(0, shown).map((v) => (
                <tr key={v.id} className="border-b border-border">
                  <th scope="row" className="px-3 py-1 coarse:py-3 font-normal">
                    <EntityLink id={v.id} className={linkClass}>
                      {v.title}
                    </EntityLink>
                  </th>
                  <td className="px-3 py-1 coarse:py-3">
                    <code className="break-all font-mono text-sm">{v.id}</code>
                  </td>
                  <td className={numeric}>{v.links}</td>
                  <td className={numeric}>{v.linkedFrom}</td>
                  <td className={numeric}>{v.keyUses}</td>
                </tr>
              ))}
            </tbody>
          </table>
          {shown < stats.virtuals.length ? (
            <p className="mt-3 flex items-center gap-3">
              <span className="text-ink-secondary">
                {shown} of {stats.virtuals.length}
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

/** What the graph holds, as numbers. */
export function GraphCounts() {
  return (
    <Page width="table">
      <h1 className={pageTitle}>Graph counts</h1>
      <Region
        pending={<Skeleton className="h-4 w-1/2" />}
        failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
      >
        <Counts />
      </Region>
    </Page>
  );
}

function Counts() {
  const stats = useDeferredRead((g) => g.stats(), []);
  return stats ? <Numbers stats={stats} /> : <Skeleton className="h-4 w-1/2" />;
}

/** The names that are linked to, or used as a key, and that no entity has. */
export function VirtualEntities() {
  return (
    <Page width="table">
      <h1 className={pageTitle}>Virtual entities</h1>
      <Region
        pending={<Skeleton className="h-4 w-1/2" />}
        failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
      >
        <Listed />
      </Region>
    </Page>
  );
}

function Listed() {
  const stats = useDeferredRead((g) => g.stats(), []);
  return stats ? (
    <Virtuals stats={stats} />
  ) : (
    <Skeleton className="h-4 w-1/2" />
  );
}
