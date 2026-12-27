import { segment } from './hubRequest.ts';
import type { Receipt } from './newBooking.ts';

export function screenPath(id: string, token: string, row: Receipt) {
  if (!row.browserScreen || row.status !== 'reserved' || row.handover || row.retention === 'none'
    || !row.sessionId || !row.revision) return;
  const query = new URLSearchParams({ sessionId: row.sessionId, revision: row.revision });
  return '/api/account/bookings/' + segment(id) + '/' + segment(token) + '/screen?' + query;
}

export function position(box: DOMRectReadOnly, x: number, y: number, turns = 0) {
  const clip = (v: number) => Math.min(1, Math.max(0, v));
  const u = clip((x - box.left) / box.width), v = clip((y - box.top) / box.height);
  if (turns === -1) return { x: 1 - v, y: u };
  if (turns === 1) return { x: v, y: 1 - u };
  if (turns === 2) return { x: 1 - u, y: 1 - v };
  return { x: u, y: v };
}

export function jpeg(frame: ArrayBuffer) {
  const bytes = new Uint8Array(frame);
  if (bytes.length <= 16 || bytes[0] !== 1 || bytes[1] !== 2 || bytes[16] !== 0xff || bytes[17] !== 0xd8)
    throw Error('Unexpected screen picture.');
  return new Blob([bytes.subarray(16)], { type: 'image/jpeg' });
}

// One decode and the most recent waiting frame. Ignore a late result after disconnect.
export function display(canvas: HTMLCanvasElement, path: string, status: (message: string) => void) {
  const socket = new WebSocket(path);
  socket.binaryType = 'arraybuffer';
  let closed = false, live = false, decoding = false, seq = 0;
  let turns = 0, paintedTurns = 0;
  let pending: Blob | undefined;
  let finger: number | undefined;
  const timer = window.setTimeout(() => stop('The emulator did not send a picture in time.'), 180000);
  function stop(message = '') {
    if (closed) return;
    closed = true;
    clearTimeout(timer);
    socket.onmessage = socket.onerror = socket.onclose = null;
    socket.close();
    pending = undefined;
    canvas.width = canvas.height = 1;
    if (message) status(message);
  }
  async function paint() {
    if (decoding) return;
    decoding = true;
    try {
      while (pending && !closed) {
        const next = pending;
        pending = undefined;
        const bitmap = await createImageBitmap(next);
        try {
          if (closed) return;
          const sideways = Math.abs(turns) === 1;
          const width = sideways ? bitmap.height : bitmap.width;
          const height = sideways ? bitmap.width : bitmap.height;
          if (canvas.width !== width || canvas.height !== height) {
            canvas.width = width;
            canvas.height = height;
          }
          const context = canvas.getContext('2d')!;
          context.save();
          context.translate(width / 2, height / 2);
          context.rotate(turns * Math.PI / 2);
          context.drawImage(bitmap, -bitmap.width / 2, -bitmap.height / 2);
          context.restore();
          paintedTurns = turns;
          if (!live) {
            clearTimeout(timer);
            live = true;
            status('');
          }
        } finally { bitmap.close(); }
      }
    } catch { stop('Could not display the emulator screen.'); }
    finally { decoding = false; }
  }
  socket.onmessage = ({ data }) => {
    try {
      if (typeof data === 'string') {
        const reply = JSON.parse(data);
        if (['hello', 'format', 'orientation'].includes(reply.type)) {
          turns = reply.orientation === 'landscape_left' ? -1 : reply.orientation === 'landscape_right' ? 1
            : reply.orientation === 'portrait_upside_down' ? 2 : 0;
        }
        if (reply.type === 'ended') stop(reply.message || 'The booking ended.');
        if (reply.type === 'refused') status(reply.message || 'Input refused.');
      } else {
        pending = jpeg(data);
        void paint();
      }
    } catch { stop('Unexpected screen message.'); }
  };
  socket.onerror = socket.onclose = () => stop('Disconnected. Check the booking before trying again.');
  function send(input: object) {
    if (!live || closed || socket.readyState !== WebSocket.OPEN) return;
    if (socket.bufferedAmount > 65536) return stop('The connection fell behind. Input stopped.');
    socket.send(JSON.stringify({ ...input, seq: ++seq }));
  }
  function touch(event: PointerEvent, phase: 'begin' | 'move' | 'end') {
    if (event.pointerId !== finger) return;
    const point = position(canvas.getBoundingClientRect(), event.clientX, event.clientY, paintedTurns);
    send({ type: 'touch', touches: [{ finger: 0, phase, ...point }] });
    if (phase === 'end') finger = undefined;
  }
  canvas.onpointerdown = event => {
    if (!live || closed || event.button !== 0 || finger != null) return;
    canvas.setPointerCapture(event.pointerId);
    finger = event.pointerId;
    touch(event, 'begin');
  };
  canvas.onpointermove = event => touch(event, 'move');
  canvas.onpointerup = event => touch(event, 'end');
  canvas.onpointercancel = canvas.onlostpointercapture = event => {
    if (finger === event.pointerId) stop('Touch interrupted. The connection closed.');
  };
  const leave = () => stop('The screen closed.');
  window.addEventListener('pagehide', leave);
  return {
    send,
    close() {
      window.removeEventListener('pagehide', leave);
      canvas.onpointerdown = canvas.onpointermove = canvas.onpointerup = null;
      canvas.onpointercancel = canvas.onlostpointercapture = null;
      stop();
    },
  };
}
