'use client';

import { useState, useSyncExternalStore } from 'react';

import { Button, ErrorLine } from './ui';

import { inApp } from '@/lib/in-app';
import { tauriInvoke } from '@/lib/mcp-server';
import { rounds, timeRoundTrips } from '@/lib/round-trip';

const never = () => () => {};

/**
 * Times calls to the app's shell, on whatever device this is. Drawn only in the
 * app: nothing else has a shell to call.
 */
export function RoundTrip() {
  const app = useSyncExternalStore(never, inApp, () => false);
  const [timing, setTiming] = useState(false);
  const [result, setResult] = useState<string>();
  const [failure, setFailure] = useState<string>();
  if (!app) {
    return null;
  }
  const time = async () => {
    setTiming(true);
    setResult(undefined);
    setFailure(undefined);
    try {
      setResult(await timeRoundTrips(tauriInvoke));
    } catch (error) {
      setFailure(String(error));
    }
    setTiming(false);
  };
  return (
    <li className="border-b border-border py-2">
      <Button disabled={timing} onClick={() => void time()}>
        Time the round trip
      </Button>
      <p className="mt-1 text-sm text-ink-secondary">
        Calls the app’s shell {rounds} times for each of two sizes of answer,
        and says what it took.
      </p>
      {failure ? <ErrorLine>{failure}</ErrorLine> : null}
      <p role="status" className="mt-1 whitespace-pre-line">
        {timing ? 'Timing…' : result}
      </p>
    </li>
  );
}
