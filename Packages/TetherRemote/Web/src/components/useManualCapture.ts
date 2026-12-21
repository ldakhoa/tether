import { useLayoutEffect, useRef, useState } from 'react';
import { FlowCapture } from '../lib/flowCapture.ts';
import { hostAction } from '../lib/fleetIntent.ts';

type Draft = { id: number; key: string; context: string; capture: FlowCapture; expires: number };
type Active = { draft: Draft; check: () => Promise<boolean>; valid: () => boolean; close: () => void };

export function useManualCapture(member: string | undefined, device: string | undefined,
  session: string | undefined, offline: boolean, eligible: () => boolean) {
  const sequence = useRef(0);
  const draft = useRef<Draft | null>(null);
  const [active, setActive] = useState<Active | null>(null);
  const key = member && device && session ? JSON.stringify([location.pathname, member, device, session]) : null;
  useLayoutEffect(() => {
    setActive(null);
    if (offline && draft.current) {
      const held = draft.current;
      if (!held.expires) held.expires = Date.now() + 30_000;
      const timer = setTimeout(() => { draft.current = null; }, Math.max(0, held.expires - Date.now()));
      return () => clearTimeout(timer);
    }
    if (draft.current?.key !== key) draft.current = null;
    if (!key) return;
    const expired = draft.current?.expires;
    const timeout = expired ? setTimeout(() => {
      if (draft.current?.expires === expired) draft.current = null;
    }, Math.max(0, expired - Date.now())) : undefined;
    const controller = new AbortController();
    let dismissed = false;
    let pending: Promise<boolean> | undefined;
    function discard() {
      draft.current = null;
      setActive(null);
    }
    async function validate() {
      const previous = draft.current;
      try {
        if (!eligible()) throw new Error();
        const result = await hostAction('capture', { member, device, session },
          AbortSignal.any([controller.signal, AbortSignal.timeout(6000)]));
        if (controller.signal.aborted) return false;
        if (!eligible() || result.enabled !== true || typeof result.context !== 'string' || !result.context) {
          discard();
          dismissed = false;
          return false;
        }
        if (dismissed) return false;
        if (previous && draft.current === previous && previous.context === result.context && (!previous.expires || previous.expires > Date.now())) {
          previous.expires = 0;
          if (!controller.signal.aborted) reveal(previous);
          return true;
        }
        // A new grant starts empty. Never carry an editor action across grants.
        draft.current = { id: ++sequence.current, key: key!, context: result.context, capture: new FlowCapture(true), expires: 0 };
        reveal(draft.current);
      } catch {
        if (!controller.signal.aborted) discard();
      }
      return false;
    }
    function check() {
      return pending ??= validate().finally(() => { pending = undefined; });
    }
    function reveal(value: Draft) {
      setActive(old => old?.draft === value ? old : {
        draft: value, valid: () => !controller.signal.aborted && draft.current === value && eligible(),
        check: async () => !controller.signal.aborted && await check() && !controller.signal.aborted && draft.current === value && eligible(),
        close: () => { dismissed = true; discard(); },
      });
    }
    void check();
    const interval = setInterval(check, 3000);
    return () => { controller.abort(); clearTimeout(timeout); clearInterval(interval); };
  }, [key, member, device, session, offline, eligible]);
  return active && active.draft.key === key && !offline ? active : null;
}
