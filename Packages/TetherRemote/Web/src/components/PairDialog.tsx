// Modal sheet for pairing this browser with Tether using the 6-digit code shown on the Mac.

import { Link2 } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import type { ConnectionState } from '../types.ts';

interface PairDialogProps {
  open: boolean;
  state: ConnectionState;
  normalizeCode: (code: string) => string;
  onSubmit: (code: string) => void;
}

const CODE_DIGITS = 6;
const SESSION_DIGITS = 42;

export function PairDialog({ open, state, normalizeCode, onSubmit }: PairDialogProps) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const [codeValue, setCodeValue] = useState('');
  const [rateLimitedUntil, setRateLimitedUntil] = useState(0);
  const [now, setNow] = useState(() => Date.now());
  const [submittedMessageHidden, setSubmittedMessageHidden] = useState(false);

  const isPairing = state.name === 'pairing';

  useEffect(() => {
    setSubmittedMessageHidden(false);
    if (state.name === 'needsPairing' && state.retryAfterMs) {
      setRateLimitedUntil(Date.now() + state.retryAfterMs);
    } else if (state.name !== 'needsPairing') {
      setRateLimitedUntil(0);
    }
  }, [state]);

  useEffect(() => {
    if (!rateLimitedUntil) return undefined;
    setNow(Date.now());
    const timer = setInterval(() => {
      const current = Date.now();
      setNow(current);
      if (current >= rateLimitedUntil) clearInterval(timer);
    }, 1000);
    return () => clearInterval(timer);
  }, [rateLimitedUntil]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (open) {
      if (!dialog.open) dialog.showModal();
      inputRef.current?.focus();
      inputRef.current?.select();
    } else if (dialog.open) {
      dialog.close();
    }
  }, [open, state]);

  const remainingSeconds = rateLimitedUntil ? Math.ceil((rateLimitedUntil - now) / 1000) : 0;
  const rateLimited = remainingSeconds > 0;
  let message = '';
  if (!submittedMessageHidden) {
    if (rateLimited) {
      message = `Too many wrong codes. Try again in ${remainingSeconds} s.`;
    } else if (rateLimitedUntil > 0 && remainingSeconds <= 0) {
      message = 'You can try again now.';
    } else if (state.name === 'needsPairing' && state.message) {
      message = state.message;
    }
  }

  const normalized = normalizeCode ? normalizeCode(codeValue) : codeValue.replace(/\D/g, '');
  const submitDisabled = isPairing || ![CODE_DIGITS, SESSION_DIGITS].includes(normalized.length) || rateLimited;

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    // The page's policy allows no form submission; the code goes over the WebSocket.
    event.preventDefault();
    if (submitDisabled) return;
    setSubmittedMessageHidden(true);
    onSubmit(normalized);
  }

  return (
    <dialog
      ref={dialogRef}
      id="pair-dialog"
      className="dialog"
      aria-labelledby="pair-title"
      aria-describedby="pair-description"
      onCancel={(event) => event.preventDefault()}
    >
      <form id="pair-form" className="flex flex-col items-center gap-3 text-center" onSubmit={handleSubmit}>
        <div className="flex items-center justify-center w-11 h-11 rounded-2xl bg-accent/14 text-accent">
          <Link2 className="w-5 h-5" strokeWidth={1.9} aria-hidden />
        </div>
        <h2 id="pair-title" className="text-[16px] font-semibold text-primary">
          Pair This Browser
        </h2>
        <p id="pair-description" className="text-[12.5px] leading-relaxed text-secondary">
          In Tether on the Mac, open <strong className="font-medium text-primary">Settings ▸ Remote</strong>,
          click <strong className="font-medium text-primary">Pair a Device…</strong>, and enter the code it shows.
          For <code>tether serve</code>, paste the token from the link or open the link directly. Otherwise, run <code className="whitespace-nowrap">tether remote browser</code> on the Mac for the code.
        </p>
        <label htmlFor="pair-code" className="visually-hidden">Pairing code</label>
        <input
          ref={inputRef}
          id="pair-code"
          name="code"
          type="text"
          inputMode="numeric"
          autoComplete="one-time-code"
          maxLength={SESSION_DIGITS}
          spellCheck={false}
          placeholder="123 456"
          required
          aria-describedby="pair-message"
          disabled={isPairing}
          value={codeValue}
          onChange={(event) => setCodeValue(event.target.value)}
          className="w-full h-[54px] mt-1 px-3 rounded-[12px] border border-input-border bg-input-bg text-[28px] font-semibold tracking-[0.16em] text-center text-primary tabular-nums placeholder:text-tertiary focus:outline-none focus:border-accent focus:ring-3 focus:ring-accent/35 disabled:text-secondary transition-colors"
        />
        <p
          id="pair-message"
          className="text-[12px] text-error"
          role="alert"
          hidden={!message}
        >
          {message}
        </p>
        <div className="flex justify-end gap-2 w-full mt-2">
          <button
            id="pair-submit"
            type="submit"
            className="push-button primary h-[30px] px-5 text-[13px]"
            disabled={submitDisabled}
          >
            {isPairing ? 'Pairing…' : 'Pair'}
          </button>
        </div>
      </form>
    </dialog>
  );
}
