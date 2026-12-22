// The demo build's `lib/protocol.ts`. The Vite demo build puts this module in place of the real
// one (see `vite.config.ts`), so the page runs unchanged against the in-page demo host: the same
// exports, with the WebAssembly protocol left out. The geometry is `geometry.ts`, a TypeScript
// copy of the Rust functions that `Tests/Web/web-demo.test.ts` checks against the WebAssembly
// module; the client is `client.ts`, which hands messages to the host as plain objects.

import type { Protocol, WasmClient } from '../types.ts';
import { DemoClient } from './client.ts';
import {
  normalizeCode, quarterTurns, rotatedLeft, rotatedRight, uprightSize, viewToNative,
} from './geometry.ts';

let loaded: Promise<Protocol> | null = null;

/** Loads the demo host (its own chunk) and returns the protocol functions the page uses. */
export function loadProtocol(): Promise<Protocol> {
  loaded ??= import('./start.ts').then(({ startHost }) => {
    const host = startHost();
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
  });
  return loaded;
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
