'use client';

import { useEffect, useState } from 'react';

import { formatSize } from './blob-file';
import { Region, Skeleton } from './boundary';
import { EntityLink } from './entity-link';
import { ErrorLine, linkClass, Page, pageTitle } from './ui';
import { When } from './when';

import type { Device, FileItem } from '@/lib/model';

import { useDeferredRead, useGraph, useSyncDetails } from '@/lib/use-graph';

/** How often to look again while files are missing: the page isn't told when
 * one arrives. */
const LOOK_AGAIN_MS = 5000;

/**
 * Which of `files` aren't on this device, looked for again while any aren't.
 * Undefined until it is known.
 */
function useMissing(files: readonly FileItem[]) {
  const graph = useGraph();
  const [found, setFound] = useState<{
    lacking?: ReadonlySet<string>;
    problem?: string;
  }>({});
  useEffect(() => {
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const hashes = [...new Set(files.map((file) => file.blob.hash))];
    const look = async () => {
      let again: boolean;
      try {
        const lacking = new Set(await graph.lackingFiles(hashes));
        again = lacking.size > 0;
        if (!cancelled) {
          setFound({ lacking });
        }
      } catch (error) {
        again = true;
        if (!cancelled) {
          setFound({
            problem: error instanceof Error ? error.message : String(error),
          });
        }
      }
      if (again && !cancelled) {
        timer = setTimeout(() => void look(), LOOK_AGAIN_MS);
      }
    };
    void look();
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [graph, files]);
  return found;
}

/** Where a file came from, and whether that device can be asked for it now. */
function From({ device }: Readonly<{ device: Device | null }>) {
  const details = useSyncDetails();
  if (device === null) {
    return <>Added on a device that isn’t listed any more</>;
  }
  const name = device.name ?? 'an unnamed device';
  if (details?.connected.some((c) => c.device === device.id)) {
    return <>Added on {name}, which is connected</>;
  }
  return (
    <>
      Added on {name}, which last saved{' '}
      <When seconds={Date.parse(device.seen) / 1000} />
    </>
  );
}

function List() {
  const files = useDeferredRead((g) => g.files(), []);
  return files ? <Listed files={files} /> : <Skeleton className="h-4 w-1/2" />;
}

function Listed({ files }: Readonly<{ files: FileItem[] }>) {
  const { lacking, problem } = useMissing(files);
  if (problem !== undefined) {
    return <ErrorLine>Can’t tell which files are here. {problem}</ErrorLine>;
  }
  if (lacking === undefined) {
    return <Skeleton className="h-4 w-1/2" />;
  }
  const missing = files.filter((file) => lacking.has(file.blob.hash));
  if (missing.length === 0) {
    return <p role="status">Every file in the graph is on this device.</p>;
  }
  return (
    <>
      <p className="mb-3">
        These arrive by themselves when a device that has them is reachable. The
        likeliest is the one each was added on.
      </p>
      <ul>
        {missing.map(({ block, entity, blob, device }) => (
          <li key={block} className="border-b border-border py-2">
            <div className="break-words">
              {blob.name ?? blob.hash.slice(0, 12)}{' '}
              <span className="text-ink-muted">({formatSize(blob.size)})</span>{' '}
              in{' '}
              <EntityLink id={entity.id} className={linkClass}>
                {entity.title}
              </EntityLink>
            </div>
            <div className="text-ink-secondary">
              <From device={device} />
            </div>
          </li>
        ))}
      </ul>
    </>
  );
}

/** The files in the graph whose bytes aren't on this device yet. */
export function MissingFiles() {
  const graph = useGraph();
  return (
    <Page width="text">
      <h1 className={pageTitle}>Missing files</h1>
      <Region
        pending={<Skeleton className="h-4 w-1/2" />}
        failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
      >
        {graph.can('files') ? (
          <List />
        ) : (
          <p>This build can’t keep files, so none are on this device.</p>
        )}
      </Region>
    </Page>
  );
}
