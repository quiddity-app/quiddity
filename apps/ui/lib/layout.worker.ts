import { Layout, type Command, type Frame } from './layout';

// The graph view's layout, run off the page's thread (`layout-client.ts` starts
// it). It is the whole of what this file does: `Layout` has no idea it is in a
// worker.
//
// The worker's global scope has no types here: `lib` is the DOM's, and the
// worker's would clash with it.
const scope = self as unknown as {
  onmessage: ((event: MessageEvent<Command>) => void) | null;
  postMessage(frame: Frame, transfer: Transferable[]): void;
};

const layout = new Layout((frame) => {
  // The positions are moved, not copied: nothing here wants them again.
  scope.postMessage(frame, [frame.position.buffer]);
});

scope.onmessage = (event) => {
  layout.run(event.data);
};
