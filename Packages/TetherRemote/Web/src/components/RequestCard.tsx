// What a device needs its person for, as a card over the stage: at the bottom for a passcode, so
// that the device's prompt and its dots stay in sight, and at the top for everything else.
//
// The passcode lives only in its field, which React does not control, until it is sent.

import { MacCheckbox } from '../ui/MacControls.tsx';
import { CreditCard, Fingerprint, Hand, Loader2, LockKeyhole, UserRound, X } from 'lucide-react';
import type { LucideIcon } from 'lucide-react';
import { createContext, useContext, useId, useLayoutEffect, useRef, useState } from 'react';
import type { FormEvent, PointerEvent, ReactNode } from 'react';
import type { DeviceRequest } from '../lib/deviceRequests.ts';
import { LONGEST_PASSCODE, SAVED_ELSEWHERE } from '../lib/passcodeKeypad.ts';

const ICONS: Record<DeviceRequest['kind'], LucideIcon> = {
  passcode: LockKeyhole, unlock: LockKeyhole, biometric: Fingerprint, account: UserRound, purchase: CreditCard, turn: Hand,
};

/** What the devices that are not shown need, by device. */
export const RequestMarks = createContext<ReadonlyMap<string, string>>(new Map());

/** The mark of a device that needs its person, in the device list and the Grid. */
export function RequestMark({ deviceId }: { deviceId: string }) {
  const title = useContext(RequestMarks).get(deviceId);
  if (!title) return null;
  return (
    <span
      role="img"
      aria-label={title}
      title={title}
      data-request-mark={deviceId}
      className="grid h-[18px] w-[18px] flex-none place-items-center rounded-full bg-warning/18 text-warning"
    >
      <Hand size={11} strokeWidth={2.4} aria-hidden />
    </span>
  );
}

interface RequestCardProps {
  request: DeviceRequest;
  /** How many more wait behind it. */
  more: number;
  /** An answer or a passcode is on its way. */
  busy: boolean;
  failure: string | null;
  /** Opens the device's keypad, for a lock Tether cannot type a passcode into by itself. */
  unlockButton: ReactNode;
  /** Keeps the card out of the way of the button on a locked screen. */
  atBottom: boolean;
  /** The canvas's controls lie over the canvas, not below it. */
  overControls: boolean;
  onEnter: (code: string, remember: boolean) => void;
  onUseSaved: () => void;
  onAnswer: (answer: 'done' | 'declined') => void;
  /** Asks the browser for notifications, while nobody has decided on them. */
  onNotify?: () => void;
}

/** One request. Give it the request's id as its key: the next one starts with an empty field. */
export function RequestCard({
  request, more, busy, failure, unlockButton, atBottom, overControls, onEnter, onUseSaved, onAnswer, onNotify,
}: RequestCardProps) {
  const { passcode, waiting } = request;
  const working = busy || request.working;
  const touchId = passcode?.saved === 'touch_id';
  const usesSaved = touchId || passcode?.saved === 'available';
  const [typing, setTyping] = useState(!usesSaved);
  // Where it appeared: it does not jump when the device locks or unlocks meanwhile.
  const [bottom] = useState(atBottom || passcode !== null);
  const field = useRef<HTMLInputElement>(null);
  const remember = useRef<HTMLInputElement>(null);
  /** The field had the focus as its passcode was sent, and gets it back if that did not work. */
  const refocus = useRef(false);
  const titleId = useId();
  const messageId = useId();
  const Symbol = ICONS[request.kind];
  // A saved passcode that did not work is gone.
  const asksPasscode = passcode !== null && (typing || !usesSaved);

  useLayoutEffect(() => {
    const input = field.current;
    return () => { if (input) input.value = ''; };
  }, [asksPasscode]);

  useLayoutEffect(() => {
    if (working || !refocus.current) return;
    refocus.current = false;
    if (document.activeElement === document.body) field.current?.focus({ preventScroll: true });
  }, [working]);

  const submit = (event: FormEvent) => {
    event.preventDefault();
    const input = field.current;
    if (!input || working) return;
    const code = input.value;
    input.value = '';
    if (!code) {
      input.focus({ preventScroll: true });
      return;
    }
    refocus.current = true;
    onEnter(code, remember.current?.checked === true);
  };

  const onPointerDown = (event: PointerEvent) => {
    // A click on the card means its field; its buttons and text field take their own.
    if (!field.current || (event.target as Element).closest('button, input, label')) return;
    event.preventDefault();
    field.current.focus({ preventScroll: true });
  };

  const caption = [request.askedBy && `Asked by ${request.askedBy}`, more > 0 && `${more} more`].filter(Boolean).join(' · ');
  const notify = onNotify && <button type="button" className="request-quiet" onClick={onNotify}>Notify Me</button>;
  const card = (
    <section
      id="request-card"
      role="group"
      aria-labelledby={titleId}
      aria-describedby={messageId}
      aria-busy={working}
      className="request-card mac-popover"
      data-at={bottom ? 'bottom' : 'top'}
      style={bottom ? { bottom: overControls ? 68 : 4 } : undefined}
      onPointerDown={onPointerDown}
    >
      <div className="flex items-start gap-2.5">
        <span className="grid h-8 w-8 flex-none place-items-center rounded-full bg-accent/15 text-accent-text" aria-hidden="true">
          {working ? <Loader2 size={16} strokeWidth={2.2} className="animate-spin" /> : <Symbol size={16} strokeWidth={2.2} />}
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex items-baseline gap-2">
            <h2 id={titleId} className="min-w-0 truncate text-[13px] font-semibold leading-[18px] text-primary">{request.title}</h2>
            {caption && <span className="min-w-0 flex-1 truncate text-[11px] text-secondary">{caption}</span>}
          </div>
          {/* The failure takes the message's place, in its room, so the card stays as it is. */}
          <div className={`grid text-[12px] leading-[16px] [&>*]:[grid-area:1/1] ${passcode ? 'min-h-8' : ''}`}>
            <p id={messageId} className={`line-clamp-3 text-secondary ${failure ? 'invisible' : ''}`}>{request.message}</p>
            <p role="alert" title={failure ?? undefined} className="line-clamp-2 text-error">{failure}</p>
          </div>
        </div>
        {!waiting && (
          <button
            type="button"
            className="request-close"
            aria-label="Dismiss"
            title="Dismiss"
            disabled={working}
            onClick={() => onAnswer('declined')}
          >
            <X size={13} strokeWidth={2.4} aria-hidden />
          </button>
        )}
      </div>

      {asksPasscode && (
        <form className="flex flex-col gap-2" autoComplete="off" onSubmit={submit}>
          <div className="flex gap-2">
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
              disabled={working}
            />
            <button type="submit" className="push-button primary" disabled={working}>Enter</button>
          </div>
          {(passcode.canRemember || !waiting) && (
            <div className="flex items-center justify-between gap-2">
              {passcode.canRemember && (
                <label className="flex items-center gap-1.5 text-[12px] text-primary">
                  <MacCheckbox ref={remember} disabled={working} />
                  Remember passcode
                </label>
              )}
              {!waiting && notify}
            </div>
          )}
          {passcode.saved === 'not_allowed' && <p className="text-[11px] leading-snug text-secondary">{SAVED_ELSEWHERE}</p>}
        </form>
      )}

      {passcode && !asksPasscode && (
        <div className="flex gap-2">
          <button
            type="button"
            className="push-button primary flex-1"
            disabled={working}
            title={touchId ? 'The Mac asks for your finger' : undefined}
            onClick={onUseSaved}
          >
            {touchId ? 'Use Touch ID on the Mac' : 'Use Saved Passcode'}
          </button>
          <button
            type="button"
            className="request-quiet"
            disabled={working}
            onClick={() => {
              setTyping(true);
              requestAnimationFrame(() => field.current?.focus({ preventScroll: true }));
            }}
          >
            Type It…
          </button>
        </div>
      )}

      {(unlockButton || waiting || (notify && !asksPasscode)) && (
        <div className="flex flex-wrap items-center justify-end gap-2">
          {notify && (waiting || !asksPasscode) && <span className="mr-auto -ml-2">{notify}</span>}
          {waiting && <button type="button" className="request-quiet" disabled={working} onClick={() => onAnswer('declined')}>Decline</button>}
          {waiting && (
            <button
              type="button"
              className={`push-button ${passcode || unlockButton ? '' : 'primary'}`}
              disabled={working}
              onClick={() => onAnswer('done')}
            >
              I’m Done
            </button>
          )}
          {unlockButton}
        </div>
      )}
    </section>
  );
  // Takes no room of its own, so the picture stays where it is.
  return <div className={bottom ? 'relative z-12 h-0 flex-none' : 'contents'}>{card}</div>;
}
