import { useLayoutEffect, useRef } from 'react';

import { onBack } from '@/lib/back';

/**
 * Has Android's back gesture call `close` while `open`, ahead of whatever was
 * already open. Anything that stands over the page needs this as well as
 * Escape, or back would move the page underneath it.
 *
 * It is listening by the time that thing is drawn: an ordinary effect runs a
 * moment later, and back pressed before then would move the page after all.
 */
export function useBack(open: boolean, close: () => void) {
  const latest = useRef(close);
  latest.current = close;
  useLayoutEffect(
    () =>
      open
        ? onBack(() => {
            latest.current();
          })
        : undefined,
    [open],
  );
}
