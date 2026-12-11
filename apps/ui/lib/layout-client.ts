import { Layout, type Command, type Frame } from './layout';

/** A layout the page can talk to, in a worker if the browser has them. */
export interface LayoutHandle {
  /** Where the layout runs now: it starts in a worker where it can. */
  where(): 'worker' | 'page';
  send(command: Command): void;
  /** Ends the layout, and the worker with it. */
  close(): void;
}

/**
 * Starts a layout that reports to `onFrame`. The layout runs in a worker, so
 * that its ticks (about 30 ms each with 3,000 pages, three hundred of them,
 * every one of which was a frame the page couldn't draw) don't take the
 * page's frames; where there is no worker, or its script won't load (a
 * content security policy that forbids it, say), it runs on the page's own
 * thread, as it used to, picking up from the last problem it was given.
 */
export function startLayout(
  onFrame: (frame: Frame) => void,
  onFallBack: () => void = () => {},
): LayoutHandle {
  let last: Command | undefined;
  // The weights it was last told, which a layout that starts late must have.
  let tuned: Command | undefined;
  // Whether it was told after the problem it is laying out, which the page
  // must then move afresh: a cold problem would otherwise leave it still.
  let retuned = false;
  // A drag in progress, which a layout that starts late must be told of: its
  // `stir` and `grab` went to a worker that is gone.
  let stirred = false;
  let grabbed: Command | undefined;
  let inline: Layout | undefined;
  let worker: Worker | undefined;
  // An error already queued on the page can still arrive after `close`.
  let closed = false;

  const fallBack = (why: unknown) => {
    if (closed) {
      return;
    }
    console.info('The graph lays itself out on the page: no worker', why);
    worker?.terminate();
    worker = undefined;
    inline = new Layout(onFrame);
    if (tuned) {
      inline.run(tuned);
    }
    if (last) {
      inline.run(last);
      if (retuned && tuned) {
        inline.run(tuned);
      }
    }
    if (stirred) {
      inline.run({ kind: 'stir' });
    }
    if (grabbed) {
      inline.run(grabbed);
    }
    onFallBack();
  };

  if (typeof Worker === 'undefined') {
    inline = new Layout(onFrame);
  } else {
    try {
      worker = new Worker(new URL('layout.worker.ts', import.meta.url), {
        type: 'module',
      });
      worker.onmessage = (event: MessageEvent<Frame>) => {
        onFrame(event.data);
      };
      worker.onerror = fallBack;
    } catch (error) {
      fallBack(error);
    }
  }

  return {
    where: () => (inline ? 'page' : 'worker'),
    send: (command) => {
      switch (command.kind) {
        case 'set': {
          last = command;
          retuned = false;
          // Its indices are for the problem before, so the page asks again if
          // a drag goes on.
          grabbed = undefined;
          break;
        }
        case 'tune': {
          tuned = command;
          retuned = last !== undefined;
          break;
        }
        case 'stir': {
          stirred = true;
          break;
        }
        case 'cool': {
          stirred = false;
          break;
        }
        case 'grab': {
          grabbed = command;
          break;
        }
        case 'drop': {
          grabbed = undefined;
          break;
        }
        case 'stop': {
          break;
        }
      }
      if (inline) {
        inline.run(command);
      } else {
        worker?.postMessage(command);
      }
    },
    close: () => {
      closed = true;
      inline?.stop();
      worker?.terminate();
    },
  };
}
