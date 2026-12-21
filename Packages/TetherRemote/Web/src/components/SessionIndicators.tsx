// The inspector shows the connection details. Keep keyboard routing and
// stalled-picture warnings available even when the inspector is closed.

import { useEffect, useState, useSyncExternalStore } from 'react';
import type { RefObject } from 'react';
import { keyboardSummary, keysGoToDevice, streamStatus } from '../lib/sessionStatus.ts';
import type { SessionStatus } from '../lib/sessionStatus.ts';
import type { StatisticsStore } from '../lib/liveStore.ts';
import { isEditableTarget } from '../lib/input.ts';

/** Follows the page's focus to tell whether a key pressed now would reach the device. */
export function useKeysToDevice(
  screen: RefObject<HTMLElement | null>,
  { ready, captures }: { ready: boolean; captures: boolean },
): boolean {
  const [focus, setFocus] = useState({ screenFocused: false, typingElsewhere: false, windowFocused: true });
  useEffect(() => {
    let pending = false;
    const read = () => {
      pending = false;
      const active = document.activeElement;
      const next = {
        screenFocused: active !== null && active === screen.current,
        typingElsewhere: isEditableTarget(active),
        windowFocused: document.hasFocus(),
      };
      setFocus((previous) => (previous.screenFocused === next.screenFocused
        && previous.typingElsewhere === next.typingElsewhere
        && previous.windowFocused === next.windowFocused ? previous : next));
    };
    // After the focus has landed: between `focusout` and `focusin` nothing has it.
    const later = () => {
      if (pending) return;
      pending = true;
      setTimeout(read, 0);
    };
    read();
    document.addEventListener('focusin', later);
    document.addEventListener('focusout', later);
    window.addEventListener('focus', later);
    window.addEventListener('blur', later);
    return () => {
      document.removeEventListener('focusin', later);
      document.removeEventListener('focusout', later);
      window.removeEventListener('focus', later);
      window.removeEventListener('blur', later);
    };
  }, [screen]);
  return keysGoToDevice({ ready, captures, ...focus });
}

/** Keep the screen description up to date without announcing every frame-rate change. */
export function SessionIndicators({ statistics, session }: {
  statistics: StatisticsStore;
  session: SessionStatus | null;
}) {
  const stats = useSyncExternalStore(statistics.subscribe, statistics.getSnapshot);
  const { activity, warning } = streamStatus(stats);
  return (
    <>
      <span id="mirror-state" className="visually-hidden">
        {activity}{stats && ` · ${stats.text}`}
      </span>
      {session && (
        <span className="visually-hidden" role="status">
          {keyboardSummary(session.keys, session.deviceName)}
        </span>
      )}
      {warning && (
        <p role="status" className="m-0 px-4 py-1.5 text-center text-[12px] text-primary bg-warning/10">
          {warning}
        </p>
      )}
    </>
  );
}
