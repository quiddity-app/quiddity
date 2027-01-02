'use client';

import {
  useEffect,
  useId,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';

import Link from 'next/link';

import { Rejoin } from './rejoin';
import { Button, linkClass } from './ui';
import { useBack } from './use-back';

import type {
  Device,
  RefusalReason,
  SyncDetails,
  SyncState,
} from '@/lib/model';

import { shortId, writtenId } from '@/lib/device-id';
import { useGraph, useRead } from '@/lib/use-graph';

/**
 * What each state is called, the colour of its dot, and what it means (for
 * the Stats and debug page, which spells it out).
 */
export const states: Record<
  SyncState,
  { label: string; dot: string; about: string }
> = {
  alone: {
    label: 'No other devices to sync with',
    dot: 'bg-sync-alone',
    about: 'No other device is listed in the graph, and none is connected.',
  },
  connecting: {
    label: 'Connecting to other devices',
    dot: 'bg-sync-connecting',
    about:
      'Other devices are listed in the graph, and none is connected yet. Nothing has failed so far.',
  },
  offline: {
    label: 'Not connected to any other device',
    dot: 'bg-sync-offline',
    about:
      'Other devices are listed in the graph, none is connected, and an attempt to connect has failed.',
  },
  refused: {
    label: "Can't sync with another device",
    dot: 'bg-danger',
    about:
      'Other devices are listed, none is connected, and one has refused to sync in a way that waiting will not mend.',
  },
  behind: {
    label: 'Connected, but out of date',
    dot: 'bg-sync-behind',
    about:
      'Connected, but a device is known to have something this one lacks, or typing is being held back until someone can see it.',
  },
  synced: {
    label: 'Connected and up to date',
    dot: 'bg-sync-synced',
    about: 'Connected, and nothing is outstanding either way.',
  },
  present: {
    label: 'Another device is here',
    dot: 'bg-sync-present',
    about: 'Up to date, and another device has a block open.',
  },
};

/** [states] for these details: a refusal that is only a matter of not having
 * been let in yet says so. */
export function describe({
  state,
  refused,
}: Pick<SyncDetails, 'state' | 'refused'>) {
  if (
    state === 'refused' &&
    refused.length > 0 &&
    refused.every(({ reason }) => reason === 'not-listed')
  ) {
    return {
      label: 'Waiting to be let in',
      dot: states.connecting.dot,
      about:
        'No device is connected, and one that this device has tried does not have its ID yet. It asks again now and then.',
    };
  }
  return states[state];
}

/** What each refusal means for the person, and what to do about it. */
export const refusals: Record<RefusalReason, string> = {
  'not-listed':
    "That device hasn't let this one in yet. On it, add this device's ID on the Devices page. This device asks again now and then, and at once when you open the Devices page here.",
  behind:
    "This device is behind the history the others have kept, usually because it was away while they tidied up, or was restored from an older copy. It can't catch up as it is, and has to start again from another device's graph.",
  'peer-behind':
    "That device is behind this one's history, and needs to start again from a snapshot. Nothing is wrong here.",
  'other-graph':
    "That device holds a different graph, and Quiddity won't merge two. Check you paired the right device.",
  twin: "That device carries changes under this device's own ID, which means the graph was copied and both copies have gone on separately. A fresh ID wouldn't repair what has already diverged. Keep anything you want from this copy, then start again from a clean snapshot.",
  removed:
    'This device was removed from the graph, so that one no longer lets it in. What is on this device is still here, but nothing more is shared either way. To share the graph again, add this device’s ID on that one.',
};

/** An ID short enough to read; the whole of it is the tooltip. */
function ShortId({ id }: Readonly<{ id: string }>) {
  return (
    <code title={writtenId(id)} className="font-mono text-sm">
      {shortId(id)}
    </code>
  );
}

/**
 * A device as a person knows it: the name it was given, if any, with its
 * shortened ID beside it. An unnamed device is its ID alone.
 */
export function DeviceLabel({
  id,
  devices,
}: Readonly<{ id: string; devices: readonly Device[] }>) {
  const name = devices.find((d) => d.id === id)?.name ?? null;
  if (name === null) {
    return <ShortId id={id} />;
  }
  return (
    <>
      <span className="font-medium">{name}</span>{' '}
      <span className="text-ink-secondary">
        <ShortId id={id} />
      </span>
    </>
  );
}

/**
 * What the state rests on: who is connected, how many devices the graph
 * lists, and whether typing is being held back. Shared by the pop-up and the
 * Stats and debug page.
 */
export function SyncFacts({
  details,
  onRejoin,
}: Readonly<{
  details: SyncDetails;
  /** Asks to start again from a device that this one is behind. Without it
   * there is no button to. */
  onRejoin?: (device: string) => void;
}>) {
  const { connected, listed, held, watching, saveProblem, refused } = details;
  const devices = useRead((g) => g.devices());
  // The devices the graph lists that this one isn't talking to: who it
  // expected to reach, which matters once a connection can fall back to
  // another device.
  const missing = devices.filter(
    (d) => d.id !== details.device && connected.every((c) => c.device !== d.id),
  );
  return (
    <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1">
      <dt>Connected</dt>
      <dd className="tabular-nums">
        {connected.length === 0 ? (
          'None'
        ) : (
          <ul>
            {connected.map(({ device, ahead }) => (
              <li key={device}>
                <DeviceLabel id={device} devices={devices} />
                {ahead ? (
                  <span className="text-ink-secondary">
                    {' '}
                    has more than this
                  </span>
                ) : null}
              </li>
            ))}
          </ul>
        )}
      </dd>
      <dt title="Other devices the graph lists, connected or not.">Listed</dt>
      <dd className="tabular-nums">{listed}</dd>
      {missing.length === 0 ? null : (
        <>
          <dt title="Listed devices that are not connected: the ones this device expects to reach.">
            Not connected
          </dt>
          <dd>
            <ul>
              {missing.map(({ id }) => (
                <li key={id}>
                  <DeviceLabel id={id} devices={devices} />
                </li>
              ))}
            </ul>
          </dd>
        </>
      )}
      <dt title="Blocks typed in that no other device can see yet.">
        Typing held back
      </dt>
      <dd className="tabular-nums">{held}</dd>
      <dt title="Devices with a block open.">Here now</dt>
      <dd className="tabular-nums">{watching}</dd>
      {refused.length === 0 ? null : (
        <>
          <dt title="Devices that won't sync until someone acts.">Refused</dt>
          <dd>
            <ul>
              {refused.map(({ device, reason }) => (
                <li key={device}>
                  <DeviceLabel id={device} devices={devices} />
                  <span className="block text-ink-secondary">
                    {refusals[reason]}
                  </span>
                  {reason === 'behind' && onRejoin ? (
                    <Button
                      className="my-1"
                      onClick={() => {
                        onRejoin(device);
                      }}
                    >
                      Start again from this device…
                    </Button>
                  ) : null}
                </li>
              ))}
            </ul>
          </dd>
        </>
      )}
      {saveProblem === null ? null : (
        <>
          <dt title="Whether this device is keeping the graph on disk.">
            Saving
          </dt>
          <dd className="text-danger">Failed: {saveProblem}</dd>
        </>
      )}
    </dl>
  );
}

/**
 * How this device stands with the others: a cloud with a coloured dot, to the
 * left of search. Pressing it opens the details, with a way on to the Devices
 * page. Nothing is drawn where there is nothing to sync with (the published
 * site), which never says.
 */
export function SyncIndicator() {
  const graph = useGraph();
  const details = useSyncExternalStore(
    graph.subscribeToStatus,
    graph.getStatus,
    graph.getStatus,
  );
  const pushProblem = useSyncExternalStore(
    graph.subscribeToStatus,
    graph.getPushProblem,
    graph.getPushProblem,
  );
  const [open, setOpen] = useState(false);
  const [rejoining, setRejoining] = useState<string | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const id = useId();

  useBack(open, () => {
    setOpen(false);
    button.current?.focus();
  });
  useEffect(() => {
    if (!open) {
      return;
    }
    const onPointerDown = (e: PointerEvent) => {
      if (!(e.target instanceof Node)) {
        return;
      }
      if (
        !panel.current?.contains(e.target) &&
        !button.current?.contains(e.target)
      ) {
        setOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        setOpen(false);
        button.current?.focus();
      }
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKey);
    };
  }, [open]);

  if (details === undefined) {
    return null;
  }
  const { state } = details;
  // Whatever the connection says, nothing being kept comes first.
  const failing = details.saveProblem !== null;
  const unsent = pushProblem !== null;
  const { label, dot, about } = (() => {
    if (unsent) {
      return {
        label: "Changes aren't reaching this device's app",
        dot: 'bg-danger',
        about: `The page's edits could not be sent to the app, which is why nothing else shows it: ${pushProblem}. It keeps trying. Until one gets through, they are only in this window, and other devices won't have them.`,
      };
    }
    if (failing) {
      return {
        label: "Couldn't save changes on this device",
        dot: 'bg-danger',
        about:
          'The graph could not be written to disk, so changes may be lost if the app closes. Other devices may still receive them while it is open.',
      };
    }
    return describe(details);
  })();
  return (
    <div className="relative">
      <button
        ref={button}
        type="button"
        aria-label={`Sync: ${label}`}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? `${id}-details` : undefined}
        title={label}
        data-state={state}
        data-saving={failing ? 'failed' : 'ok'}
        data-sending={unsent ? 'failed' : 'ok'}
        onClick={() => {
          setOpen((o) => !o);
        }}
        className="relative flex h-8 w-8 coarse:h-11 coarse:w-11 items-center justify-center rounded text-ink-secondary hover:bg-surface-hover"
      >
        <svg
          aria-hidden="true"
          viewBox="0 0 24 24"
          className="h-5 w-5"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path d="M7 18a4 4 0 0 1-.6-7.96A5.5 5.5 0 0 1 17 8.5a4.75 4.75 0 0 1 0 9.5z" />
        </svg>
        <span
          aria-hidden="true"
          className={`absolute bottom-0.5 right-0.5 h-2.5 w-2.5 rounded-full ring-2 ring-dot-ring ${dot}`}
        />
      </button>
      {open && (
        <div
          ref={panel}
          id={`${id}-details`}
          role="dialog"
          aria-label="Sync details"
          className="absolute right-0 top-full z-(--z-overlay) mt-1 max-h-[calc(100dvh-4rem)] w-72 overflow-y-auto rounded-lg border border-border bg-surface p-3 text-sm shadow-overlay"
        >
          <p className="mb-1 flex items-center gap-2 font-medium">
            <span
              aria-hidden="true"
              className={`h-2.5 w-2.5 rounded-full ${dot}`}
            />
            {label}
          </p>
          <p className="mb-3 text-ink-secondary">{about}</p>
          <SyncFacts
            details={details}
            onRejoin={
              graph.can('rejoin')
                ? (device) => {
                    setOpen(false);
                    setRejoining(device);
                  }
                : undefined
            }
          />
          <p className="mt-3">
            <Link
              href="/devices/"
              className={linkClass}
              onClick={() => {
                setOpen(false);
              }}
            >
              Devices
            </Link>
          </p>
        </div>
      )}
      {rejoining !== null && (
        <Rejoin
          device={rejoining}
          onClose={() => {
            setRejoining(null);
            button.current?.focus();
          }}
        />
      )}
    </div>
  );
}
