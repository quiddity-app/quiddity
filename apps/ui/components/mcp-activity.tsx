'use client';

import { useCallback, useEffect, useState } from 'react';

import { BlockChanges } from './block-changes';
import { Spare } from './boundary';
import { Button, ErrorLine, Page, pageTitle } from './ui';

import { useCapabilities } from '@/lib/capabilities';
import {
  clearMcpActivity,
  loadMcpActivity,
  tauriInvoke,
  type McpCall,
} from '@/lib/mcp-server';

/** Calls drawn at first, and added by "Show older". */
const CALLS = 30;

/** A call's arguments, one to a line, long text and all. */
function Arguments({ given }: Readonly<{ given: McpCall['arguments'] }>) {
  const entries = Object.entries(given);
  if (entries.length === 0) {
    return null;
  }
  return (
    <dl className="grid grid-cols-[auto_1fr] gap-x-3 font-mono">
      {entries.map(([name, value]) => (
        <div key={name} className="contents">
          <dt className="text-ink-secondary">{name}</dt>
          <dd className="whitespace-pre-wrap break-words">
            {typeof value === 'string' ? value : JSON.stringify(value)}
          </dd>
        </div>
      ))}
    </dl>
  );
}

/** What a call did to the graph, if anything. */
function Changes({ call }: Readonly<{ call: McpCall }>) {
  const { contents, error } = call;
  if (contents === null) {
    return <p className="text-danger">What it changed couldn’t be read.</p>;
  }
  if (contents.total === 0) {
    // A refused call changing nothing goes without saying.
    return error === null ? (
      <p className="text-ink-secondary">Changed nothing.</p>
    ) : null;
  }
  // It links to entities, which wait for the graph: the calls don't.
  return (
    <Spare>
      <BlockChanges contents={contents} />
    </Spare>
  );
}

function Call({ call }: Readonly<{ call: McpCall }>) {
  const at = new Date(call.at);
  return (
    <li className="border-b border-border py-2">
      <p className="flex flex-wrap items-baseline gap-x-3">
        <code className="font-medium">{call.tool}</code>
        <time
          dateTime={at.toISOString()}
          className="tabular-nums text-ink-secondary"
        >
          {at.toLocaleString()}
        </time>
        {call.client === null ? null : (
          <span className="text-ink-secondary">{call.client}</span>
        )}
      </p>
      {call.error === null ? null : (
        <p className="break-words text-danger">Failed: {call.error}</p>
      )}
      <Arguments given={call.arguments} />
      <Changes call={call} />
    </li>
  );
}

/**
 * The log of what assistants have done through the app's MCP server. It is
 * read again when asked and when the window is come back to, which is when
 * there is likely to be something new.
 */
function Log() {
  const [calls, setCalls] = useState<McpCall[] | null>(null);
  const [shown, setShown] = useState(CALLS);
  const [problem, setProblem] = useState<string | null>(null);

  const run = useCallback((work: () => Promise<McpCall[]>) => {
    work()
      .then((read) => {
        setProblem(null);
        setCalls(read);
      })
      .catch((error: unknown) => {
        console.info("Couldn't read the MCP activity log", error);
        setProblem(typeof error === 'string' ? error : 'Something went wrong.');
      });
  }, []);
  const load = useCallback(
    () => run(() => loadMcpActivity(tauriInvoke)),
    [run],
  );

  useEffect(() => {
    load();
    window.addEventListener('focus', load);
    return () => window.removeEventListener('focus', load);
  }, [load]);

  return (
    <>
      <p className="mb-2 text-ink-secondary">
        Kept on this device, for this graph, and never synced. The oldest calls
        are dropped to keep it small, and very long text is cut.
      </p>
      <p className="mb-3 flex gap-3">
        <Button compact onClick={load}>
          Refresh
        </Button>
        <Button
          compact
          disabled={!calls?.length}
          onClick={() => {
            run(async () => {
              await clearMcpActivity(tauriInvoke);
              return loadMcpActivity(tauriInvoke);
            });
          }}
        >
          Clear
        </Button>
      </p>
      {problem === null ? null : <ErrorLine>{problem}</ErrorLine>}
      {calls?.length === 0 ? (
        <p className="text-ink-secondary">No calls have been logged.</p>
      ) : null}
      <ul aria-label="MCP activity" className="text-sm">
        {calls?.slice(0, shown).map((call, i) => (
          // Counted from the oldest, which a new call doesn't move.
          <Call key={`${call.at}-${calls.length - i}`} call={call} />
        ))}
      </ul>
      {calls && shown < calls.length ? (
        <Button compact onClick={() => setShown((n) => n + CALLS)}>
          Show older
        </Button>
      ) : null}
    </>
  );
}

/** What assistants have asked of the graph, and done to it. */
export function McpActivity() {
  const offered = useCapabilities().has('mcp-server');
  return (
    <Page width="table">
      <h1 className={pageTitle}>MCP activity</h1>
      {offered ? (
        <Log />
      ) : (
        <p className="text-ink-secondary">
          Only the desktop app serves MCP, so there is nothing to show here.
        </p>
      )}
    </Page>
  );
}
