// The Session section reports keyboard routing, stream activity and decoding.
// The device view also shows warnings when the inspector is closed.

import { forceSoftware, type StreamCodecPreference } from './streamCodec.ts';

/** At most this many frames in a second is a still screen, which sends few: not a fault. */
export const IDLE_FRAMES = 1;

/**
 * A fault the page can see for itself, which would otherwise read as a still screen: `host` has
 * stopped answering, or a `picture` has arrived and nothing has been drawn since. A capture that
 * stops on the host while it goes on answering is not told apart from a still screen: nothing the
 * page receives differs.
 */
export type Stall = 'host' | 'picture';

/** Pings go once a second; this many without an answer is a host that has stopped answering. */
export const UNANSWERED_PINGS = 4;
/** A frame that has waited this long to be drawn is not about to be. */
export const UNDRAWN_MS = 2000;

export function stall({ unansweredPings, undrawnMs }: { unansweredPings: number; undrawnMs: number }): Stall | null {
  if (unansweredPings >= UNANSWERED_PINGS) return 'host';
  return undrawnMs >= UNDRAWN_MS ? 'picture' : null;
}

export type PictureActivity = 'Live' | 'Idle' | 'Stalled';

export function pictureActivity(fps: number, stalled: Stall | null = null): PictureActivity {
  if (stalled) return 'Stalled';
  return Math.round(fps) <= IDLE_FRAMES ? 'Idle' : 'Live';
}

export const IDLE_NOTE = 'Idle: no new frames to speak of, as when the screen is still. That is not a fault.';

export const STALL_NOTES: Record<Stall, string> = {
  host: 'Stalled: Tether has stopped answering, so the picture may be old. Check the connection to it.',
  picture: 'Stalled: frames arrive but none is being shown. Choose Reconnect in More Actions.',
};

export interface KeyboardState {
  /** A live picture of a device that takes keys, with no tool of the page's holding the screen. */
  ready: boolean;
  /** The device's screen on the page has the focus. */
  screenFocused: boolean;
  /** The toolbar's Capture Keyboard is on. */
  captures: boolean;
  /** A text field has focus or a dialog is open. */
  typingElsewhere: boolean;
  /** The browser window has the focus. */
  windowFocused: boolean;
}

/** Whether a key pressed now goes to the device (as `InputController` routes keys). */
export function keysGoToDevice(state: KeyboardState): boolean {
  return state.ready && state.windowFocused
    && (state.screenFocused || (state.captures && !state.typingElsewhere));
}

export function keyboardSummary(keys: boolean, device: string): string {
  return keys ? `Keys you type go to ${device}.` : `Keys stay on this page. Click the screen to type on ${device}.`;
}

export interface Decoding {
  label: 'Smooth' | 'Standard' | 'H.264' | 'H.264 SW' | 'HEVC' | 'JPEG' | 'Direct' | '–';
  /** What the label means, in a sentence. */
  summary: string;
  advice: string | null;
}

export interface DecodingState {
  codec: string | null;
  /** The app runs in this page and hands over its pictures without encoding them. */
  direct?: boolean;
  preference: StreamCodecPreference;
  /** `window.isSecureContext`: browsers offer WebCodecs to secure origins only. */
  secure: boolean;
  webCodecs: boolean;
  /** The browser's H.264 decoder gave up on this device's stream. */
  decoderFailed: boolean;
  software?: boolean;
  fleet?: boolean;
}

export function decoding({ codec, direct, preference, secure, webCodecs, decoderFailed, software, fleet }: DecodingState): Decoding {
  if (direct) {
    return {
      label: 'Direct',
      summary: 'The app runs in this page, so its pictures are shown as they are drawn, without a video codec.',
      advice: null,
    };
  }
  if (codec === 'h264' && software) {
    const advice = !secure
      ? 'Open the page over HTTPS or on localhost to let the browser use its video decoder.'
      : !webCodecs
        ? 'Use a browser with WebCodecs to let the browser decode the picture directly.'
        : 'The browser’s video decoder couldn’t play this stream. Reconnect to try it again.';
    return {
      label: fleet ? 'Standard' : 'H.264 SW',
      summary: 'Tether decodes H.264 in software on this computer. This can use more CPU.',
      advice: forceSoftware ? 'Remove the decoder option from the development URL to try WebCodecs.' : advice,
    };
  }
  if (codec === 'h264' || codec === 'hevc') {
    const label = codec === 'h264' ? 'H.264' : 'HEVC';
    return {
      label: fleet && codec === 'h264' ? 'Smooth' : label,
      summary: `${label}, decoded by the browser’s video decoder (WebCodecs), in hardware where the `
        + 'browser can.',
      advice: null,
    };
  }
  if (codec !== 'mjpeg') return { label: '–', summary: 'No picture to decode yet.', advice: null };
  let advice: string;
  if (preference === 'mjpeg') {
    advice = 'MJPEG is chosen. Choose Auto in Settings ▸ General ▸ Stream Codec to get H.264.';
  } else if (decoderFailed) {
    advice = 'H.264 decoding failed on this stream. Reconnect to try it again.';
  } else if (!webCodecs && !secure) {
    advice = 'This page is not on a secure origin, so the browser offers it no video decoder. Open it '
      + 'over HTTPS, or as localhost on the computer running Tether.';
  } else if (!webCodecs) {
    advice = 'This browser has no WebCodecs video decoder. Use a current version of a browser that '
      + 'has one.';
  } else {
    advice = 'Tether sends this screen as JPEG. Choose Auto in Settings ▸ General ▸ Stream Codec, then '
      + 'reload the page.';
  }
  return {
    label: 'JPEG',
    summary: 'Each frame is a JPEG picture: the fallback, which uses more bandwidth than H.264.',
    advice,
  };
}

/** Only a single, active mirror can receive the page's keyboard. */
export interface SessionStatus {
  keys: boolean;
  deviceName: string;
  decoding: Decoding;
}

/** An idle stream can have no samples in the current measurement window. */
export function sessionLatency(medianMs?: number, p95Ms?: number): string {
  if (medianMs === undefined) return '–';
  const median = `${Math.round(medianMs)} ms`;
  return p95Ms === undefined ? median : `${median} (p95 ${Math.round(p95Ms)} ms)`;
}

/** A still screen is healthy. Only a detected stall needs to interrupt the picture. */
export function streamStatus(stats: { fps: number; stall?: Stall | null } | null) {
  const activity = stats ? pictureActivity(stats.fps, stats.stall) : 'Live';
  return {
    activity,
    note: stats?.stall ? STALL_NOTES[stats.stall] : activity === 'Idle' ? IDLE_NOTE : null,
    warning: stats?.stall ? STALL_NOTES[stats.stall] : null,
  };
}
