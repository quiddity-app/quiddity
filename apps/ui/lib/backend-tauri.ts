import { Channel, invoke as invokeNow } from '@tauri-apps/api/core';

import { listenForFlush } from './leaving';
import { whenShellReady } from './shell-ready';

import type { Begin, GraphList, Problem } from './recovery';
import type { Capability } from './capabilities';
import type { Backend } from './graph';
import type {
  CommitChanges,
  ContactsStatus,
  LocalNetwork,
  Picked,
  Rejoined,
  SyncDetails,
} from './model';

/**
 * `invoke`, once the shell has finished starting: on Android the page can ask
 * before the shell has managed what its commands need (`lib/shell-ready.ts`).
 */
const invoke: typeof invokeNow = (command, args, options) =>
  whenShellReady(() => invokeNow(command, args, options));

/**
 * What this page calls itself, so that the shell gives its edits to the graph
 * it loaded: switching graphs changes the shell's before it changes the page.
 */
const page =
  typeof window === 'undefined'
    ? ''
    : crypto.getRandomValues(new Uint32Array(3)).join('-');

/** The shell holds the graph on disk; bytes cross as raw IPC bodies. */
export const tauriBackend: Backend = {
  async capabilities() {
    return new Set(await invoke<Capability[]>('capabilities'));
  },
  async load() {
    return new Uint8Array(await invoke<ArrayBuffer>('load_graph', { page }));
  },
  async startupProblem() {
    return await invoke<Problem | null>('startup_problem');
  },
  async recover(how) {
    await invoke('recover', { how });
  },
  async graphs() {
    return await invoke<GraphList>('list_graphs');
  },
  async switchGraph(name) {
    await invoke('switch_graph', { name });
  },
  async createGraph(name, sync) {
    await invoke('create_graph', { name, sync });
  },
  async removeGraph(name) {
    await invoke('remove_graph', { name });
  },
  async restoreGraph(id) {
    return await invoke<string>('restore_graph', { id });
  },
  async deleteRemovedGraph(id) {
    await invoke('delete_removed_graph', { id });
  },
  async rejoin(device) {
    return await invoke<Rejoined>('rejoin_graph', { device });
  },
  async firstRun() {
    return await invoke<boolean>('first_run');
  },
  async beginGraph(how: Begin) {
    await invoke('start_graph', { how });
  },
  async joining() {
    return await invoke<boolean>('is_joining');
  },
  onClosing: listenForFlush,
  async push(updates, typed) {
    // Block IDs are digits and an `@`, so a comma can separate them.
    const headers: Record<string, string> = { 'x-page': page };
    if (typed.length > 0) {
      headers['x-typed'] = typed.join(',');
    }
    await invoke('push_updates', updates, { headers });
  },
  async focus(blocks) {
    await invoke('set_focus', { blocks });
  },
  async networkChanged() {
    await invoke('network_changed');
  },
  async retryRefused() {
    await invoke('retry_refused');
  },
  async deviceId() {
    return await invoke<string>('device_id');
  },
  async answerOffer(device, answer) {
    await invoke(answer === 'accept' ? 'accept_graph' : 'decline_graph', {
      device,
    });
  },
  async allowDevice(device) {
    await invoke('allow_device', { device });
  },
  async localNetwork() {
    return await invoke<LocalNetwork>('local_network');
  },
  async allowLocalNetwork() {
    return await invoke<LocalNetwork>('allow_local_network');
  },
  async contactsStatus() {
    return await invoke<ContactsStatus>('contacts_status');
  },
  async contactsEnable(graph) {
    return await invoke<ContactsStatus>('contacts_enable', { graph });
  },
  async contactsDisable() {
    return await invoke<ContactsStatus>('contacts_disable');
  },
  async contactsChoose(graph, row, page) {
    return await invoke<ContactsStatus>('contacts_choose', {
      graph,
      row,
      page,
    });
  },
  async contactsAccept(graph, shown) {
    return await invoke<ContactsStatus>('contacts_accept', { graph, shown });
  },
  async contactsReview(review) {
    return await invoke<ContactsStatus>('contacts_review', { review });
  },
  /** How this device stands with the others, and why, arrives as an object. */
  async subscribeStatus(onStatus) {
    const channel = new Channel<SyncDetails>();
    channel.onmessage = onStatus;
    await invoke('subscribe_status', { channel });
  },
  async pick(pick) {
    await invoke('pick', { page, pick });
  },
  async subscribePicked(onPicked) {
    const channel = new Channel<Picked>();
    channel.onmessage = onPicked;
    await invoke('subscribe_picked', { channel });
  },
  async putBlob(bytes) {
    return await invoke<string>('put_blob', bytes);
  },
  async lackingBlobs(hashes) {
    return await invoke<string[]>('lacking_blobs', { hashes });
  },
  async getBlob(hash) {
    return new Uint8Array(await invoke<ArrayBuffer>('get_blob', { hash }));
  },
  async commitChanges(key) {
    return await invoke<CommitChanges>('commit_changes', { key });
  },
  /** What other devices change arrives on a channel, as raw bytes. */
  async subscribe(onUpdates, have) {
    const channel = new Channel<ArrayBuffer>();
    channel.onmessage = (bytes) => {
      onUpdates(new Uint8Array(bytes));
    };
    await invoke('subscribe_updates', { channel, have: [...have] });
  },
};
