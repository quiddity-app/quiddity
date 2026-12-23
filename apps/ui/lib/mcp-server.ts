import type { Invoke } from './updates';

/** What an assistant may do to the graph. */
export type McpMode = 'read-only' | 'add-only' | 'edit-properties' | 'editable';

/** What a person sees for each mode, in the order Settings lists them. */
export const mcpModes: readonly {
  mode: McpMode;
  label: string;
  summary: string;
}[] = [
  {
    mode: 'read-only',
    label: 'Read only',
    summary: 'Search and read pages and journals. Nothing is changed.',
  },
  {
    mode: 'add-only',
    label: 'Add',
    summary:
      'Also add blocks and pages. What is already there is never changed or deleted.',
  },
  {
    mode: 'edit-properties',
    label: 'Edit properties',
    summary:
      "Also change pages' properties and titles. The rest of a page is never changed or deleted.",
  },
  {
    mode: 'editable',
    label: 'Edit',
    summary:
      'Also change, rename and delete. Deleting has no undo yet, and every device gets the change.',
  },
];

/** Where the server stands, as the shell says. */
export type McpStatus =
  | { state: 'off' }
  | { state: 'listening'; port: number }
  | { state: 'failed'; message: string };

/** The MCP server's settings and status, as the shell reports them. */
export interface McpSettings {
  /** Whether this app can serve at all: the desktop app can. */
  supported: boolean;
  enabled: boolean;
  port: number;
  mode: McpMode;
  api_key: string | null;
  status: McpStatus;
}

/** What the person chooses; the key is the shell's to make. */
export type McpChoice = Pick<McpSettings, 'enabled' | 'port' | 'mode'>;

/** A port number from what was typed, or null if it isn't one a server can use. */
export function parsePort(text: string): number | null {
  if (!/^\d{1,5}$/.test(text.trim())) {
    return null;
  }
  const port = Number(text);
  return port >= 1 && port <= 65_535 ? port : null;
}

/** Where an assistant is pointed: the server answers at any path. */
export function mcpUrl(port: number): string {
  return `http://127.0.0.1:${String(port)}/mcp`;
}

/** The server's settings and status. */
export function loadMcp(invoke: Invoke): Promise<McpSettings> {
  return invoke<McpSettings>('mcp_settings');
}

/** Saves the choice, restarts the server for it, and returns how it stands. */
export function chooseMcp(
  invoke: Invoke,
  { enabled, port, mode }: McpChoice,
): Promise<McpSettings> {
  return invoke<McpSettings>('set_mcp_settings', { enabled, port, mode });
}

/** Makes a new key: the old one stops working at once. */
export function regenerateMcpKey(invoke: Invoke): Promise<McpSettings> {
  return invoke<McpSettings>('regenerate_mcp_key');
}
