// Modal sheet for typing or pasting a block of text on the device, matching Tether Mac's
// TypeTextSheet: text the device cannot type is said here, and the sheet stays.

import { Keyboard, Send } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';

interface TypeTextDialogProps {
  open: boolean;
  deviceName: string;
  onClose: () => void;
  /**
   * Sends the text, or says why it cannot be typed. `keep` is for text the device may yet refuse:
   * it stays in the box for another try.
   */
  onSend: (text: string) => { refusal: string | null; keep: boolean };
}

export function TypeTextDialog({ open, deviceName, onClose, onSend }: TypeTextDialogProps) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const [text, setText] = useState('');
  const [refusal, setRefusal] = useState<string | null>(null);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (open) {
      if (!dialog.open) dialog.showModal();
      requestAnimationFrame(() => inputRef.current?.focus());
    } else {
      setRefusal(null);
      if (dialog.open) dialog.close();
    }
  }, [open]);

  function submit() {
    if (!text) return;
    const { refusal: reason, keep } = onSend(text);
    setRefusal(reason);
    if (reason) return;
    if (!keep) setText('');
    onClose();
  }

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    submit();
  }

  return (
    <dialog
      ref={dialogRef}
      id="type-text-dialog"
      className="dialog"
      aria-labelledby="type-text-title"
      onClose={onClose}
    >
      <form className="flex flex-col gap-3" onSubmit={handleSubmit}>
        <div className="flex items-center gap-2.5">
          <div className="flex items-center justify-center w-9 h-9 rounded-xl bg-accent/14 text-accent flex-none">
            <Keyboard className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />
          </div>
          <div className="min-w-0">
            <h2 id="type-text-title" className="text-[14px] font-semibold text-primary">
              Type Text
            </h2>
            <p className="text-[11.5px] text-secondary truncate">
              Send text directly to {deviceName}
            </p>
          </div>
        </div>

        <textarea
          ref={inputRef}
          rows={4}
          value={text}
          placeholder="Enter or paste text…"
          aria-describedby={refusal ? 'type-text-refusal' : undefined}
          onChange={(event) => {
            setText(event.target.value);
            setRefusal(null);
          }}
          onKeyDown={(event) => {
            if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
              event.preventDefault();
              submit();
            }
          }}
          className="mac-textarea font-sans text-[12.5px] min-h-[100px]"
        />

        {refusal && (
          <p id="type-text-refusal" className="text-[11.5px] leading-relaxed text-error break-words" role="alert">
            {refusal}
          </p>
        )}

        <div className="flex items-center justify-between gap-2">
          <span className="text-[11px] text-tertiary">⌘↵ to send</span>
          <div className="flex items-center gap-2">
            <button type="button" className="push-button" onClick={onClose}>
              Cancel
            </button>
            <button type="submit" className="push-button primary" disabled={!text}>
              <Send className="w-3 h-3" strokeWidth={2} aria-hidden />
              Send
            </button>
          </div>
        </div>
      </form>
    </dialog>
  );
}
