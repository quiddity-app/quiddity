import { useEffect, useRef } from 'react';

import { onBack } from '@/lib/back';

/**
 * Has Android's back gesture call `close` while `open`, ahead of whatever was
 * already open. Anything that stands over the page needs this as well as
 * Escape, or back would move the page underneath it.
 */
export function useBack(open: boolean, close: () => void) {
  const latest = useRef(close);
  latest.current = close;
  useEffect(
    () =>
      open
        ? onBack(() => {
            latest.current();
          })
        : undefined,
    [open],
  );
}
