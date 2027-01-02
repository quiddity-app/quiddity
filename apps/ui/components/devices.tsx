'use client';

import { use, useEffect, useState } from 'react';

import { Region, Skeleton } from './boundary';
import { Button, ErrorLine, Input, Page, pageTitle, sectionTitle } from './ui';

import type { Graph } from '@/lib/graph';
import type { ContactsStatus, Device, LocalNetwork } from '@/lib/model';

import { writtenId } from '@/lib/device-id';
import { useGraph, useRead, useSyncDetails } from '@/lib/use-graph';

const when = new Intl.DateTimeFormat(undefined, {
  dateStyle: 'medium',
  timeStyle: 'short',
});

/** An ID, drawn to be read and copied: long, and no use cut short. */
function Id({ id }: Readonly<{ id: string }>) {
  return <code className="break-all font-mono text-sm">{writtenId(id)}</code>;
}

export function ThisDevice() {
  const graph = useGraph();
  const id = use(graph.deviceId());
  const [copied, setCopied] = useState(false);
  return (
    <section aria-labelledby="this-device" className="mb-8">
      <h2 id="this-device" className={sectionTitle}>
        This device
      </h2>
      <p className="mb-2">
        Another device needs this ID to let this one in. Add the other device’s
        ID below too, so each lets the other in.
      </p>
      <p className="mb-2 flex flex-wrap items-center gap-3">
        <Id id={id} />
        <Button
          onClick={() => {
            void navigator.clipboard
              .writeText(writtenId(id))
              .then(() => {
                setCopied(true);
              })
              .catch(() => {
                setCopied(false);
              });
          }}
        >
          {copied ? 'Copied' : 'Copy'}
        </Button>
      </p>
    </section>
  );
}

/** Which graph this is, to check against what a joining device is offered. */
function ThisGraph() {
  const id = useRead((g) => g.graphId());
  if (id === '') {
    return null;
  }
  return (
    <section aria-labelledby="this-graph" className="mb-8">
      <h2 id="this-graph" className={sectionTitle}>
        This graph
      </h2>
      <p className="mb-2">
        A device that joins shows this ID before it takes the graph, so that you
        can see it is getting this one.
      </p>
      <p>
        <code className="break-all font-mono text-sm">{id}</code>
      </p>
    </section>
  );
}

/**
 * Whether this device is connected to another, now. Says nothing where the
 * build has no connections to report.
 */
function Connection({ id }: Readonly<{ id: string }>) {
  const details = useSyncDetails();
  if (details === undefined) {
    return null;
  }
  const link = details.connected.find((c) => c.device === id);
  return (
    <span
      className="flex items-center gap-1.5 text-ink-secondary"
      data-connection={link === undefined ? 'no' : 'yes'}
    >
      <span
        aria-hidden="true"
        className={`h-2 w-2 rounded-full ${link === undefined ? 'bg-sync-offline' : 'bg-sync-synced'}`}
      />
      {linkText(link)}
    </span>
  );
}

/** How a device's connection to this one reads, in words. */
function linkText(link: { ahead: boolean } | undefined): string {
  if (link === undefined) {
    return 'not connected';
  }
  return link.ahead ? 'connected, has more than this' : 'connected';
}

function DeviceRow({
  device,
  isThis,
}: Readonly<{ device: Device; isThis: boolean }>) {
  const graph = useGraph();
  const [mode, setMode] = useState<'idle' | 'renaming' | 'removing'>('idle');
  const [name, setName] = useState(device.name ?? '');
  const date = new Date(device.seen);
  const label = device.name ?? 'Unnamed device';
  const controls = (() => {
    if (mode === 'renaming') {
      return (
        <form
          className="flex flex-wrap items-center gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            graph.nameDevice(device.id, name);
            setMode('idle');
          }}
        >
          <label className="flex flex-wrap items-center gap-3">
            <span>Name for {label}</span>
            <Input
              type="text"
              value={name}
              onChange={(event) => {
                setName(event.target.value);
              }}
              autoComplete="off"
              autoFocus
            />
          </label>
          <Button type="submit">Save name</Button>
          <Button
            onClick={() => {
              setMode('idle');
            }}
          >
            Cancel
          </Button>
        </form>
      );
    }
    if (mode === 'removing') {
      return (
        <div
          role="alertdialog"
          aria-label={`Remove ${label}`}
          className="flex flex-wrap items-center gap-3"
        >
          <span>
            Remove {label}? It will no longer be let in, unless its ID is added
            again. It keeps the copy it has, and other devices still let it in
            until they next sync, or for good if they run version 0.1.0.
          </span>
          <Button
            autoFocus
            onClick={() => {
              setMode('idle');
            }}
          >
            Cancel
          </Button>
          <Button
            onClick={() => {
              graph.removeDevice(device.id);
            }}
          >
            Remove
          </Button>
        </div>
      );
    }
    return (
      <div className="flex gap-3">
        <Button
          aria-label={`Rename ${label}`}
          onClick={() => {
            setName(device.name ?? '');
            setMode('renaming');
          }}
        >
          Rename
        </Button>
        {isThis ? null : (
          <Button
            aria-label={`Remove ${label}`}
            onClick={() => {
              setMode('removing');
            }}
          >
            Remove
          </Button>
        )}
      </div>
    );
  })();
  return (
    <li className="space-y-1">
      <div className="flex flex-wrap items-baseline gap-x-3">
        <span
          className={device.name === null ? 'text-ink-muted' : 'font-medium'}
        >
          {label}
        </span>
        {isThis ? (
          <span className="font-medium">this device</span>
        ) : (
          <Connection id={device.id} />
        )}
        <span className="text-ink-muted">
          last saved{' '}
          <time dateTime={date.toISOString()}>{when.format(date)}</time>
        </span>
      </div>
      <div>
        <Id id={device.id} />
      </div>
      {/* Iroh, which carries the connections, logs the ID in hex. */}
      <div className="text-sm text-ink-muted">
        In Iroh’s own logs:{' '}
        <code className="font-mono">{device.id.slice(0, 10)}</code>
      </div>
      {controls}
    </li>
  );
}

function Listed() {
  const devices = useRead((g) => g.devices());
  const graph = useGraph();
  const mine = graph.can('pairing') ? use(graph.deviceId()) : undefined;
  return (
    <section aria-labelledby="in-graph" className="mb-8">
      <h2 id="in-graph" className={sectionTitle}>
        Devices in this graph
      </h2>
      {devices.length === 0 ? (
        <p>
          None yet. A device is listed once it has saved the graph, or been let
          in.
        </p>
      ) : (
        <ul className="space-y-4">
          {devices.map((device) => (
            <DeviceRow
              key={device.id}
              device={device}
              isThis={device.id === mine}
            />
          ))}
        </ul>
      )}
    </section>
  );
}

type Outcome =
  { kind: 'added'; id: string } | { kind: 'failed'; message: string } | null;

/**
 * How the local network stands, asked again whenever the page is come back to,
 * as it can be allowed in the system's settings; and how to ask for it. A shell
 * that doesn't answer leaves it unknown, since pairing works without.
 */
function useLocalNetwork() {
  const graph = useGraph();
  const [state, setState] = useState<LocalNetwork | null>(null);
  useEffect(() => {
    const ask = () => {
      if (document.visibilityState !== 'hidden') {
        graph
          .localNetwork()
          .then(setState)
          .catch(() => {
            setState(null);
          });
      }
    };
    ask();
    document.addEventListener('visibilitychange', ask);
    return () => {
      document.removeEventListener('visibilitychange', ask);
    };
  }, [graph]);
  const allow = () => {
    graph
      .allowLocalNetwork()
      .then(setState)
      .catch(() => {
        setState(null);
      });
  };
  return { state, allow };
}

/** Says why the local network is wanted, before the system asks for it. */
function LocalNetworkAccess({
  state,
  allow,
}: Readonly<{ state: LocalNetwork | null; allow: () => void }>) {
  if (state === null || state === 'unneeded') {
    return null;
  }
  return (
    <section aria-labelledby="local-network" className="mb-8">
      <h2 id="local-network" className={sectionTitle}>
        Local network
      </h2>
      <p className="mb-2">
        With access to devices nearby, Quiddity finds your other devices on the
        same network and syncs with them directly. Without it they are still
        reached over the internet.
      </p>
      {state === 'refused' ? (
        <p className="mb-2">
          To allow it, open this phone’s settings for Quiddity and allow “Nearby
          devices” under Permissions.
        </p>
      ) : null}
      <p className="flex flex-wrap items-center gap-3">
        {state === 'askable' ? <Button onClick={allow}>Allow</Button> : null}
        <span role="status">
          {state === 'allowed' ? 'Allowed' : 'Not allowed'}
        </span>
      </p>
    </section>
  );
}

/** [added] is told once a device has been. */
function Add({ added }: Readonly<{ added?: () => void }>) {
  const graph = useGraph();
  const [id, setId] = useState('');
  const [busy, setBusy] = useState(false);
  const [outcome, setOutcome] = useState<Outcome>(null);
  return (
    <section aria-labelledby="add-device" className="mb-8">
      <h2 id="add-device" className={sectionTitle}>
        Add a device
      </h2>
      <p className="mb-2">
        On the other device, open this page and copy its ID. Paste it here. Then
        do the same there with this device’s ID.
      </p>
      <form
        className="flex flex-wrap items-center gap-3"
        onSubmit={(event) => {
          event.preventDefault();
          const device = id.trim();
          if (device === '') {
            return;
          }
          setBusy(true);
          graph
            .allowDevice(device)
            .then(() => {
              setOutcome({ kind: 'added', id: device });
              setId('');
              added?.();
            })
            .catch((error: Error) => {
              setOutcome({ kind: 'failed', message: error.message });
            })
            .finally(() => {
              setBusy(false);
            });
        }}
      >
        <label className="flex flex-1 flex-wrap items-center gap-3">
          <span>Device ID</span>
          <Input
            type="text"
            value={id}
            onChange={(event) => {
              setId(event.target.value);
            }}
            spellCheck={false}
            autoComplete="off"
            className="min-w-64 flex-1 font-mono text-sm"
          />
        </label>
        <Button type="submit" disabled={busy || id.trim() === ''}>
          Add device
        </Button>
      </form>
      <div aria-live="polite" className="mt-2">
        {outcome?.kind === 'added' ? (
          <p role="status">
            Added. It will connect when both devices are online and have each
            other’s ID.
          </p>
        ) : null}
        {outcome?.kind === 'failed' ? (
          <ErrorLine>{outcome.message}</ErrorLine>
        ) : null}
      </div>
    </section>
  );
}

/** How long after an answer the phone's contacts are asked after again. */
const contactsEvery = 5000;

/**
 * Turns the graph's contacts into the phone's, where the system has some.
 *
 * Where they stand is asked for again whenever the page is come back to, as
 * they can be turned off in the system's settings. A phone that doesn't answer
 * is this section's failure alone: the rest of the page is for pairing, which
 * doesn't need it.
 */
function PhoneContacts() {
  const graph = useGraph();
  const [status, setStatus] = useState<ContactsStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [unanswered, setUnanswered] = useState<string | null>(null);
  useEffect(() => {
    if (busy) {
      return;
    }
    // Only the answer to the last question counts, and none from before a change
    // was asked for.
    let latest = 0;
    // Asked again after each answer: a contact made on the phone can start
    // waiting without the graph changing.
    let next: ReturnType<typeof setTimeout> | undefined;
    const ask = () => {
      clearTimeout(next);
      if (document.visibilityState === 'hidden') {
        return;
      }
      const question = ++latest;
      graph
        .contactsStatus()
        .then((now) => {
          if (question === latest) {
            setStatus(now);
            setUnanswered(null);
          }
        })
        .catch((error: Error) => {
          if (question === latest) {
            setUnanswered(error.message);
          }
        })
        .finally(() => {
          if (question === latest) {
            next = setTimeout(ask, contactsEvery);
          }
        });
    };
    ask();
    document.addEventListener('visibilitychange', ask);
    return () => {
      latest += 1;
      clearTimeout(next);
      document.removeEventListener('visibilitychange', ask);
    };
  }, [graph, busy]);
  if (!status) {
    return unanswered === null ? null : (
      <section aria-labelledby="phone-contacts" className="mb-8">
        <h2 id="phone-contacts" className={sectionTitle}>
          Contacts
        </h2>
        <ErrorLine>{unanswered}</ErrorLine>
      </section>
    );
  }
  const { enabled, graph: owner, current, permission } = status;
  const elsewhere = enabled && owner !== current;
  const whose = elsewhere ? `On, for the graph ${owner}` : 'On';
  // They were on, and the user has since stopped Quiddity using them.
  const stopped = !enabled && owner !== null && permission !== 'granted';
  const off = stopped ? 'Stopped' : 'Off';
  const change = (changed: Promise<ContactsStatus>) => {
    setBusy(true);
    setFailure(null);
    changed
      .then(setStatus)
      .catch((error: Error) => setFailure(error.message))
      .finally(() => setBusy(false));
  };
  const set = (on: string | null) => change(graph.setContacts(on));
  return (
    <section aria-labelledby="phone-contacts" className="mb-8">
      <h2 id="phone-contacts" className={sectionTitle}>
        Contacts
      </h2>
      <p className="mb-2">
        Show the entities that have a phone number, an email address or another
        contact field in this phone’s contacts, under an account called
        Quiddity, and take edits made there back into the graph. Which
        properties are which fields is set by{' '}
        <code className="font-mono text-sm">##contact</code>. A phone has one
        graph’s contacts, and they are kept in step while Quiddity is open,
        whichever graph it is showing. Turning them off, or using another
        graph’s, removes them from the phone. Their graph takes in what was
        edited there first. Turning them off also loses whatever is only on the
        phone, such as a photo or a value no property holds.
      </p>
      <p className="mb-2 flex flex-wrap items-center gap-3">
        {enabled && !elsewhere ? null : (
          <Button disabled={busy} onClick={() => set(current)}>
            {elsewhere ? 'Use this graph' : 'Turn on'}
          </Button>
        )}
        {enabled ? (
          <Button disabled={busy} onClick={() => set(null)}>
            Turn off
          </Button>
        ) : null}
        <span role="status">{enabled ? whose : off}</span>
      </p>
      {status.enabled ? (
        <Arrivals
          status={status}
          busy={busy}
          settle={(how) => change(graph.settleContacts(owner!, how))}
        />
      ) : null}
      {stopped ? (
        <p className="mb-2">
          Quiddity is no longer allowed to use this phone’s contacts. Those it
          put there stay until you turn this on again, or remove the Quiddity
          account in the phone’s settings.
        </p>
      ) : null}
      {(failure ?? unanswered) === null ? null : (
        <ErrorLine>{failure ?? unanswered}</ErrorLine>
      )}
    </section>
  );
}

/** What has become of contacts made on the phone, and those still to be
 * settled. */
function Arrivals({
  status: { waiting, recent, review },
  busy,
  settle,
}: {
  status: ContactsStatus;
  busy: boolean;
  settle: (how: Parameters<Graph['settleContacts']>[1]) => void;
}) {
  const choose = (row: string, page: string | null) => settle({ row, page });
  const clear = waiting.flatMap(
    ({ row, suggested }): [string, string | null][] =>
      suggested === null
        ? []
        : [[row, suggested === 'new-page' ? null : suggested.join]],
  );
  const kept = recent.kept.map(({ name, value }) => `${name}: ${value}`);
  return (
    <>
      <label className="mb-2 flex items-center gap-2 coarse:min-h-11">
        <input
          type="checkbox"
          checked={review}
          disabled={busy}
          onChange={(e) => settle({ review: e.target.checked })}
        />
        Ask me before adding contacts made on this phone
      </label>
      {waiting.length === 0 ? null : (
        <>
          <h3 id="waiting-contacts" className="mb-1 font-semibold">
            Waiting for you
          </h3>
          <p className="mb-2">Nothing changes until you say.</p>
          {clear.length === 0 ? null : (
            <p className="mb-2">
              <Button disabled={busy} onClick={() => settle({ accept: clear })}>
                Add all that are clear: {clear.length}
              </Button>
            </p>
          )}
          <ul aria-labelledby="waiting-contacts" className="mb-4">
            {waiting.map(({ row, name, values, pages, suggested }) => (
              <li key={row} aria-label={name} className="mb-3">
                <p className="mb-1">
                  {name}
                  {values.length === 0 ? '' : ` (${values.join(', ')})`}
                  {suggested === null ? ': which is it?' : ''}
                  {suggested === 'new-page' ? ': a new page' : ''}
                  {suggested === null || suggested === 'new-page'
                    ? ''
                    : `: joins ${pages.find((p) => p.id === suggested.join)?.name ?? 'a page'}`}
                </p>
                <p className="flex flex-wrap gap-2">
                  {pages.map((page, i) => (
                    <Button
                      key={page.id}
                      disabled={busy}
                      onClick={() => choose(row, page.id)}
                    >
                      Add to {page.name}
                      {pages.length > 1 ? ` (${i + 1})` : ''}
                    </Button>
                  ))}
                  <Button disabled={busy} onClick={() => choose(row, null)}>
                    New page
                  </Button>
                </p>
              </li>
            ))}
          </ul>
        </>
      )}
      <Named title="Added to pages you had" names={recent.matched} />
      <Named title="New pages" names={recent.made} />
      <Named title="Kept on the phone only" names={kept} />
    </>
  );
}

function Named({ title, names }: { title: string; names: string[] }) {
  return names.length === 0 ? null : (
    <details className="mb-2">
      <summary>
        {title}: {names.length}
      </summary>
      <ul className="ml-4 list-disc">
        {names.map((name, i) => (
          // Two contacts can have one name.
          <li key={i}>{name}</li>
        ))}
      </ul>
    </details>
  );
}

function Contacts() {
  return useGraph().can('contacts') ? <PhoneContacts /> : null;
}

function Pairing() {
  const graph = useGraph();
  if (!graph.can('pairing')) {
    return (
      <p className="mb-8">
        Sharing this graph with other devices is only available in the app.
      </p>
    );
  }
  return (
    <>
      <ThisDevice />
      <AddAndFind />
      <ThisGraph />
    </>
  );
}

/** Adding a device is when being able to find it matters, so the system is
 * asked then, if it still will be. */
export function AddAndFind() {
  const { state, allow } = useLocalNetwork();
  return (
    <>
      <Add
        added={() => {
          if (state === 'askable') {
            allow();
          }
        }}
      />
      <LocalNetworkAccess state={state} allow={allow} />
    </>
  );
}

export function Devices() {
  const graph = useGraph();
  // Opening this page is a good sign that someone has just added this device
  // on another, or is about to.
  useEffect(() => {
    graph.retryRefused();
  }, [graph]);
  return (
    <Page width="form">
      <h1 className={pageTitle}>Devices</h1>
      <Region
        pending={<Skeleton className="h-4 w-1/2" />}
        failed={(error) => <ErrorLine>{error.message}</ErrorLine>}
      >
        <Pairing />
        <Contacts />
        <Listed />
      </Region>
    </Page>
  );
}
