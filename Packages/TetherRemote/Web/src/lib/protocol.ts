// The remote-control protocol, compiled from Rust (Core/crates/tether-remote-wasm) to
// WebAssembly by Scripts/build-remote-core.sh into ../pkg. The same code runs in the iPhone and
// iPad app, so pairing, encryption, messages, clock and feedback behave identically here.

import init, * as wasm from '../pkg/tether_remote_wasm.js';
import type { Protocol } from '../types.ts';

let loaded: Promise<Protocol> | null = null;

/** Loads the WebAssembly module once. */
export function loadProtocol(): Promise<Protocol> {
  loaded ??= init({ module_or_path: new URL('../pkg/tether_remote_wasm_bg.wasm', import.meta.url) })
    .then(() => wasm as unknown as Protocol);
  return loaded;
}

/** Keep the optional H.264 module on the host side of the demo build boundary. */
export function createSoftwareVideoWorker(): Worker {
  return new Worker(new URL('./softwareVideo.worker.ts', import.meta.url), { type: 'module' });
}

/**
 * The page's clock in microseconds, for pings and latency. Only differences matter: the host's
 * clock is related to it by the pings.
 */
export function nowUs(): number {
  return Math.round((performance.timeOrigin + performance.now()) * 1000);
}
