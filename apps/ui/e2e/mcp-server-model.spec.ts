import { expect, test } from '@playwright/test';

import {
  chooseMcp,
  clearMcpActivity,
  loadMcp,
  loadMcpActivity,
  mcpUrl,
  parsePort,
  regenerateMcpKey,
} from '../lib/mcp-server';

import type { Invoke } from '../lib/updates';

test('a port is a whole number a server can listen on', () => {
  expect(parsePort('7878')).toBe(7878);
  expect(parsePort(' 80 ')).toBe(80);
  expect(parsePort('65535')).toBe(65_535);
  for (const bad of ['', '0', '65536', '-1', '1e3', '12a', '1.5', '000000']) {
    expect(parsePort(bad), bad).toBeNull();
  }
  expect(mcpUrl(7878)).toBe('http://127.0.0.1:7878/mcp');
});

test('each call says what the shell commands expect', async () => {
  const asked: [string, Record<string, unknown> | undefined][] = [];
  const invoke: Invoke = (command, args) => {
    asked.push([command, args]);
    return Promise.resolve({} as never);
  };
  await loadMcp(invoke);
  await chooseMcp(invoke, { enabled: true, port: 9000, mode: 'editable' });
  await regenerateMcpKey(invoke);
  expect(asked).toEqual([
    ['mcp_settings', undefined],
    ['set_mcp_settings', { enabled: true, port: 9000, mode: 'editable' }],
    ['regenerate_mcp_key', undefined],
  ]);
});

test('the log is read newest first, and can be cleared', async () => {
  const asked: string[] = [];
  const invoke: Invoke = (command) => {
    asked.push(command);
    return Promise.resolve([{ tool: 'older' }, { tool: 'newer' }] as never);
  };
  const calls = await loadMcpActivity(invoke);
  expect(calls.map((call) => call.tool)).toEqual(['newer', 'older']);
  await clearMcpActivity(invoke);
  expect(asked).toEqual(['mcp_activity', 'clear_mcp_activity']);
});
