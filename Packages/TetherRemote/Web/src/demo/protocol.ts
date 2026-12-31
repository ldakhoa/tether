// The demo build's `lib/protocol.ts`. The Vite demo build puts this module in place of the real
// one (see `vite.config.ts`), so the page runs unchanged against the in-page demo host: the same
// exports, with the WebAssembly protocol left out. The geometry is `geometry.ts`, a TypeScript
// copy of the Rust functions that `Tests/Web/web-demo.test.ts` checks against the WebAssembly
// module; the client is `client.ts`, which hands messages to the host as plain objects.

import type { Protocol } from '../types.ts';
import { protocolFor } from './localProtocol.ts';

export { createSoftwareVideoWorker, nowUs } from './localProtocol.ts';

let loaded: Promise<Protocol> | null = null;

/** Loads the demo host (its own chunk) and returns the protocol functions the page uses. */
export function loadProtocol(): Promise<Protocol> {
  return loaded ??= import('./start.ts').then(({ startHost }) => protocolFor(startHost()));
}
