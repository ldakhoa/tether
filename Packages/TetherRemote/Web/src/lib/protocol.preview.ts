// Same browser client and geometry as Live, with a host backed by the installed build.
import type { Protocol } from '../types.ts';
import { protocolFor } from '../demo/localProtocol.ts';

export { createSoftwareVideoWorker, nowUs } from '../demo/localProtocol.ts';

let loaded: Promise<Protocol> | null = null;

export function loadProtocol() {
  return loaded ??= import('../preview/host.ts').then(({ startHost }) => protocolFor(startHost()));
}
