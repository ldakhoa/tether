// What the page says about the session beside the mirror: whether keys reach the device, whether
// the picture is moving, and how it is decoded.

import type { StreamCodecPreference } from './streamCodec.ts';

/** At most this many frames in a second is a still screen, which sends few: not a fault. */
export const IDLE_FRAMES = 1;

export type PictureActivity = 'Live' | 'Idle';

export function pictureActivity(fps: number): PictureActivity {
  return Math.round(fps) <= IDLE_FRAMES ? 'Idle' : 'Live';
}

export const IDLE_NOTE = 'Idle: the screen is still, so few frames are sent. That is not a fault.';

export interface KeyboardState {
  /** A live picture of a device that takes keys, with no tool of the page's holding the screen. */
  ready: boolean;
  /** The device's screen on the page has the focus. */
  screenFocused: boolean;
  /** The toolbar's Capture Keyboard is on. */
  captures: boolean;
  /** A text field, or anything in an open dialog, has the focus. */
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
  label: 'H.264' | 'HEVC' | 'JPEG' | '–';
  /** What the label means, in a sentence. */
  summary: string;
  /** For the JPEG fallback: what to change to get H.264. Null otherwise. */
  advice: string | null;
}

export interface DecodingState {
  codec: string | null;
  preference: StreamCodecPreference;
  /** `window.isSecureContext`: browsers offer WebCodecs to secure origins only. */
  secure: boolean;
  webCodecs: boolean;
  /** The browser's H.264 decoder gave up on this device's stream. */
  decoderFailed: boolean;
}

export function decoding({ codec, preference, secure, webCodecs, decoderFailed }: DecodingState): Decoding {
  if (codec === 'h264' || codec === 'hevc') {
    const label = codec === 'h264' ? 'H.264' : 'HEVC';
    return {
      label,
      summary: `${label}, decoded by the browser’s video decoder (WebCodecs), in hardware where the `
        + 'browser can.',
      advice: null,
    };
  }
  if (codec !== 'mjpeg') return { label: '–', summary: 'No picture to decode yet.', advice: null };
  let advice: string;
  if (preference === 'mjpeg') {
    advice = 'MJPEG is chosen. Choose Auto in More Actions ▸ Stream Codec to get H.264.';
  } else if (!webCodecs && !secure) {
    advice = 'This page is not on a secure origin, so the browser offers it no video decoder. Open it '
      + 'over HTTPS, or as localhost on the computer running Tether.';
  } else if (!webCodecs) {
    advice = 'This browser has no WebCodecs video decoder. Use a current version of a browser that '
      + 'has one.';
  } else if (decoderFailed) {
    advice = 'The browser’s H.264 decoder failed on this stream. Reload the page to try it again.';
  } else {
    advice = 'Tether sends this screen as JPEG. Choose Auto in More Actions ▸ Stream Codec, then '
      + 'reload the page.';
  }
  return {
    label: 'JPEG',
    summary: 'Each frame is a JPEG picture: the fallback, which uses more bandwidth than H.264.',
    advice,
  };
}
