// The speaker button under the device, and the page's one copy of its sound: what the host says can
// be heard, whether the person turned the sound on (remembered by this browser), and the player.
// `lib/sound.ts` has the rules and the words.

import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { Connection } from '../lib/connection.ts';
import { LiveStore } from '../lib/liveStore.ts';
import {
  ListenSender,
  listenTarget,
  readSoundPreference,
  soundReport,
  speakerAction,
  speakerControl,
  writeSoundPreference,
} from '../lib/sound.ts';
import type { DeviceSoundMessage, SoundPacketMessage, SoundReport, SpeakerControl } from '../lib/sound.ts';
import { SoundPlayer, hasOpusDecoder } from '../lib/soundPlayer.ts';
import type { Device } from '../types.ts';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { Icon } from './Icon.tsx';
import { pageSessions } from './Sessions.tsx';

class PageSound {
  readonly report = new LiveStore<SoundReport | null>(null);
  readonly wanted = new LiveStore<boolean>(readSoundPreference());
  readonly unlocked = new LiveStore<boolean>(false);
  readonly version = new LiveStore<number>(0);
  readonly player = new SoundPlayer(() => {
    this.unlocked.set(this.player.unlocked);
    this.#retarget();
  });
  #sender: ListenSender | null = null;
  #device: Pick<Device, 'id' | 'state'> | null = null;
  #retryDevice: string | null = null;

  /** Follows the connection's sound messages; returns what stops following them. */
  attach(connection: Connection): () => void {
    const sender = new ListenSender((message) => connection.send(message), () => connection.protocolVersion);
    this.#sender = sender;
    const forget = () => {
      this.#retryDevice = null;
      this.report.set(null);
      this.player.stop();
    };
    const offs = [
      pageSessions.book.subscribe(() => this.#retarget()),
      connection.on('established', () => {
        forget();
        this.version.set(connection.protocolVersion);
        sender.established();
        this.#retarget();
      }),
      connection.on('deviceSound', (message: DeviceSoundMessage) => {
        this.#retryDevice = null;
        const report = soundReport(message);
        sender.reported(this.report.getSnapshot(), report);
        this.report.set(report);
        this.#retarget();
      }),
      connection.on('soundPacket', (packet: SoundPacketMessage) => {
        const report = this.report.getSnapshot();
        if (packet.deviceId !== sender.target || !report?.enabled || report.byDevice.get(packet.deviceId)?.kind !== 'playing') return;
        const capturedAt = connection.hostTimeToPageMs(packet.captureTimeUs);
        this.player.play(packet, capturedAt === undefined ? undefined : performance.now() - capturedAt);
      }),
      connection.on('disconnected', () => {
        forget();
        this.version.set(0);
        sender.set(null);
      }),
    ];
    const visibility = () => this.player.setHidden(document.hidden);
    // Browsers start no sound before a click: the first click or key press anywhere on the page
    // starts sound that was left on.
    const gesture = () => {
      if (this.report.getSnapshot()?.enabled && this.wanted.getSnapshot() && !this.player.unlocked) this.player.unlock();
    };
    document.addEventListener('visibilitychange', visibility);
    window.addEventListener('pointerdown', gesture, true);
    window.addEventListener('keydown', gesture, true);
    visibility();
    return () => {
      for (const off of offs) off();
      document.removeEventListener('visibilitychange', visibility);
      window.removeEventListener('pointerdown', gesture, true);
      window.removeEventListener('keydown', gesture, true);
      sender.set(null);
      if (this.#sender === sender) {
        this.#sender = null;
        this.report.set(null);
        this.version.set(0);
        this.player.close();
        this.unlocked.set(false);
      }
    };
  }

  /** The device the page would play: the selected one. */
  setDevice(device: Pick<Device, 'id' | 'state'> | null): void {
    if (device?.id !== this.#device?.id || device?.state !== 'booted') this.#retryDevice = null;
    this.#device = device;
    this.#retarget();
  }

  /** A click on the speaker; `say` tells the person why nothing changed. */
  click(control: SpeakerControl, say: (message: string) => void): void {
    switch (speakerAction(control)) {
      case 'turnOn':
      case 'start':
        this.#setWanted(true);
        this.player.unlock();
        break;
      case 'turnOff':
        this.#setWanted(false);
        break;
      case 'retry':
        this.#retryDevice = this.#device?.id ?? null;
        this.#setWanted(true);
        this.player.unlock();
        break;
      case 'explain':
        say(control.description);
        break;
    }
  }

  #setWanted(on: boolean): void {
    writeSoundPreference(on);
    this.wanted.set(on);
    this.#retarget();
  }

  #retarget(): void {
    const sender = this.#sender;
    if (!sender) return;
    const target = listenTarget({
      device: this.#device,
      report: this.report.getSnapshot(),
      sessions: pageSessions.book.getSnapshot(),
      retryPermission: this.#retryDevice === this.#device?.id,
      wanted: this.wanted.getSnapshot(),
      unlocked: this.unlocked.getSnapshot(),
    });
    if (target !== sender.target) this.player.stop();
    sender.set(target);
  }
}

export const pageSound = new PageSound();

/** The speaker for the selected device: what it shows, and what a click on it does. */
export function useSpeaker(device: Device | null, several: boolean, say: (message: string) => void) {
  const report = useSyncExternalStore(pageSound.report.subscribe, pageSound.report.getSnapshot);
  const wanted = useSyncExternalStore(pageSound.wanted.subscribe, pageSound.wanted.getSnapshot);
  const unlocked = useSyncExternalStore(pageSound.unlocked.subscribe, pageSound.unlocked.getSnapshot);
  const version = useSyncExternalStore(pageSound.version.subscribe, pageSound.version.getSnapshot);
  const id = device?.id ?? null;
  const state = device?.state ?? null;
  useEffect(() => {
    pageSound.setDevice(id && state ? { id, state } : null);
  }, [id, state]);
  const control = speakerControl({ device, version, report, wanted, unlocked, decoder: hasOpusDecoder(), several });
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

export function SpeakerButton({ control, onClick }: { control: SpeakerControl; onClick: () => void }) {
  const announcement = useAnnouncement(control);
  return (
    <>
      <MacTooltip label={control.description} side="top" wrap>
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
