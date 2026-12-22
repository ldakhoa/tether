// The speaker button, and the page's one copy of its sound: what the host says can
// be heard, whether the person turned the sound on (remembered by this browser), and the player.
// `lib/sound.ts` has the rules, the coordinator, and the words.

import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { PageSound, speakerControl } from '../lib/sound.ts';
import type { SpeakerControl } from '../lib/sound.ts';
import { SoundPlayer, hasOpusDecoder } from '../lib/soundPlayer.ts';
import type { Device } from '../types.ts';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { Icon } from './Icon.tsx';
import { pageSessions } from './Sessions.tsx';

export const pageSound = new PageSound({
  sessions: pageSessions,
  createPlayer: (onUnlocked) => new SoundPlayer(onUnlocked),
});

/** The speaker for the selected device: what it shows, and what a click on it does. */
export function useSpeaker(device: Device | null, several: boolean, say: (message: string) => void) {
  const report = useSyncExternalStore(pageSound.report.subscribe, pageSound.report.getSnapshot);
  const wanted = useSyncExternalStore(pageSound.wanted.subscribe, pageSound.wanted.getSnapshot);
  const unlocked = useSyncExternalStore(pageSound.unlocked.subscribe, pageSound.unlocked.getSnapshot);
  const version = useSyncExternalStore(pageSound.version.subscribe, pageSound.version.getSnapshot);
  useSyncExternalStore(pageSound.target.subscribe, pageSound.target.getSnapshot);
  useSyncExternalStore(pageSound.eligible.subscribe, pageSound.eligible.getSnapshot);
  const id = device?.id ?? null;
  const state = device?.state ?? null;
  useEffect(() => {
    pageSound.setDevice(id && state ? { id, state } : null);
  }, [id, state]);
  const eligible = Boolean(id && pageSound.isEligible(id));
  const control = speakerControl({ device, version, report, wanted, unlocked, decoder: hasOpusDecoder(), several, eligible });
  const onClick = useCallback(() => {
    if (control) pageSound.click(control, say);
  }, [control, say]);
  return { control, onClick };
}

/** Says the speaker's state to screen readers when it changes, not when the page first draws. */
function useAnnouncement(control: SpeakerControl): string {
  const [said, setSaid] = useState('');
  const last = useRef<string | null>(null);
  useEffect(() => {
    const key = `${control.state}:${control.description}`;
    if (last.current !== null && last.current !== key) setSaid(control.description);
    last.current = key;
  }, [control.state, control.description]);
  return said;
}

export function SpeakerButton({ control, onClick, side }: {
  control: SpeakerControl;
  onClick: () => void;
  side: 'top' | 'left';
}) {
  const announcement = useAnnouncement(control);
  return (
    <>
      <MacTooltip label={control.description} side={side} wrap>
        <button
          id="button-sound"
          type="button"
          className="capsule-button"
          aria-label={control.label}
          // Not `disabled`: the button keeps the focus and the pointer, which show why.
          aria-disabled={control.unavailable ? true : undefined}
          aria-pressed={control.pressed}
          aria-description={control.description}
          data-sound={control.state}
          onClick={onClick}
        >
          <Icon name={control.icon} className="icon w-4 h-4" />
        </button>
      </MacTooltip>
      <span className="visually-hidden" role="status">{announcement}</span>
    </>
  );
}
