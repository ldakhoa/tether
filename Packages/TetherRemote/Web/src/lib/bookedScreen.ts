// Adapter for the device page when the hub has attached one of the member's own
// dashboard bookings. Only the screen protocol is available on this socket.
import type { Orientation, StreamInfo } from '../types.ts';
import type { VideoFrameMessage } from './connection.ts';
import { BOOKED, takeBooking } from '../../../../TetherWebShared/bookingPage.ts';

export const EMULATOR = 'booked-emulator';

// A failed dashboard handoff still belongs to the booking page. Never start pairing there.
export function takeOpening(pair: () => string | null) {
  if (globalThis.location?.pathname !== BOOKED) {
    return { booking: undefined, pairing: globalThis.location ? pair() : null };
  }
  let booking = null;
  try {
    booking = takeBooking(sessionStorage, location.hash);
    history.replaceState(null, '', BOOKED);
  } catch { /* Storage may be unavailable. Show the way back to the dashboard. */ }
  return { booking, pairing: null };
}

const turns = {
  portrait: 'portrait', portrait_upside_down: 'portraitUpsideDown',
  landscape_left: 'landscapeLeft', landscape_right: 'landscapeRight',
} as const;

interface Format {
  orientation: keyof typeof turns;
  codec: string;
  width: number;
  height: number;
  point_width: number;
  point_height: number;
}

export function picture(data: ArrayBuffer): VideoFrameMessage {
  const bytes = new Uint8Array(data);
  if (bytes.length < 18 || bytes[0] !== 1 || bytes[1] !== 2 || bytes[2] !== 1 ||
    bytes[16] !== 0xff || bytes[17] !== 0xd8) throw Error('Expected a JPEG picture.');
  return {
    streamId: 1, keyframe: true, parameterSets: [],
    captureTimeUs: Number(new DataView(data).getBigUint64(8)), data: bytes.subarray(16),
  };
}

function orientation(value: keyof typeof turns): Orientation {
  if (!Object.hasOwn(turns, value)) throw Error('Unknown orientation.');
  return turns[value];
}

function format(row: Format, capabilities: StreamInfo['capabilities']): StreamInfo {
  const { width, height, point_width: pointWidth, point_height: pointHeight } = row;
  if (row.codec !== 'jpeg' || ![width, height, pointWidth, pointHeight].every(n => Number.isFinite(n) && n > 0))
    throw Error('Expected JPEG pictures and a screen size.');
  return { streamId: 1, deviceId: EMULATOR, codec: 'mjpeg', width, height, pointWidth, pointHeight,
    orientation: orientation(row.orientation), capabilities };
}

// Names accepted by press_key. The page normally sends the HID usage directly.
function chord(usage: number, modifiers: number) {
  const special: Record<number, string> = {
    40: 'return', 41: 'escape', 42: 'backspace', 43: 'tab', 44: 'space',
    45: '-', 46: '=', 47: '[', 48: ']', 49: '\\', 51: ';', 52: "'", 53: '`', 54: ',', 55: '.', 56: '/',
    74: 'home', 75: 'pageup', 76: 'forwarddelete', 77: 'end', 78: 'pagedown',
    79: 'right', 80: 'left', 81: 'down', 82: 'up', 88: 'return',
  };
  const key = special[usage] ?? 'abcdefghijklmnopqrstuvwxyz1234567890'[usage - 4];
  if (!key) return;
  return [...['shift', 'control', 'option', 'command'].filter((_, i) => modifiers & (1 << i)), key].join('+');
}

type Finger = { finger: number; x: number; y: number; phase: 'began' | 'moved' | 'ended' | 'cancelled' };
type Input = { deviceId: string } & (
  { type: 'touches'; touches: Finger[] } | { type: 'key'; usage: number; modifiers: number } |
  { type: 'button'; button: string } | { type: 'text'; text: string } |
  { type: 'setOrientation'; orientation: Orientation }
);

export function screenInput(message: unknown) {
  const input = message as Input | { type: 'requestKeyframe'; streamId: number };
  if (input.type === 'requestKeyframe') return input.streamId === 1 ? { type: 'keyframe' } : undefined;
  if (input.deviceId !== EMULATOR) return;
  switch (input.type) {
    case 'touches': {
      const phases = { began: 'begin', moved: 'move', ended: 'end', cancelled: 'end' };
      return { type: 'touch', touches: input.touches.map(({ finger, phase, x, y }) =>
        ({ finger, phase: phases[phase], x, y })) };
    }
    case 'key': {
      const key = chord(input.usage, input.modifiers);
      if (key) return { type: 'key', key };
      return;
    }
    case 'text': return { type: 'text', text: input.text };
    case 'button': {
      const button = ({ home: 'home', back: 'back', appSwitcher: 'app_switcher', lock: 'lock',
        volumeUp: 'volume_up', volumeDown: 'volume_down' } as Record<string, string>)[input.button];
      if (button) return { type: 'button', button };
      return;
    }
    case 'setOrientation': return { type: 'orientation',
      orientation: Object.keys(turns).find(name => turns[name as keyof typeof turns] === input.orientation) };
  }
}

interface Receiver {
  ready(): void;
  notice(name: string, value: unknown): void;
  frame(picture: VideoFrameMessage): void;
  ended(message: string): void;
}

export class BookedScreen {
  #socket: WebSocket;
  #receiver: Receiver;
  #info?: StreamInfo;
  #seq = 0;
  #closed = false;
  #listening = false;
  #waiting?: VideoFrameMessage;

  constructor(path: string, receiver: Receiver) {
    this.#receiver = receiver;
    const socket = this.#socket = new WebSocket(path);
    socket.binaryType = 'arraybuffer';
    // The hub applies the worker's cold-start budget and booking expiry. A local timer
    // based on when the page opened would end a slow boot before the worker answered.
    socket.onmessage = ({ data }) => {
      try {
        if (typeof data === 'string') this.#report(data);
        else if (this.#info) {
          const frame = picture(data);
          if (this.#listening) receiver.frame(frame);
          else this.#waiting = frame;
        } else throw Error('Missing screen format.');
      } catch { this.#end('Unexpected emulator screen message.'); }
    };
    socket.onerror = socket.onclose = () => this.#end('Disconnected. Check the booking before trying again.');
  }

  #report(text: string) {
    const report = JSON.parse(text);
    const target = this.#receiver;
    if (report.type === 'ended') return this.#end(report.message || 'The booking ended.');
    if (report.type === 'refused' && !this.#info) return this.#end(report.message || 'Could not start the emulator.');
    if (report.type === 'hello' && !this.#info && report.version === 1) {
      const features = new Set<string>(report.features);
      this.#info = format(report, {
        touch: features.has('touch'), multiTouch: report.fingers > 1,
        buttons: features.has('button'), keyboard: features.has('key'), rotation: features.has('orientation'),
      });
      return target.ready();
    }
    if (!this.#info) throw Error('Missing screen hello.');
    if (report.type === 'format') {
      this.#info = format(report, this.#info.capabilities);
      // A queued JPEG belongs to the old screen. A late listener can ask for a fresh one.
      this.#waiting = undefined;
      target.notice('streamFormat', { info: this.#info });
    } else if (report.type === 'orientation') {
      const turn = orientation(report.orientation);
      if (turn !== this.#info.orientation) this.#waiting = undefined;
      this.#info = { ...this.#info, orientation: turn };
      target.notice('orientationChanged', { streamId: 1, orientation: this.#info.orientation });
    } else if (report.type === 'refused') {
      target.notice('inputRefused', { deviceId: EMULATOR, message: report.message || 'Input refused.' });
    }
  }

  listen(deviceId: string, accept: (info: StreamInfo) => boolean) {
    if (!this.#info || deviceId !== EMULATOR || this.#closed || !accept(this.#info))
      throw Error('This booking cannot show that device.');
    this.#listening = true;
    if (this.#waiting) {
      this.#receiver.frame(this.#waiting);
      this.#waiting = undefined;
    } else this.send({ type: 'requestKeyframe', streamId: 1 });
  }

  send(message: unknown) {
    if (this.#closed || !this.#info || this.#socket.readyState !== WebSocket.OPEN) return false;
    const input = screenInput(message);
    if (!input) return false;
    if (this.#socket.bufferedAmount > 65536) {
      this.#end('The connection fell behind. Input stopped.');
      return false;
    }
    const json = JSON.stringify({ ...input, seq: ++this.#seq });
    if (new TextEncoder().encode(json).length > 16384) {
      this.#receiver.notice('inputRefused', { deviceId: EMULATOR, message: 'Send less text at once.' });
      return false;
    }
    this.#socket.send(json);
    return true;
  }

  #end(message: string) {
    if (this.#closed) return;
    this.close();
    this.#receiver.ended(message);
  }

  close() {
    this.#closed = true;
    this.#waiting = undefined;
    this.#socket.onmessage = this.#socket.onclose = this.#socket.onerror = null;
    this.#socket.close();
  }
}
