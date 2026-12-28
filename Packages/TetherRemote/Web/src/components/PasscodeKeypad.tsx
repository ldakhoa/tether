// The Unlock button, on a locked device's screen and in a request's card, and its keypad, as on the
// Mac: the digits go to the keypad on the device's own lock screen, or are kept on the Mac when the
// person asks for that. Its keys are no input field, so no password manager offers to save them, and
// the digits themselves are never rendered or kept in React state (`lib/passcodeKeypad.ts`). A
// passcode with letters is typed into a field that React does not control, and is cleared as it is
// sent.

import { Popover } from '@base-ui/react/popover';
import { CircleMinus, CornerDownLeft, Delete, Fingerprint, KeyRound, LockKeyholeOpen } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { FormEvent, ReactNode } from 'react';
import { KeypadSession, LONGEST_PASSCODE, keypadControls, keypadKeyFor, screenButtonPlace } from '../lib/passcodeKeypad.ts';
import type { KeypadEntry, KeypadKey, KeypadRequest } from '../lib/passcodeKeypad.ts';
import { watchPasscodeTyping } from '../lib/passcodeTyping.ts';
import type { Rect, RemoteResult, Size } from '../types.ts';
import { DestructiveButton, MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSwitch } from '../ui/MacSwitch.tsx';

// The open keypad hears a key before anything else on the page: the device's keyboard capture and
// the review tools listen on the window too, and get theirs in the order they were added. This
// one is added as the page loads, before any of them.
let openKeypad: ((event: KeyboardEvent) => void) | null = null;
window.addEventListener('keydown', (event) => openKeypad?.(event), { capture: true });
const typing = watchPasscodeTyping();

export interface UnlockButtonProps {
  deviceId: string;
  deviceName: string;
  connected: boolean;
  call: (deviceId: string, request: KeypadRequest) => Promise<RemoteResult>;
  say: (message: string) => void;
  /** Asks the person at the Mac instead, for a host that offers it. */
  onAskAtMac?: () => void;
  /** Someone at the Mac is being asked. */
  asking: boolean;
  /** Tells the page, which has one keypad open at a time and asks nothing else meanwhile. */
  onOpenChange: (open: boolean) => void;
  /** The keypad saw the device unlock, and closes. */
  onUnlocked: () => void;
  place: 'screen' | 'card';
}

export function UnlockButton({ deviceId, deviceName, connected, call, say, onAskAtMac, asking, onOpenChange, onUnlocked, place }: UnlockButtonProps) {
  const [open, setOpen] = useState(false);
  const [session, setSession] = useState<KeypadSession | null>(null);
  const current = useRef<KeypadSession | null>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);

  const change = (next: boolean) => {
    // The other button's keypad is open.
    if (next && openKeypad) return;
    current.current?.close();
    current.current = null;
    setOpen(next);
    if (!next) return;
    current.current = new KeypadSession({
      deviceId, deviceName, say, call: (request) => call(deviceId, request),
      close: () => {
        change(false);
        onUnlocked();
      },
    });
    setSession(current.current);
  };

  useEffect(() => {
    if (!open) return undefined;
    onOpenChange(true);
    return () => onOpenChange(false);
  }, [open, onOpenChange]);

  // A lost connection, someone else's session and another device all close the keypad.
  useLayoutEffect(() => {
    if (connected) return;
    current.current?.close();
    current.current = null;
    setOpen(false);
  }, [connected]);
  useEffect(() => () => {
    current.current?.close();
    current.current = null;
  }, []);

  return (
    <Popover.Root open={open} onOpenChange={change} onOpenChangeComplete={(shown) => { if (!shown && !current.current) setSession(null); }} modal>
      <Popover.Trigger ref={trigger} id={`${place}-unlock`} type="button" className="push-button primary pointer-events-auto" disabled={!connected}>
        <LockKeyholeOpen className="w-3.5 h-3.5" strokeWidth={2} aria-hidden />
        Unlock…
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner
          side="right"
          align="start"
          sideOffset={({ side }) => {
            const button = trigger.current?.getBoundingClientRect();
            const around = trigger.current?.closest('[data-unlock-screen], .request-card')?.getBoundingClientRect();
            if (!button || !around || side === 'top' || side === 'bottom') return 8;
            // Beside the screen, so that the passcode's dots stay in sight.
            return (side === 'left' ? button.left - around.left : around.right - button.right) + BESIDE_SCREEN;
          }}
          collisionPadding={8}
          collisionAvoidance={{ side: 'flip', align: 'shift', fallbackAxisSide: 'end' }}
          className="z-50 outline-none"
        >
          {session && (
            <Keypad session={session} open={open} deviceName={deviceName} onClose={() => change(false)}
              onAskAtMac={onAskAtMac} asking={asking} />
          )}
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

/** Clears the drawn device's edge. */
const BESIDE_SCREEN = 28;

/** The Unlock button on a locked device's screen, placed inside the device's stage. */
export function ScreenUnlockButton({ screen, points, ...button }: Omit<UnlockButtonProps, 'place'> & {
  /** The picture's place on the stage; without a picture, the button goes to the stage's top. */
  screen: Rect | null;
  points: Size | null;
}) {
  const place = screen ? screenButtonPlace(screen, points) : null;
  return (
    <div
      data-unlock-screen=""
      className="absolute z-5 flex justify-center pointer-events-none"
      style={place ? { left: place.left, top: place.top, width: place.width } : { left: 0, right: 0, top: '12%' }}
    >
      <div
        className="origin-top flex"
        // The same size at any zoom of the canvas, unless the screen is too small for it.
        style={{ transform: `scale(min(1 / var(--canvas-zoom, 1), ${place?.fit ?? 1}))` }}
      >
        <UnlockButton {...button} place="screen" />
      </div>
    </div>
  );
}

const DIGITS = ['1', '2', '3', '4', '5', '6', '7', '8', '9'] as const;

function Keypad({ session, open, deviceName, onClose, onAskAtMac, asking }: {
  session: KeypadSession;
  open: boolean;
  deviceName: string;
  onClose: () => void;
  onAskAtMac?: () => void;
  asking: boolean;
}) {
  const state = useSyncExternalStore(session.subscribe, session.getSnapshot);
  const controls = keypadControls(state);
  const popup = useRef<HTMLDivElement | null>(null);
  const field = useRef<HTMLInputElement | null>(null);
  const close = useRef(onClose);
  close.current = onClose;
  const keyboard = state.entry === 'keyboard';

  // Empties the field as it goes away, and gives it the focus as it comes or can be used again.
  useLayoutEffect(() => {
    const input = field.current;
    return () => { if (input) input.value = ''; };
  }, [keyboard]);
  useLayoutEffect(() => {
    if (keyboard && !controls.keysDisabled) field.current?.focus({ preventScroll: true });
  }, [keyboard, controls.keysDisabled]);

  const submit = (event: FormEvent) => {
    event.preventDefault();
    const input = field.current;
    if (!input || controls.keysDisabled) return;
    const code = input.value;
    input.value = '';
    session.enter(code);
  };

  useLayoutEffect(() => {
    if (!open) return undefined;
    const listener = (event: KeyboardEvent) => {
      const target = event.target instanceof Element && popup.current?.contains(event.target) ? event.target : null;
      if (target === field.current && target && event.key !== 'Escape') return;
      const key = keypadKeyFor(event, Boolean(target?.closest('button:not([data-keypad-key]), [role="switch"]')));
      if (key === 'pass') return;
      event.stopImmediatePropagation();
      if (key === 'swallow') return;
      event.preventDefault();
      if (key === 'close') close.current();
      else if (!keyboard && (!event.repeat || key === 'delete')) {
        typing.typed(() => openKeypad === listener);
        session.press(key);
      }
    };
    openKeypad = listener;
    return () => { if (openKeypad === listener) openKeypad = null; };
  }, [open, session, keyboard]);

  const button = (key: KeypadKey, label: string, content: ReactNode, disabled = controls.keysDisabled) => (
    <button
      key={key}
      type="button"
      data-keypad-key=""
      className="push-button min-w-0! w-full h-10! px-0! rounded-[10px]! text-[18px]! tabular-nums"
      aria-label={label}
      disabled={disabled}
      // A click leaves the focus where it was, so Return after it is still the device's Return.
      onPointerDown={(event) => event.preventDefault()}
      onMouseDown={(event) => event.preventDefault()}
      onClick={() => session.press(key)}
    >
      {content}
    </button>
  );

  return (
    <Popover.Popup
      ref={popup}
      id="unlock-popover"
      initialFocus={popup}
      // The page's shortcuts, paste and keyboard capture leave a modal dialog's keys alone.
      aria-modal="true"
      className="mac-popover w-[min(260px,calc(100vw-16px))] max-h-[var(--available-height)] overflow-y-auto thin-scroll p-4 flex flex-col gap-3 text-center outline-none"
    >
      <div className="flex flex-col gap-1">
        <Popover.Title className="text-[13px] font-semibold text-primary break-words">Unlock {deviceName}</Popover.Title>
        <Popover.Description className="text-[12px] text-secondary">{controls.hint}</Popover.Description>
      </div>

      <MacSegmentedControl<KeypadEntry>
        ariaLabel="Enter with"
        value={state.entry}
        options={[{ value: 'keypad', label: 'Keypad' }, { value: 'keyboard', label: 'Keyboard' }]}
        disabled={controls.keysDisabled}
        onChange={(entry) => session.setEntry(entry)}
      />

      {keyboard ? (
        <form className="flex gap-2" autoComplete="off" onSubmit={submit}>
          <input
            ref={field}
            type="password"
            className="mac-input min-w-0 flex-1"
            aria-label="Passcode"
            placeholder="Passcode"
            autoComplete="off"
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            maxLength={LONGEST_PASSCODE}
            disabled={controls.keysDisabled}
          />
          <button type="submit" className="push-button primary" disabled={controls.keysDisabled}>Unlock</button>
        </form>
      ) : (
        <div role="group" aria-label="Keypad" className="grid grid-cols-3 gap-2">
          {DIGITS.map((digit) => button(digit, digit, digit))}
          {button('delete', 'Delete', <Delete className="w-4 h-4" strokeWidth={1.75} aria-hidden />)}
          {button('0', '0', '0')}
          {button('return', 'Return', <CornerDownLeft className="w-4 h-4" strokeWidth={1.75} aria-hidden />, controls.returnDisabled)}
        </div>
      )}
      <p role="status" aria-live="polite" className="text-[12px] text-secondary tabular-nums empty:sr-only">
        {state.working ? 'Working…' : keyboard ? '' : `Digits entered: ${state.count}`}
      </p>

      {controls.saved && (
        <div className="flex flex-col gap-2">
          <button type="button" className="push-button w-full" disabled={controls.saved.disabled}
            aria-describedby={controls.saved.note ? 'unlock-saved-note' : undefined} onClick={() => session.useSaved()}>
            {state.status?.saved === 'touch_id'
              ? <Fingerprint className="w-4 h-4" strokeWidth={1.75} aria-hidden />
              : <KeyRound className="w-4 h-4" strokeWidth={1.75} aria-hidden />}
            {controls.saved.label}
          </button>
          {controls.saved.note && <p id="unlock-saved-note" className="text-[11px] text-secondary">{controls.saved.note}</p>}
          <DestructiveButton icon={CircleMinus} className="w-full" disabled={state.working} onClick={() => session.forget()}>
            Forget Passcode
          </DestructiveButton>
        </div>
      )}

      {controls.remember && (
        <div className="flex flex-col gap-2">
          <div className="mac-card px-2.5 divide-y divide-separator text-left">
            <Row label="Remember Passcode" checked={state.remember} disabled={controls.keysDisabled}
              onChange={(remember) => session.setRemember(remember)} />
            {state.remember && !keyboard && (
              <div className="py-2">
                <MacSegmentedControl
                  ariaLabel="Passcode length"
                  value={state.length === null ? 'other' : state.length === 4 ? '4' : '6'}
                  options={[{ value: '4', label: '4 digits' }, { value: '6', label: '6 digits' }, { value: 'other', label: 'Other' }]}
                  disabled={controls.keysDisabled || state.count > 0}
                  onChange={(length) => session.setLength(length === 'other' ? null : length === '4' ? 4 : 6)}
                />
              </div>
            )}
            {controls.touchId && (
              <Row label="Require Touch ID" checked={state.requireTouchId} disabled={controls.keysDisabled}
                onChange={(required) => session.setRequireTouchId(required)} />
            )}
          </div>
          {controls.warning && <p className="text-[11px] text-secondary">{controls.warning}</p>}
        </div>
      )}

      {/* Always there, so that what appears in it is read out. */}
      <p role="status" className="text-[12px] text-primary break-words empty:sr-only">{state.notice}</p>

      <div className="flex flex-col gap-2">
        {onAskAtMac && (
          <button type="button" className="push-button w-full" disabled={asking}
            onClick={() => {
              onClose();
              onAskAtMac();
            }}>
            Ask Someone at the Mac
          </button>
        )}
        <Popover.Close type="button" className="push-button w-full">Close</Popover.Close>
      </div>
    </Popover.Popup>
  );
}

function Row({ label, checked, disabled, onChange }: {
  label: string; checked: boolean; disabled: boolean; onChange: (checked: boolean) => void;
}) {
  return (
    <div className="flex items-center justify-between gap-2 min-h-[34px] py-1">
      <span className="text-[12px] text-primary">{label}</span>
      <MacSwitch ariaLabel={label} checked={checked} disabled={disabled} onCheckedChange={onChange} />
    </div>
  );
}
