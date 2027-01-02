'use client';

import { Suspense, useEffect, useState } from 'react';

import { count } from './audit';
import { Skeleton } from './boundary';
import { changeGraph, reasonFor } from './change-graph';
import { Modal } from './modal';
import { Button, ErrorLine } from './ui';
import { When } from './when';

import type { Backend } from '@/lib/graph';
import type { GraphList, RemovedGraph } from '@/lib/recovery';

import { shortId } from '@/lib/device-id';
import { useGraph, useRead, useSyncDetails } from '@/lib/use-graph';

/** What there is in the graph shown, so that nobody removes the wrong one. */
function Holds() {
  const held = useRead((g) => {
    const summaries = g.summaries();
    return {
      pages: summaries.filter((s) => !s.journal).length,
      words: summaries.reduce((sum, s) => sum + s.words, 0),
      files: g.files().length,
      trashed: g.trash().length,
    };
  });
  const parts = [
    held.pages > 0 && count(held.pages, 'page', 'pages'),
    held.words > 0 && count(held.words, 'word', 'words'),
    held.files > 0 && count(held.files, 'file', 'files'),
    held.trashed > 0 && `${held.trashed.toLocaleString()} in the trash`,
  ].filter((part) => part !== false);
  return (
    <p className="mb-3">
      {parts.length === 0
        ? 'It is empty: nothing has been written in it.'
        : `It holds ${new Intl.ListFormat('en-GB').format(parts)}.`}
    </p>
  );
}

/** What this device knows of other copies of the graph shown. */
function Copies() {
  const details = useSyncDetails();
  const listed = useRead((g) => g.devices());
  const others = listed.filter((d) => d.id !== details?.device);
  const named = (id: string) =>
    others.find((d) => d.id === id)?.name ?? shortId(id);
  const list = new Intl.ListFormat('en-GB');
  if (details?.state === 'synced' || details?.state === 'present') {
    const connected = details.connected.map((c) => named(c.device));
    return (
      <p className="mb-3">
        {list.format(connected)} {connected.length === 1 ? 'is' : 'are'}{' '}
        connected and up to date, so there is a copy elsewhere.
      </p>
    );
  }
  if (others.length === 0) {
    return (
      <p className="mb-3">
        No other device is listed, so <strong>this may be the only copy</strong>
        .
      </p>
    );
  }
  const refused = others.every((d) =>
    details?.refused.some(
      (r) => r.device === d.id && r.reason === 'other-graph',
    ),
  );
  return (
    <p className="mb-3">
      {refused
        ? `${list.format(others.map((d) => named(d.id)))} refused it as a different graph, so `
        : `It lists ${list.format(others.map((d) => named(d.id)))}, but this device can’t tell whether they have all of it, so `}
      <strong>this may be the only copy</strong>.
    </p>
  );
}

/** Asks before taking the graph shown off this device's list. */
export function RemoveGraph({
  backend,
  name,
  onCancel,
}: Readonly<{ backend: Backend; name: string; onCancel: () => void }>) {
  const graph = useGraph();
  const [working, setWorking] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  // Asked here so that it is said before the button is pressed, though the
  // shell refuses in any case.
  const [contacts, setContacts] = useState(false);
  useEffect(() => {
    void backend
      .contactsStatus?.()
      .then((status) => {
        setContacts(status.enabled && status.graph === name);
      })
      .catch((error: unknown) => {
        console.info("Couldn't ask after the contacts", error);
      });
  }, [backend, name]);

  const remove = () => {
    setWorking(true);
    setFailure(null);
    void changeGraph(graph, () => backend.removeGraph?.(name)).then(
      (reason) => {
        setFailure(reason);
        setWorking(false);
      },
    );
  };
  // The shell may have shown another graph before it failed.
  const close = () => {
    if (failure === null) {
      onCancel();
      return;
    }
    void backend.graphs?.().then((found) => {
      if (found?.current === name) {
        onCancel();
      } else {
        window.location.replace('/');
      }
    });
  };

  return (
    <Modal title={`Remove “${name}”?`} onCancel={close}>
      <Suspense fallback={<Skeleton className="mb-3 h-4 w-1/2" />}>
        <Holds />
        <Copies />
      </Suspense>
      <p className="mb-3 text-sm text-ink-muted">
        It is removed from this device only, and stops syncing here. Other
        devices keep what they have. You can put it back from Removed graphs
        until you delete it there.
      </p>
      {contacts && (
        <p className="mb-3">
          The phone’s contacts are from this graph. Turn them off in Settings,
          or move them to another graph, first.
        </p>
      )}
      {failure && <ErrorLine className="mb-3">{failure}</ErrorLine>}
      <div className="flex justify-end gap-2">
        <Button autoFocus onClick={close}>
          Cancel
        </Button>
        <Button
          variant="danger"
          disabled={working || contacts}
          onClick={remove}
        >
          Remove
        </Button>
      </div>
    </Modal>
  );
}

/** The graphs removed from the list: put one back, or delete it for good. */
export function RemovedGraphs({
  backend,
  graphs,
  onChange,
  onCancel,
}: Readonly<{
  backend: Backend;
  graphs: GraphList;
  onChange: (graphs: GraphList) => void;
  onCancel: () => void;
}>) {
  const graph = useGraph();
  const [asked, setAsked] = useState<RemovedGraph | null>(null);
  const [working, setWorking] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const removed = graphs.removed ?? [];

  const putBack = (id: string) => {
    setWorking(true);
    setFailure(null);
    // Shown once it is back, which also starts it syncing again.
    void changeGraph(graph, async () => {
      const name = await backend.restoreGraph?.(id);
      if (name !== undefined) {
        await backend.switchGraph?.(name);
      }
    }).then((reason) => {
      setFailure(reason);
      setWorking(false);
    });
  };
  const destroy = (id: string) => {
    setAsked(null);
    setFailure(null);
    void (async () => {
      try {
        await backend.deleteRemovedGraph?.(id);
        const found = await backend.graphs?.();
        if (found) {
          onChange(found);
        }
      } catch (error) {
        setFailure(reasonFor(error));
      }
    })();
  };

  return (
    <Modal title="Removed graphs" onCancel={onCancel}>
      {asked ? (
        <div role="alertdialog" aria-label="Confirm deletion for good">
          <p className="mb-3">
            Delete “{asked.name}” from this device for good? Nothing here brings
            it back. Other devices keep what they have.
          </p>
          <div className="flex justify-end gap-2">
            <Button
              autoFocus
              onClick={() => {
                setAsked(null);
              }}
            >
              Cancel
            </Button>
            <Button
              variant="danger"
              onClick={() => {
                destroy(asked.id);
              }}
            >
              Delete for good
            </Button>
          </div>
        </div>
      ) : (
        <>
          {removed.length === 0 && <p className="mb-3">Nothing here.</p>}
          <ul className="mb-3">
            {removed.map((item) => (
              <li
                key={item.id}
                className="flex flex-wrap items-center gap-2 border-b border-border py-2"
              >
                <div className="min-w-0 flex-1 basis-40">
                  <div className="break-words">{item.name}</div>
                  <div className="text-sm text-ink-muted">
                    Removed <When seconds={Number(item.id) / 1000} />
                  </div>
                </div>
                <Button
                  aria-label={`Put back ${item.name}`}
                  disabled={working}
                  onClick={() => {
                    putBack(item.id);
                  }}
                >
                  Put back
                </Button>
                <Button
                  aria-label={`Delete ${item.name} for good`}
                  onClick={() => {
                    setAsked(item);
                  }}
                >
                  Delete for good…
                </Button>
              </li>
            ))}
          </ul>
          {failure && <ErrorLine className="mb-3">{failure}</ErrorLine>}
          <div className="flex justify-end">
            <Button onClick={onCancel}>Close</Button>
          </div>
        </>
      )}
    </Modal>
  );
}
