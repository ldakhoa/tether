// A client of the lease channel without any package: claims a device, opens the channel, opens a
// `forward` rule for a port of the device, sends some text through it and prints what comes back.
// The protocol is described in docs/fleet-lease-channel.md.
//
//   TETHER_HUB_URL=https://fleet.example.com TETHER_HUB_API_TOKEN=... \
//     node lease-channel.mjs <sessionId> <device port> <text>
//
// Needs Node.js 18 or later. The hold ends when the program does.

import crypto from "node:crypto";
import http from "node:http";
import https from "node:https";

const [sessionId, portText, text] = process.argv.slice(2);
const hub = process.env.TETHER_HUB_URL;
const token = process.env.TETHER_HUB_API_TOKEN;
if (!sessionId || !portText || text === undefined || !hub || !token) {
  console.error(
    "usage: TETHER_HUB_URL=... TETHER_HUB_API_TOKEN=... node lease-channel.mjs <sessionId> <port> <text>",
  );
  process.exit(2);
}
const port = Number(portText);
setTimeout(() => fail("Nothing answered in time."), 30_000).unref();

function fail(message) {
  console.error(message);
  process.exit(1);
}

/** Bytes that arrive, read in exact pieces. */
class Reader {
  #chunks = [];
  #length = 0;
  #ended = false;
  #wake = () => {};

  push(chunk) {
    this.#chunks.push(chunk);
    this.#length += chunk.length;
    this.#wake();
  }

  end() {
    this.#ended = true;
    this.#wake();
  }

  async #wait() {
    await new Promise((resolve) => (this.#wake = resolve));
  }

  #take(count) {
    const all = Buffer.concat(this.#chunks);
    this.#chunks = [all.subarray(count)];
    this.#length -= count;
    return all.subarray(0, count);
  }

  /** Exactly `count` bytes. */
  async exact(count) {
    while (this.#length < count) {
      if (this.#ended) throw new Error("The stream ended early.");
      await this.#wait();
    }
    return this.#take(count);
  }

  /** Everything up to the end. */
  async rest() {
    while (!this.#ended) await this.#wait();
    return this.#take(this.#length);
  }

  /** A big-endian u32 length and that many bytes of JSON. */
  async json() {
    const length = (await this.exact(4)).readUInt32BE();
    return JSON.parse((await this.exact(length)).toString());
  }
}

function framed(value) {
  const data = Buffer.from(JSON.stringify(value));
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  return Buffer.concat([length, data]);
}

function request(path, headers) {
  const url = new URL(path, hub);
  const client = url.protocol === "https:" ? https : http;
  return client.request(url, {
    headers: { authorization: `Bearer ${token}`, ...headers },
  });
}

function list() {
  return new Promise((resolve, reject) => {
    const get = request("/api/v1/devices", {});
    get.on("error", reject);
    get.on("response", (response) => {
      const chunks = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () => {
        const body = Buffer.concat(chunks).toString();
        if (response.statusCode !== 200) reject(new Error(body));
        else resolve(JSON.parse(body).items);
      });
    });
    get.end();
  });
}

/** A WebSocket as one byte stream each way. */
function webSocket(path, headers = {}) {
  return new Promise((resolve, reject) => {
    const upgrade = request(path, {
      connection: "Upgrade",
      upgrade: "websocket",
      "sec-websocket-version": "13",
      "sec-websocket-key": crypto.randomBytes(16).toString("base64"),
      ...headers,
    });
    upgrade.on("error", reject);
    upgrade.on("response", (response) => {
      const chunks = [];
      response.on("data", (chunk) => chunks.push(chunk));
      response.on("end", () =>
        reject(new Error(`${response.statusCode}: ${Buffer.concat(chunks)}`)),
      );
    });
    upgrade.on("upgrade", (_response, socket, head) => {
      const reader = new Reader();
      // One WebSocket frame of ours: masked, with the shortest length.
      const frame = (opcode, payload) => {
        const length = payload.length;
        const bytes = length < 126 ? 0 : length < 65536 ? 2 : 8;
        const header = Buffer.alloc(2 + bytes + 4);
        header[0] = 0x80 | opcode;
        header[1] = 0x80 | (bytes === 0 ? length : bytes === 2 ? 126 : 127);
        if (bytes === 2) header.writeUInt16BE(length, 2);
        if (bytes === 8) header.writeBigUInt64BE(BigInt(length), 2);
        const mask = crypto.randomBytes(4);
        mask.copy(header, 2 + bytes);
        const masked = Buffer.from(payload);
        for (let index = 0; index < masked.length; index++) masked[index] ^= mask[index % 4];
        socket.write(Buffer.concat([header, masked]));
      };
      let buffered = head;
      const read = () => {
        for (;;) {
          if (buffered.length < 2) return;
          const opcode = buffered[0] & 0x0f;
          let length = buffered[1] & 0x7f;
          let start = 2;
          if (length === 126) {
            if (buffered.length < 4) return;
            length = buffered.readUInt16BE(2);
            start = 4;
          } else if (length === 127) {
            if (buffered.length < 10) return;
            length = Number(buffered.readBigUInt64BE(2));
            start = 10;
          }
          if (buffered.length < start + length) return;
          const payload = buffered.subarray(start, start + length);
          buffered = buffered.subarray(start + length);
          if (opcode === 0x9) frame(0xa, payload);
          else if (opcode === 0x8) reader.end();
          else if (opcode === 0x2 || opcode === 0x0) {
            if (length === 0) reader.end();
            else reader.push(payload);
          }
        }
      };
      socket.on("data", (chunk) => {
        buffered = Buffer.concat([buffered, chunk]);
        read();
      });
      socket.on("error", () => reader.end());
      socket.on("close", () => reader.end());
      read();
      resolve({
        reader,
        /** Messages of at most 64 KiB. */
        write(data) {
          for (let at = 0; at < data.length; at += 65536) {
            frame(0x2, data.subarray(at, at + 65536));
          }
        },
        close() {
          frame(0x2, Buffer.alloc(0));
          frame(0x8, Buffer.alloc(0));
          socket.end();
          // The hub closes the connection next; do not wait long for one that does not.
          setTimeout(() => socket.destroy(), 1000).unref();
        },
      });
    });
    upgrade.end();
  });
}

// yamux, as far as a client that opens its own streams needs it.
const DATA = 0;
const WINDOW_UPDATE = 1;
const PING = 2;
const GO_AWAY = 3;
const SYN = 1;
const ACK = 2;
const FIN = 4;
const RST = 8;
const WINDOW = 256 * 1024;

function multiplexer(socket) {
  const streams = new Map();
  let next = 1;

  const send = (type, flags, id, length, body = Buffer.alloc(0)) => {
    const header = Buffer.alloc(12);
    header.writeUInt8(0, 0);
    header.writeUInt8(type, 1);
    header.writeUInt16BE(flags, 2);
    header.writeUInt32BE(id, 4);
    header.writeUInt32BE(length, 8);
    socket.write(Buffer.concat([header, body]));
  };

  (async () => {
    for (;;) {
      const header = await socket.reader.exact(12);
      const type = header.readUInt8(1);
      const flags = header.readUInt16BE(2);
      const id = header.readUInt32BE(4);
      const length = header.readUInt32BE(8);
      if (type === PING) {
        if (!(flags & ACK)) send(PING, ACK, 0, length);
        continue;
      }
      if (type === GO_AWAY) break;
      const body = type === DATA ? await socket.reader.exact(length) : Buffer.alloc(0);
      const stream = streams.get(id);
      if (!stream) {
        // The Mac opens streams only for reversed ports, which this client does not ask for.
        if (flags & SYN) send(WINDOW_UPDATE, RST, id, 0);
        continue;
      }
      if (type === WINDOW_UPDATE) stream.granted(length);
      else if (body.length) stream.received(body);
      if (flags & (FIN | RST)) stream.reader.end();
    }
    for (const stream of streams.values()) stream.reader.end();
  })().catch(() => {
    for (const stream of streams.values()) stream.reader.end();
  });

  return function open() {
    const id = next;
    next += 2;
    const reader = new Reader();
    let window = WINDOW;
    let unacknowledged = 0;
    let wake = () => {};
    const stream = {
      reader,
      granted(bytes) {
        window += bytes;
        wake();
      },
      received(body) {
        reader.push(body);
        // Grant what arrived once half the window is used. This client reads everything it
        // asks for, so what arrived is what was taken.
        unacknowledged += body.length;
        if (unacknowledged >= WINDOW / 2) {
          send(WINDOW_UPDATE, 0, id, unacknowledged);
          unacknowledged = 0;
        }
      },
      async write(data) {
        while (data.length) {
          while (window === 0) await new Promise((resolve) => (wake = resolve));
          const part = data.subarray(0, Math.min(window, 16384));
          window -= part.length;
          send(DATA, 0, id, part.length, part);
          data = data.subarray(part.length);
        }
      },
      end() {
        send(DATA, FIN, id, 0);
      },
    };
    streams.set(id, stream);
    send(WINDOW_UPDATE, SYN, id, 0);
    return stream;
  };
}

/** Opens a stream, sends its request and returns it with the first answer. */
async function ask(open, head) {
  const stream = open();
  await stream.write(framed(head));
  const answer = await stream.reader.json();
  if (answer.code !== "ok") throw new Error(`${answer.code}: ${answer.message}`);
  return stream;
}

async function main() {
  const device = (await list()).find((item) => item.sessionId === sessionId);
  if (!device) throw new Error("The hub lists no device with this sessionId.");
  const claim = await webSocket(
    `/api/v1/devices/${encodeURIComponent(sessionId)}?revision=${encodeURIComponent(device.revision)}`,
  );
  for (;;) {
    const reply = await claim.reader.json();
    if (reply.status === "ready") break;
    if (reply.status !== "waiting") throw new Error(reply.message ?? reply.status);
  }
  claim.write(framed({ tool: "lease_channel", arguments: {} }));
  const reply = await claim.reader.json();
  if (reply.status !== "done") throw new Error(reply.message ?? reply.status);
  const grant = JSON.parse(reply.text);
  if (!grant.allow.includes("ports")) throw new Error("This hold does not allow ports.");

  const channel = await webSocket("/api/v1/lease/channel", { "tether-lease-key": grant.key });
  const open = multiplexer(channel);
  const rule = await ask(open, { op: "forward", port });
  const connection = await ask(open, { op: "connect", port });
  await connection.write(Buffer.from(text));
  connection.end();
  process.stdout.write(await connection.reader.rest());
  // Ending the rule's stream removes the rule; the Mac answers once it is gone.
  rule.end();
  const gone = await rule.reader.json();
  if (gone.code !== "ok") throw new Error(`${gone.code}: ${gone.message}`);
  channel.close();
  claim.close();
}

main().catch((error) => fail(error.message));
