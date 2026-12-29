import { useLayoutEffect, useState } from 'react';
import { ManualCapture, sameTarget } from '../lib/manualCapture.ts';
import type { ActiveCapture } from '../lib/manualCapture.ts';

export function useManualCapture(member: string | undefined, device: string | undefined,
  session: string | undefined, offline: boolean, eligible: () => boolean) {
  const [capture] = useState(() => new ManualCapture());
  const [active, setActive] = useState<ActiveCapture | null>(null);
  const path = location.pathname;
  useLayoutEffect(() => capture.watch({ path, member, device, session }, offline, eligible, setActive),
    [capture, path, member, device, session, offline, eligible]);
  return active && !offline && sameTarget(active.draft.target, { path, member, device, session }) ? active : null;
}
