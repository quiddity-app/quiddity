'use client';

import { useEffect, useRef, useState, type FormEvent } from 'react';

import { Button, ErrorLine, Input } from './ui';

import { showPdf, type PdfHandle } from '@/lib/pdf';

import './pdf-viewer.css';

/** Which page is being looked at, and a box to go to another. */
function PageNumber({
  page,
  pages,
  onGo,
}: Readonly<{ page: number; pages: number; onGo: (page: number) => void }>) {
  // What is being typed, until it is gone to.
  const [typed, setTyped] = useState<string>();
  const go = () => {
    const wanted = Number.parseInt(typed ?? '', 10);
    setTyped(undefined);
    if (wanted) {
      onGo(Math.min(Math.max(wanted, 1), pages));
    }
  };
  return (
    <form
      className="flex items-center gap-1"
      onSubmit={(e: FormEvent) => {
        e.preventDefault();
        go();
      }}
    >
      <Input
        aria-label="Page"
        inputMode="numeric"
        className="w-14 text-right"
        value={typed ?? page}
        onChange={(e) => setTyped(e.target.value)}
        onBlur={go}
      />
      <span>of {pages}</span>
    </form>
  );
}

/**
 * A PDF, drawn by pdf.js where its block is (`docs/PDFs.md`). It scrolls in a
 * box of its own, and clicks and selections in it aren't the outline's
 * (`data-own-selection`).
 */
export default function PdfViewer({
  file,
  name,
}: Readonly<{ file: Blob; name: string }>) {
  const container = useRef<HTMLDivElement>(null);
  const pdf = useRef<PdfHandle>(undefined);
  const [pages, setPages] = useState(0);
  const [page, setPage] = useState(1);
  const [scale, setScale] = useState(1);
  const [problem, setProblem] = useState<string>();

  useEffect(() => {
    setPages(0);
    setPage(1);
    setProblem(undefined);
    const shown = showPdf(container.current!, file, {
      onOpen: setPages,
      onPage: setPage,
      onScale: setScale,
      onFail: setProblem,
    });
    pdf.current = shown;
    return () => shown.close();
  }, [file]);

  const ready = pages > 0;
  return (
    <div data-own-selection>
      {problem !== undefined && (
        <ErrorLine>
          Can’t show {name}. {problem}
        </ErrorLine>
      )}
      {!ready && problem === undefined && <p role="status">Opening {name}…</p>}
      <div
        role="group"
        aria-label={`${name} controls`}
        className={`mb-1 flex flex-wrap items-center gap-2 text-sm ${ready ? '' : 'hidden'}`}
      >
        <Button
          compact
          disabled={page <= 1}
          onClick={() => pdf.current?.goTo(page - 1)}
        >
          Previous page
        </Button>
        <PageNumber
          page={page}
          pages={pages}
          onGo={(wanted) => pdf.current?.goTo(wanted)}
        />
        <Button
          compact
          disabled={page >= pages}
          onClick={() => pdf.current?.goTo(page + 1)}
        >
          Next page
        </Button>
        <Button compact onClick={() => pdf.current?.zoomOut()}>
          Zoom out
        </Button>
        <span>{Math.round(scale * 100)}%</span>
        <Button compact onClick={() => pdf.current?.zoomIn()}>
          Zoom in
        </Button>
        <Button compact onClick={() => pdf.current?.fitWidth()}>
          Fit width
        </Button>
      </div>
      {/* Laid out while it loads, since pdf.js measures it, but not in sight. */}
      <div
        className={`relative isolate h-[80dvh] overflow-hidden rounded border border-border bg-surface-pane ${ready ? '' : 'invisible'} ${problem === undefined ? '' : 'hidden'}`}
      >
        <div
          ref={container}
          role="region"
          aria-label={name}
          tabIndex={0}
          className="absolute inset-0 overflow-auto"
        >
          <div className="pdfViewer" />
        </div>
      </div>
    </div>
  );
}
