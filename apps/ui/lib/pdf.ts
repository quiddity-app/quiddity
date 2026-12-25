// The viewer's script takes what it needs from `globalThis.pdfjsLib`, which the
// first of these sets, so they stay in this order. The legacy build is the one
// for webviews older than the newest browsers. This file is loaded only when a
// PDF is opened: import it with `import()` or from something that is.
import {
  AnnotationEditorType,
  AnnotationMode,
  getDocument,
  GlobalWorkerOptions,
} from 'pdfjs-dist/legacy/build/pdf.mjs';
import {
  EventBus,
  PDFLinkService,
  PDFViewer,
} from 'pdfjs-dist/legacy/web/pdf_viewer.mjs';

import { isExternal, openExternal } from './open-external';

const FIT_WIDTH = 'page-width';

/** What a PDF on show tells the page. */
export interface PdfEvents {
  /** It has been read, and has this many pages. */
  onOpen(pages: number): void;
  /** The page being looked at, from 1. */
  onPage(page: number): void;
  /** How large it is drawn, where 1 is its own size. */
  onScale(scale: number): void;
  /** It can't be shown, with why, for the user to read. */
  onFail(reason: string): void;
}

/** A PDF on show. */
export interface PdfHandle {
  goTo(page: number): void;
  zoomIn(): void;
  zoomOut(): void;
  /** Makes a page as wide as the space, and keeps it so if the space changes. */
  fitWidth(): void;
  /** Lets go of the PDF and everything drawn. */
  close(): void;
}

/** Why a PDF didn't open, in words. */
export function pdfFailure(error: unknown): string {
  const name = error instanceof Error ? error.name : '';
  switch (name) {
    case 'PasswordException': {
      return 'It is protected by a password, which can’t be entered here. Download it to open it elsewhere.';
    }
    case 'InvalidPDFException': {
      return 'It isn’t a PDF, or it is damaged.';
    }
    default: {
      return error instanceof Error ? error.message : String(error);
    }
  }
}

/**
 * Draws a PDF in `container`, which scrolls, is absolutely positioned and has
 * one empty `div` in it for the pages.
 *
 * The file may be from anyone. pdf.js reads it in a worker and draws it on a
 * canvas; nothing in it is run as script (its own JavaScript needs a sandbox
 * that isn't shipped), and its forms can't be filled in.
 */
export function showPdf(
  container: HTMLDivElement,
  file: Blob,
  { onOpen, onPage, onScale, onFail }: PdfEvents,
): PdfHandle {
  GlobalWorkerOptions.workerSrc = new URL(
    'pdfjs-dist/legacy/build/pdf.worker.min.mjs',
    import.meta.url,
  ).href;
  const assets = `${process.env.NEXT_PUBLIC_QUIDDITY_BASE_PATH ?? ''}/pdfjs`;

  const closing = new AbortController();
  const eventBus = new EventBus();
  const linkService = new PDFLinkService({ eventBus });
  // `abortSignal`, which takes its listeners off, is missing from its types.
  const options = {
    container,
    eventBus,
    linkService,
    abortSignal: closing.signal,
    // What is written on it is drawn, but there is nothing to fill in or edit.
    annotationMode: AnnotationMode.ENABLE,
    annotationEditorMode: AnnotationEditorType.DISABLE,
    removePageBorders: true,
    // The browser's own, in the app's colour (`pdf-viewer.css`).
    enableSelectionRendering: false,
  };
  const viewer = new PDFViewer(options);
  linkService.setViewer(viewer);

  // A link's address is the PDF's word, so it goes the way a block's links do.
  // Enter on a link is a click too. pdf.js deals with links to its own pages.
  container.addEventListener(
    'click',
    (e) => {
      const href =
        e.target instanceof Element
          ? (e.target.closest('a')?.getAttribute('href') ?? undefined)
          : undefined;
      if (isExternal(href)) {
        e.preventDefault();
        void openExternal(href);
      }
    },
    { signal: closing.signal },
  );

  const fitWidth = () => {
    viewer.currentScaleValue = FIT_WIDTH;
  };
  eventBus.on('pagesinit', () => {
    fitWidth();
    onOpen(viewer.pagesCount);
  });
  eventBus.on('pagechanging', ({ pageNumber }: { pageNumber: number }) => {
    onPage(pageNumber);
  });
  eventBus.on('scalechanging', ({ scale }: { scale: number }) => {
    onScale(scale);
  });

  const resized = new ResizeObserver(() => {
    if (viewer.currentScaleValue === FIT_WIDTH) {
      fitWidth();
    }
    viewer.update();
  });
  resized.observe(container);

  let task: ReturnType<typeof getDocument> | undefined;
  const open = async () => {
    try {
      const data = new Uint8Array(await file.arrayBuffer());
      if (closing.signal.aborted) {
        return;
      }
      task = getDocument({
        data,
        cMapUrl: `${assets}/cmaps/`,
        standardFontDataUrl: `${assets}/standard_fonts/`,
        wasmUrl: `${assets}/wasm/`,
        enableXfa: false,
      });
      const pdf = await task.promise;
      if (closing.signal.aborted) {
        return;
      }
      viewer.setDocument(pdf);
      linkService.setDocument(pdf);
    } catch (error) {
      if (!closing.signal.aborted) {
        onFail(pdfFailure(error));
      }
    }
  };
  void open();

  return {
    goTo: (page) => {
      viewer.currentPageNumber = page;
    },
    zoomIn: () => {
      viewer.increaseScale();
    },
    zoomOut: () => {
      viewer.decreaseScale();
    },
    fitWidth,
    close: () => {
      closing.abort();
      resized.disconnect();
      viewer.setDocument(null);
      linkService.setDocument(null);
      void task?.destroy();
    },
  };
}
