import { appVersion } from './app-version';

/**
 * Which releases the app offers to install. `stable` is the production
 * releases; `unstable` also has the pre-releases (alphas and release
 * candidates) as they are published.
 */
export type Channel = 'stable' | 'unstable';

const KEY = 'quiddity.update-channel';

/** What a person sees for each channel, in the order Settings lists them. */
export const channelChoices: readonly {
  channel: Channel;
  label: string;
  summary: string;
}[] = [
  {
    channel: 'stable',
    label: 'Stable',
    summary: 'Production releases only.',
  },
  {
    channel: 'unstable',
    label: 'Unstable',
    summary:
      'Every release, including alphas and release candidates, as soon as it is published.',
  },
];

/**
 * The channel for someone who hasn't chosen: the one the installed version
 * came from. A pre-release (`0.1.0-alpha.8`) has a `-` after its number, and
 * following stable from one would find nothing until a production release
 * exists. An app with no version, a browser, has no channel to follow, so it
 * gets the safer one.
 */
export function channelFor(version: string | null): Channel {
  return version?.includes('-') ? 'unstable' : 'stable';
}

/** The channel the user chose on this device, if they have. */
export function chosenChannel(): Channel | null {
  try {
    const stored = localStorage.getItem(KEY);
    return stored === 'stable' || stored === 'unstable' ? stored : null;
  } catch (error) {
    console.info("Couldn't read the update channel", error);
    return null;
  }
}

/** Remembers the user's choice for the next check, and the next start. */
export function chooseChannel(channel: Channel): void {
  try {
    localStorage.setItem(KEY, channel);
  } catch (error) {
    console.info("Couldn't keep the update channel", error);
  }
}

/** The channel to check: the user's choice, or the installed version's. */
export async function currentChannel(): Promise<Channel> {
  return chosenChannel() ?? channelFor(await appVersion());
}
