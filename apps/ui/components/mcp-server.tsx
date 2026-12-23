'use client';

import { useEffect, useId, useRef, useState } from 'react';

import { Button, ErrorLine, Input, sectionTitle } from './ui';

import type { Invoke } from '@/lib/updates';

import { useCapabilities } from '@/lib/capabilities';
import {
  chooseMcp,
  loadMcp,
  mcpModes,
  mcpUrl,
  parsePort,
  regenerateMcpKey,
  type McpChoice,
  type McpSettings,
} from '@/lib/mcp-server';

const tauriInvoke: Invoke = async (command, args) => {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke(command, args);
};

/**
 * Changes already asked for, which go on after Settings is left. It is shared
 * by every showing of the page, and a showing's load waits behind it, so a
 * reopened page starts from the shell's answer to them and not from before.
 */
let queue: Promise<void> = Promise.resolve();

/** What went wrong, in words: the shell's own, which are already sentences. */
function say(error: unknown): string {
  return typeof error === 'string' ? error : 'Something went wrong.';
}

/**
 * The app's MCP server, for an AI assistant on this computer. It is the
 * desktop app's own, so it is drawn only where that is one of the capabilities:
 * nothing in a browser or on a phone. It is off until turned on, listens on
 * this computer only, and wants its key.
 */
export function McpServer() {
  const offered = useCapabilities().has('mcp-server');
  const [settings, setSettings] = useState<McpSettings | null>(null);
  const [port, setPort] = useState('');
  const [problem, setProblem] = useState<string | null>(null);
  const [portProblem, setPortProblem] = useState<string | null>(null);
  const [failedToLoad, setFailedToLoad] = useState<string | null>(null);
  // What the shell last said, which the next change is made from: changes are
  // made one after another, each from the last answer, so that two quick ones
  // (a mode, then a port) can't each start from what was there before both.
  const latest = useRef<McpSettings | null>(null);
  // Whether the port field holds typing the shell hasn't been asked about, which
  // an answer to something else must not replace.
  const draft = useRef<string | null>(null);
  const name = useId();
  const portId = useId();
  const portErrorId = useId();

  const adopt = (next: McpSettings) => {
    latest.current = next;
    setSettings(next);
    if (draft.current === null) {
      setPort(String(next.port));
    }
  };

  const load = () => {
    setFailedToLoad(null);
    queue = queue.then(() =>
      loadMcp(tauriInvoke)
        .then(adopt)
        .catch((error: unknown) => {
          console.info("Couldn't read the MCP server's settings", error);
          setFailedToLoad(say(error));
        }),
    );
  };

  useEffect(() => {
    if (offered) {
      load();
    }
    // Once, when the page opens and the server is known to be offered.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [offered]);

  /** Asks the shell for `call`, after the ones before it, and says what went wrong. */
  const enqueue = (call: () => Promise<McpSettings>, kept?: () => void) => {
    queue = queue.then(() =>
      call()
        .then((next) => {
          setProblem(null);
          kept?.();
          adopt(next);
        })
        .catch((error: unknown) => {
          setProblem(say(error));
        }),
    );
  };

  /** Changes some of what is chosen, keeping the rest as the shell last said. */
  const apply = (next: Partial<McpChoice>, kept?: () => void) => {
    enqueue(() => {
      const current = latest.current;
      if (current === null) {
        return Promise.reject(new Error('The settings have not loaded.'));
      }
      if (next.port !== undefined && next.port === current.port) {
        // Already what the shell has: nothing to ask, only the field to tidy.
        draft.current = null;
        setPort(String(current.port));
        return Promise.resolve(current);
      }
      const { enabled, port: chosen, mode } = current;
      return chooseMcp(tauriInvoke, { enabled, port: chosen, mode, ...next });
    }, kept);
  };

  if (failedToLoad !== null) {
    return (
      <section aria-labelledby="settings-mcp" className="mb-8">
        <h2 id="settings-mcp" className={sectionTitle}>
          MCP server
        </h2>
        <ErrorLine>{failedToLoad}</ErrorLine>
        <Button compact onClick={load}>
          Try again
        </Button>
      </section>
    );
  }
  if (settings === null) {
    return null;
  }

  const { status } = settings;
  return (
    <section aria-labelledby="settings-mcp" className="mb-8">
      <h2 id="settings-mcp" className={sectionTitle}>
        MCP server
      </h2>
      <label className="flex items-start gap-3 py-1">
        <input
          type="checkbox"
          checked={settings.enabled}
          onChange={(e) => {
            apply({ enabled: e.target.checked });
          }}
          className="mt-[0.45em] accent-link"
        />
        <span>
          Let an AI assistant use this graph
          <span className="block text-sm text-ink-secondary">
            Serves MCP from this app, on this computer only, to a program that
            has the key below. Off until you turn it on.
          </span>
        </span>
      </label>
      <div className="mt-2">
        <label htmlFor={portId} className="mb-1 block text-ink-secondary">
          Port
        </label>
        <Input
          id={portId}
          inputMode="numeric"
          aria-invalid={portProblem !== null}
          aria-describedby={portProblem === null ? undefined : portErrorId}
          value={port}
          className="w-28"
          onChange={(e) => {
            draft.current = e.target.value;
            setPort(e.target.value);
          }}
          onBlur={() => {
            const next = parsePort(port);
            setPortProblem(null);
            if (next === null) {
              setPortProblem('The port is a number from 1 to 65535.');
            } else {
              const sent = port;
              apply({ port: next }, () => {
                if (draft.current === sent) {
                  draft.current = null;
                }
              });
            }
          }}
        />
        {portProblem !== null && (
          <div id={portErrorId}>
            <ErrorLine>{portProblem}</ErrorLine>
          </div>
        )}
      </div>
      <fieldset className="mt-2">
        <legend className="mb-1 text-ink-secondary">What it may do</legend>
        {mcpModes.map(({ mode, label, summary }) => (
          <label key={mode} className="flex items-start gap-3 py-1">
            <input
              type="radio"
              name={name}
              value={mode}
              checked={mode === settings.mode}
              onChange={() => {
                apply({ mode });
              }}
              className="mt-[0.45em] accent-link"
            />
            <span>
              {label}
              <span className="block text-sm text-ink-secondary">
                {summary}
              </span>
            </span>
          </label>
        ))}
      </fieldset>
      <div className="mt-2">
        <span className="mb-1 block text-ink-secondary">API key</span>
        <code
          aria-label="API key"
          className="block break-all rounded border border-border px-2 py-1 text-sm"
        >
          {settings.api_key}
        </code>
        <p className="mt-1 text-sm text-ink-secondary">
          Sent as <code>Authorization: Bearer</code> and the key. It goes over
          plain HTTP, so it keeps out other programs on this computer, not
          anyone who can watch the network.{' '}
          <Button
            compact
            onClick={() => {
              enqueue(() => regenerateMcpKey(tauriInvoke));
            }}
          >
            Generate a new key
          </Button>{' '}
          Whatever used the old one stops working.
        </p>
      </div>
      {status.state === 'listening' && (
        <p className="mt-2 text-sm text-ink-secondary">
          Listening at <code>{mcpUrl(status.port)}</code>
        </p>
      )}
      {status.state === 'failed' && <ErrorLine>{status.message}</ErrorLine>}
      {problem !== null && <ErrorLine>{problem}</ErrorLine>}
    </section>
  );
}
