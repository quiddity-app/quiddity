'use client';

import { useState, type ClipboardEvent, type DragEvent } from 'react';

import type { EntityId } from '@/lib/model';

import { bootGraph } from '@/lib/graph';

/** How many files have their bytes being kept at once. */
const KEEP_AHEAD = 4;

/** The largest file that can be added. Its bytes are held whole, more than
 * once, on their way to the shell and each time they are shown, on whichever
 * device shows them. */
const LARGEST_MB = 100;
const LARGEST = LARGEST_MB * 1024 * 1024;

/** Refuses a file that is too big before any of it is read. */
function checkSize(file: File) {
  if (file.size > LARGEST) {
    throw new Error(`it is larger than ${LARGEST_MB} MB`);
  }
}

const hasFiles = (data: DataTransfer | null) =>
  data?.types.includes('Files') === true;

/**
 * Lets files be dropped or pasted onto a page: spread `handlers` on the
 * element that holds it. Each file becomes an entity of its own, linked at the
 * end of the page. `problem` is which of the last ones couldn't be added and
 * why, if any couldn't, for the page to show.
 *
 * The handlers are capture-phase and stop the event: a block's editor would
 * otherwise read a dropped file as text and put it in the block. Text, which
 * has no files, is left alone. They are on the element itself, not a wrapper,
 * because the outline is found as its direct child.
 *
 * The graph is fetched when a file arrives, not when this renders, so that
 * the page doesn't wait on it.
 */
export function useFileDrop(id: EntityId) {
  const [problem, setProblem] = useState<string>();

  async function add(files: File[]) {
    setProblem(undefined);
    const graph = await bootGraph();
    if (!graph.canKeepFiles()) {
      setProblem('This build can’t keep files.');
      return;
    }
    // The shell keeps the bytes of a few files at a time, while the blocks
    // are added in the order the files came, leaving out any that couldn't
    // be kept. Not all at once: a big drop would be in memory whole.
    const kept: Promise<string>[] = [];
    const keep = (upTo: number) => {
      while (kept.length <= Math.min(upTo, files.length - 1)) {
        const file = files[kept.length]!;
        const keeping = (async () => {
          checkSize(file);
          return await graph.keepFile(file);
        })();
        // Its failure is reported when its turn comes.
        keeping.catch(() => {});
        kept.push(keeping);
      }
    };
    const problems: string[] = [];
    for (const [i, file] of files.entries()) {
      keep(i + KEEP_AHEAD - 1);
      try {
        graph.attachFile(id, file, await kept[i]!);
      } catch (error) {
        problems.push(
          `Couldn’t add ${file.name || 'the file'}: ${(error as Error).message}`,
        );
      }
    }
    if (problems.length > 0) {
      setProblem(problems.join('. '));
    }
  }

  const handlers = {
    onDragOver(e: DragEvent) {
      // Without this the browser would open the file in place of the page.
      if (hasFiles(e.dataTransfer)) {
        e.preventDefault();
      }
    },
    onDropCapture(e: DragEvent) {
      if (!hasFiles(e.dataTransfer)) {
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      void add([...e.dataTransfer.files]);
    },
    onPasteCapture(e: ClipboardEvent) {
      const files = [...e.clipboardData.files];
      if (files.length === 0) {
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      void add(files);
    },
  };
  return { handlers, problem };
}
