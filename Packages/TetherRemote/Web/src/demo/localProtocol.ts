import type { Protocol, WasmClient } from '../types.ts';
import { DemoClient, type DemoHostLike } from './client.ts';
import {
  normalizeCode, quarterTurns, rotatedLeft, rotatedRight, uprightSize, viewToNative,
} from './geometry.ts';

/** Both browser-only builds feed Tether's ordinary Connection with in-page messages. */
export function protocolFor(host: DemoHostLike): Protocol {
  const client = (pairing: boolean): WasmClient => new DemoClient(host, pairing);
  return {
    Client: {
      pair: () => client(true),
      connect: () => client(false),
    },
    protocolVersion: () => host.version,
    generateIdentity: () => ({
      clientId: crypto.randomUUID(),
      privateKey: new Uint8Array(32),
      publicKey: new Uint8Array(32),
    }),
    // The page shows a fingerprint of the host's key on its pairing screens.
    fingerprint: (publicKey) => Array.from(publicKey.slice(0, 8), (byte) => byte.toString(16).padStart(2, '0'))
      .join('').toUpperCase().replace(/(.{4})(?!$)/g, '$1 '),
    normalizeCode: (code) => normalizeCode(code),
    quarterTurns,
    rotatedLeft,
    rotatedRight,
    uprightSize,
    viewToNative,
    // The demo sends JPEG pictures only, which need no decoder configuration.
    decoderConfig: () => undefined,
  };
}

export function createSoftwareVideoWorker(): Worker {
  throw new Error('The demo sends JPEG pictures only.');
}

/**
 * The page's clock in microseconds, for pings and latency. Only differences matter: the host's
 * clock is related to it by the pings.
 */
export function nowUs(): number {
  return Math.round((performance.timeOrigin + performance.now()) * 1000);
}
