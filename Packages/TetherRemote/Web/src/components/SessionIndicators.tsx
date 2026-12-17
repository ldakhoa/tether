// Beside the frame rate: whether keys go to the device now, and how the picture is decoded. Both
// keep their place and width whatever they say, so nothing moves when they change.

import { Popover } from '@base-ui/react/popover';
import { useEffect, useState } from 'react';
import type { RefObject } from 'react';
import { keyboardSummary, keysGoToDevice } from '../lib/sessionStatus.ts';
import type { Decoding } from '../lib/sessionStatus.ts';
import { isEditableTarget } from '../lib/input.ts';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { Icon } from './Icon.tsx';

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

export function KeyboardIndicator({ keys, device }: { keys: boolean; device: string }) {
  const summary = keyboardSummary(keys, device);
  return (
    <>
      <MacTooltip label={summary} side="top" wrap>
        <span id="session-keyboard" className="session-chip" data-on={keys} role="img" aria-label={summary}>
          <Icon name="keyboard" className="icon w-3.5 h-3.5" />
          <span className="session-word" aria-hidden="true">{keys ? 'Device' : 'Page'}</span>
        </span>
      </MacTooltip>
      {/* Said when it changes, to someone who cannot see the chip. */}
      <span className="visually-hidden" role="status">
        {keys ? `Keyboard input goes to ${device}.` : 'Keyboard input stays on this page.'}
      </span>
    </>
  );
}

export function DecodingIndicator({ decoding }: { decoding: Decoding }) {
  if (!decoding.advice) {
    return (
      <MacTooltip label={decoding.summary} side="top" wrap>
        <span id="session-decoding" className="session-chip session-codec" role="img" aria-label={`${decoding.label}: ${decoding.summary}`}>
          {decoding.label}
        </span>
      </MacTooltip>
    );
  }
  const software = decoding.label !== 'JPEG';
  return (
    <Popover.Root modal={false}>
      <Popover.Trigger
        id="session-decoding"
        type="button"
        className="session-chip session-codec"
        data-fallback="true"
        data-software={software}
        aria-label={software ? `${decoding.label}: about software H.264 decoding` : 'JPEG fallback: how to get H.264'}
      >
        {decoding.label}
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner side="top" sideOffset={10} className="z-50 outline-none">
          <Popover.Popup className="mac-popover w-[260px] p-3 flex flex-col gap-1.5 outline-none text-[12px]">
            <Popover.Title className="font-semibold text-primary">{software ? 'Software H.264 decoding' : 'JPEG fallback'}</Popover.Title>
            <Popover.Description className="text-secondary">
              {decoding.summary} {decoding.advice}
            </Popover.Description>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
