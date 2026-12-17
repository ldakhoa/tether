// Modal sheet for typing or pasting a block of text on the device, matching Tether Mac's
// TypeTextSheet: it waits for the device's answer, says here why text was not typed, and stays.

import { Keyboard, Send } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';

interface TypeTextDialogProps {
  open: boolean;
  deviceName: string;
  onClose: () => void;
  /**
   * Sends the text and resolves when the device has answered, with why it was not typed. `keep`
   * leaves the text in the box for another try.
   */
  onSend: (text: string) => Promise<{ refusal: string | null; keep: boolean }>;
}

export function TypeTextDialog({ open, deviceName, onClose, onSend }: TypeTextDialogProps) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const [text, setText] = useState('');
  const [refusal, setRefusal] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  // Each opening of the sheet: an answer that arrives after it closed changes nothing.
  const openingRef = useRef(0);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    openingRef.current += 1;
    setSending(false);
    if (open) {
      if (!dialog.open) dialog.showModal();
      requestAnimationFrame(() => inputRef.current?.focus());
    } else {
      setRefusal(null);
      if (dialog.open) dialog.close();
    }
  }, [open]);

  async function submit() {
    if (!text || sending) return;
    const opening = openingRef.current;
    setSending(true);
    setRefusal(null);
    const { refusal: reason, keep } = await onSend(text);
    if (opening !== openingRef.current) return;
    setSending(false);
    setRefusal(reason);
    if (reason) return;
    if (!keep) setText('');
    onClose();
  }

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    void submit();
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
          readOnly={sending}
          aria-busy={sending}
          aria-describedby={refusal ? 'type-text-refusal' : undefined}
          onChange={(event) => {
            setText(event.target.value);
            setRefusal(null);
          }}
          onKeyDown={(event) => {
            if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
              event.preventDefault();
              void submit();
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
          <span className="text-[11px] text-tertiary" role="status">
            {sending ? `Typing on ${deviceName}…` : '⌘↵ to send'}
          </span>
          <div className="flex items-center gap-2">
            <button type="button" className="push-button" onClick={onClose}>
              Cancel
            </button>
            <button type="submit" className="push-button primary" disabled={!text || sending}>
              <Send className="w-3 h-3" strokeWidth={2} aria-hidden />
              Send
            </button>
          </div>
        </div>
      </form>
    </dialog>
  );
}
