'use client';

import { useEffect, useId, useState } from 'react';

import { sectionTitle } from './ui';

import { useCapabilities } from '@/lib/capabilities';
import {
  channelChoices,
  currentChannel,
  type Channel,
} from '@/lib/update-channel';
import { setUpdateChannel } from '@/lib/updates';

/**
 * Which releases the app offers to install: stable ones only, or every
 * release. It is the app's own setting, kept on this device, so it is drawn
 * only where the app can update itself (the desktop app) and is nothing in a
 * browser or on a phone. Changing it looks again at once, and the notice in
 * the header says what was found.
 */
export function UpdateChannel() {
  const offered = useCapabilities().has('updates');
  const [channel, setChannel] = useState<Channel | null>(null);
  const name = useId();

  useEffect(() => {
    void currentChannel().then(setChannel);
  }, []);

  if (!offered || channel === null) {
    return null;
  }
  return (
    <section aria-labelledby="settings-updates" className="mb-8">
      <h2 id="settings-updates" className={sectionTitle}>
        Updates
      </h2>
      <fieldset>
        <legend className="mb-1 text-ink-secondary">Release channel</legend>
        {channelChoices.map(({ channel: choice, label, summary }) => (
          <label key={choice} className="flex items-start gap-3 py-1">
            <input
              type="radio"
              name={name}
              value={choice}
              checked={choice === channel}
              onChange={() => {
                setChannel(choice);
                void setUpdateChannel(choice);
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
    </section>
  );
}
