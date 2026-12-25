'use client';

import { useEffect, useState } from 'react';

import dynamic from 'next/dynamic';

import { Region } from './boundary';
import { Button, ErrorLine, linkClass } from './ui';

import type { BlobInfo } from '@/lib/model';

import { isPdf, servedType } from '@/lib/file-type';
import { useGraph } from '@/lib/use-graph';

type Loaded = { key: string } & (
  { url: string; bytes: Blob } | { reason: string }
);

// pdf.js is as large as the rest of the UI, so it is fetched by the first PDF
// that is opened.
const PdfViewer = dynamic(() => import('./pdf-viewer'), {
  ssr: false,
  loading: () => <p role="status">Opening…</p>,
});

/**
 * A file's bytes, and an object URL for them, made once they are here and let go
 * when the page moves on. `attempt` asks again: the bytes may have arrived from
 * another device since. Undefined while it is being read.
 */
function useFileUrl(
  hash: string,
  mime: string,
  attempt: number,
): Loaded | undefined {
  const graph = useGraph();
  const key = `${hash}/${mime}/${attempt}`;
  const [loaded, setLoaded] = useState<Loaded>();
  useEffect(() => {
    let cancelled = false;
    let url: string | undefined;
    graph.readFile(hash).then(
      (bytes) => {
        if (cancelled) {
          return;
        }
        const file = new Blob([bytes as BlobPart], { type: servedType(mime) });
        url = URL.createObjectURL(file);
        setLoaded({ key, url, bytes: file });
      },
      (error: Error) => {
        if (!cancelled) {
          setLoaded({ key, reason: error.message });
        }
      },
    );
    return () => {
      cancelled = true;
      if (url) {
        URL.revokeObjectURL(url);
      }
    };
  }, [graph, hash, mime, key]);
  return loaded?.key === key ? loaded : undefined;
}

const units = ['bytes', 'KB', 'MB', 'GB', 'TB'];

/** A size for people: 1.5 MB, not 1572864. */
export function formatSize(bytes: number): string {
  let value = bytes;
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) {
    value /= 1000;
    unit++;
  }
  const shown =
    unit === 0 || value >= 100
      ? Math.round(value)
      : Math.round(value * 10) / 10;
  return `${shown} ${units[unit]}`;
}

/** A PDF's pages, drawn when asked for: a page may have many, and each is long. */
function Pdf({ bytes, name }: Readonly<{ bytes: Blob; name: string }>) {
  const [shown, setShown] = useState(false);
  return (
    <div className="space-y-2">
      <Button aria-expanded={shown} onClick={() => setShown(!shown)}>
        {shown ? 'Hide' : 'Show'} {name}
      </Button>
      {shown && (
        <Region
          pending={null}
          failed={(error) => (
            <ErrorLine>
              Can’t show {name}. {error.message}
            </ErrorLine>
          )}
        >
          <PdfViewer file={bytes} name={name} />
        </Region>
      )}
    </div>
  );
}

function File({ blob: asset }: Readonly<{ blob: BlobInfo }>) {
  const graph = useGraph();
  const [attempt, setAttempt] = useState(0);
  const file = useFileUrl(asset.hash, asset.mime, attempt);
  const name = asset.name ?? asset.hash.slice(0, 12);
  const details = `${formatSize(asset.size)}, ${asset.mime}`;

  if (!graph.can('files')) {
    return (
      <p role="status">
        This build can’t show files. {name} is {details}.
      </p>
    );
  }
  if (!file) {
    return <p role="status">Loading {name}…</p>;
  }
  if ('reason' in file) {
    return (
      <div role="status" className="space-y-2">
        <p>
          {name} ({details}) isn’t on this device yet. It arrives when a device
          that has it is reachable.
        </p>
        <Button
          onClick={() => {
            setAttempt((n) => n + 1);
          }}
        >
          Try again
        </Button>
      </div>
    );
  }
  return (
    <div className="space-y-2">
      {servedType(asset.mime).startsWith('image/') && (
        // A blob URL: next/image has nothing to optimise.
        // eslint-disable-next-line @next/next/no-img-element
        <img
          src={file.url}
          alt={name}
          className="max-h-[32rem] max-w-full rounded"
        />
      )}
      {isPdf(asset.mime) && <Pdf bytes={file.bytes} name={name} />}
      <p>
        <a href={file.url} download={name} className={linkClass}>
          Download {name}
        </a>{' '}
        <span className="text-ink-muted">({details})</span>
      </p>
    </div>
  );
}

/** A blob block's file, drawn from its bytes, where the block is. The caption
 * is drawn by the block, after it. */
export function BlobFile({ blob }: Readonly<{ blob: BlobInfo }>) {
  return (
    <section aria-label="File" className="mb-1">
      <File blob={blob} />
    </section>
  );
}
