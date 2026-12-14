// Entry point of the demo build of the browser page (`npm run build:demo`): the page itself, after
// `boot.ts`. The demo host loads with the protocol, in its own chunk (see `protocol.ts`).

import './boot.ts';
import '../main.tsx';
