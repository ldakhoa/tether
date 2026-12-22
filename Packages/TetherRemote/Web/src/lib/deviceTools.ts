import { SHORTCUTS } from './shortcuts.ts';
import type { SpeakerControl } from './sound.ts';

/** Commands for the selected device in More Actions, regardless of the inspector's position. */
export interface DeviceTool {
  id: 'url' | 'sound' | 'microphone' | 'review';
  icon: string;
  label: string;
  shortcut?: string;
  keyShortcuts?: string;
  disabled?: boolean;
  reason?: string;
  onClick: () => void;
}

interface DeviceTools {
  connected: boolean;
  live: boolean;
  held: string | null;
  openURL?: () => void;
  speaker: { control: SpeakerControl | null; onClick: () => void };
  shareMicrophone?: () => void;
  review?: () => void;
  reviewing: boolean;
}

export function deviceTools({
  connected, live, held, openURL, speaker, shareMicrophone, review, reviewing,
}: DeviceTools): DeviceTool[] {
  const items: DeviceTool[] = [];
  const blocked = !connected || Boolean(held);
  if (openURL) {
    items.push({
      id: 'url', icon: 'link', label: 'Open URL…', shortcut: SHORTCUTS.openURL.symbols, keyShortcuts: 'Meta+Control+U',
      disabled: blocked, reason: held ?? undefined, onClick: openURL,
    });
  }
  // Playback is local to this browser. An unavailable speaker explains why when chosen.
  if (speaker.control) {
    const { icon, label, description } = speaker.control;
    items.push({ id: 'sound', icon, label, reason: description, onClick: speaker.onClick });
  }
  if (shareMicrophone && !blocked) {
    items.push({ id: 'microphone', icon: 'microphone', label: 'Share Microphone with Device', onClick: shareMicrophone });
  }
  if (review) {
    items.push({
      id: 'review', icon: 'review', label: reviewing ? 'Exit Review' : 'Review Screen',
      disabled: !reviewing && (blocked || !live), reason: reviewing ? undefined : held ?? undefined,
      onClick: review,
    });
  }
  return items;
}
