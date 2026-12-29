// Loopback fixtures use the same length-prefixed device requests in both clients.
import { createHash } from 'node:crypto';
import type { IncomingMessage } from 'node:http';
import type { Duplex } from 'node:stream';

// A WebSocket frame from the hub: binary, unmasked.
export function wsFrame(payload: Uint8Array): Buffer {
  const head = payload.length < 126 ? Buffer.from([0x82, payload.length])
    : payload.length < 65536 ? Buffer.from([0x82, 126, payload.length >> 8, payload.length & 255])
      : (() => { const b = Buffer.alloc(10); b[0] = 0x82; b[1] = 127; b.writeBigUInt64BE(BigInt(payload.length), 2); return b; })();
  return Buffer.concat([head, payload]);
}

export function message(value: unknown): Buffer {
  const body = Buffer.from(JSON.stringify(value));
  const length = Buffer.alloc(4);
  length.writeUInt32BE(body.length);
  return Buffer.concat([length, body]);
}

export function acceptAgent(req: IncomingMessage, socket: Duplex) {
  const accept = createHash('sha1').update(req.headers['sec-websocket-key'] + '258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest('base64');
  socket.write('HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ' + accept + '\r\n\r\n');
  socket.on('error', () => undefined);
}

export type Request = { tool: string; arguments: Record<string, unknown> };

export function readRequests(socket: Duplex, receive: (request: Request) => void) {
  let input = Buffer.alloc(0);
  let stream = Buffer.alloc(0);
  socket.on('data', (chunk: Buffer) => {
    input = Buffer.concat([input, chunk]);
    while (input.length >= 6) {
      const opcode = input[0] & 15;
      let length = input[1] & 127;
      let offset = 2;
      if (length === 126) { length = input.readUInt16BE(2); offset = 4; }
      else if (length === 127) {
        if (input.length < 10) return;
        length = Number(input.readBigUInt64BE(2));
        offset = 10;
      }
      if (input.length < offset + 4 + length) return;
      const mask = input.subarray(offset, offset + 4);
      const payload = Buffer.from(input.subarray(offset + 4, offset + 4 + length).map((b, i) => b ^ mask[i % 4]));
      input = input.subarray(offset + 4 + length);
      if (opcode === 8) return socket.end();
      if (opcode !== 2) continue;
      stream = Buffer.concat([stream, payload]);
      while (stream.length >= 4 && stream.length >= 4 + stream.readUInt32BE(0)) {
        const size = stream.readUInt32BE(0);
        const request = JSON.parse(stream.subarray(4, 4 + size).toString());
        stream = stream.subarray(4 + size);
        receive(request);
        if (socket.destroyed || socket.writableEnded) return;
      }
    }
  });
}
