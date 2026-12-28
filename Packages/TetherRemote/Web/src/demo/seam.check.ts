// A compile-time check, run by `pnpm run typecheck`: the demo's stand-ins for the page's protocol
// and transport modules have exactly the exports of the modules they replace in the demo build.

import type * as RealProtocol from '../lib/protocol.ts';
import type * as RealTransport from '../lib/transport.ts';
import type * as DemoProtocol from './protocol.ts';
import type * as DemoTransport from './transport.ts';

type Same<A, B> = [A] extends [B] ? ([B] extends [A] ? true : false) : false;

export const seamMatches: [
  Same<typeof RealProtocol, typeof DemoProtocol>,
  Same<typeof RealTransport, typeof DemoTransport>,
  Same<RealTransport.HostConfig, DemoTransport.HostConfig>,
] = [true, true, true];
