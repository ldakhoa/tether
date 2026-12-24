// Watch a device you hold and touch it: books a device that offers its screen, counts the pictures
// for a few seconds, taps the middle of the screen once and gives the device back.
//
//   TETHER_HUB_URL=https://fleet.example.com TETHER_HUB_API_TOKEN=… \
//     node Fleet/Client/examples/screen.mjs [seconds] [--jpeg]
//
// Node 22.18 or newer, no packages. Every message is described in docs/fleet-api.md, "The messages
// of a screen socket".
import { attach } from '../device.ts';
import { bookingId, CLIENT, fleetClient } from '../fleet.ts';

const { TETHER_HUB_URL: origin, TETHER_HUB_API_TOKEN: token } = process.env;
const jpeg = process.argv.includes('--jpeg');
const seconds = Number(process.argv.slice(2).find(one => !one.startsWith('--')) ?? 5);
if (!origin || !token || !(seconds > 0 && seconds <= 60)) {
  console.error('Set TETHER_HUB_URL and TETHER_HUB_API_TOKEN, and give at most 60 seconds.');
  process.exit(2);
}

/** The header of a picture; its data starts at byte 16. */
function picture(message) {
  const view = new DataView(message);
  return {
    kind: view.getUint8(1) === 2 ? 'jpeg' : 'h264',
    key: (view.getUint8(2) & 1) === 1,
    number: view.getUint32(4),
    micros: view.getBigUint64(8),
    data: new Uint8Array(message, 16),
  };
}

const fleet = fleetClient(origin, token);
const id = bookingId();
let device;
let socket;
try {
  let booking = await fleet.create(id, { match: { capabilities: 'screen' }, leaseSeconds: 300, waitSeconds: 30 });
  while (booking.status === 'pending') booking = await fleet.waitForBooking(id, 5);
  if (booking.status !== 'reserved') throw new Error('The booking ended ' + booking.status + '.');
  device = await attach(origin, token, id, booking);
  // A device that is shut down has no screen. One that runs already answers at once.
  const boot = await device.call('boot_device');
  if (boot.status !== 'done') throw new Error(boot.message ?? 'The device did not start.');

  const url = new URL('/api/v1/bookings/' + id + '/screen' + (jpeg ? '?codec=jpeg&fps=5' : ''), origin);
  url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
  socket = new WebSocket(url, { headers: { authorization: 'Bearer ' + token, 'x-tether-client': CLIENT } });
  socket.binaryType = 'arraybuffer';

  const seen = { pictures: 0, keys: 0, bytes: 0, missed: 0 };
  let last = null;
  let seq = 0;
  const waiting = new Map(); // seq → what to do with its answer
  let opened;
  const hello = new Promise(resolve => { opened = resolve; });
  const ended = new Promise((_, reject) => {
    socket.addEventListener('close', () => reject(new Error('The screen socket closed.')));
    socket.addEventListener('error', () => reject(new Error('The hub did not open the screen.')));
    socket.addEventListener('message', ({ data }) => {
      if (typeof data !== 'string') {
        const { key, number, data: bytes } = picture(data);
        seen.pictures += 1;
        seen.keys += key ? 1 : 0;
        seen.bytes += bytes.length;
        // A gap is what the hub and the Mac dropped because this program was slow.
        if (last !== null) seen.missed += (number - last - 1) >>> 0;
        last = number;
        return;
      }
      const message = JSON.parse(data);
      if (message.type === 'hello') opened(message);
      else if (message.type === 'accepted' || message.type === 'refused') {
        waiting.get(message.seq)?.(message);
        waiting.delete(message.seq);
      } else if (message.type === 'ended') reject(new Error(message.message));
    });
  });
  ended.catch(() => undefined); // it is awaited below, together with what it interrupts

  /** Sends one input and gives back its answer, `accepted` or `refused`. */
  const send = input => Promise.race([ended, new Promise(resolve => {
    seq += 1;
    waiting.set(seq, resolve);
    socket.send(JSON.stringify({ ...input, seq }));
  })]);
  const pause = ms => Promise.race([ended, new Promise(resolve => { setTimeout(resolve, ms); })]);

  const screen = await Promise.race([ended, hello]);
  console.log(`${screen.codec}, ${screen.width} × ${screen.height} pixels, ${screen.orientation}`);

  await pause(seconds * 500);
  const middle = { finger: 0, x: 0.5, y: 0.5 };
  const down = await send({ type: 'touch', touches: [{ ...middle, phase: 'begin' }] });
  if (down.type === 'accepted') {
    await pause(60);
    await send({ type: 'touch', touches: [{ ...middle, phase: 'end' }] });
    console.log('Tapped the middle of the screen.');
  } else {
    console.log(`The tap was refused (${down.code}): ${down.message}`);
  }
  await pause(seconds * 500);

  console.log(`${seen.pictures} pictures, ${seen.keys} of them key pictures, ${seen.missed} missed, ${Math.round(seen.bytes / 1024)} KiB`);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
} finally {
  socket?.close();
  await device?.close();
  await fleet.cancel(id).catch(() => undefined);
}
