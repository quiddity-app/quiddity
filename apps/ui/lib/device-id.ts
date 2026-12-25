import { writtenDevice } from './wasm/quiddity_wasm';

/** How much of an ID tells one device from another at a glance: its prefix and
 * eight characters. */
const SHORT = 'qdi_'.length + 8;

/** A device's ID as it is shown to a person, with a checksum that catches a
 * slip in copying it. Lists and the shell use the bare form underneath. */
export const writtenId = (id: string): string => writtenDevice(id);

/** The start of a device's written ID, for where it only has to be told from
 * the others. */
export function shortId(id: string): string {
  const written = writtenId(id);
  return written.length > SHORT ? `${written.slice(0, SHORT)}…` : written;
}
