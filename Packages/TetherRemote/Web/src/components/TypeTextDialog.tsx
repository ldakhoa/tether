// Modal sheet for typing or pasting a block of text on the device, matching Tether Mac's
// TypeTextSheet: it waits for the device's answer, says here why text was not typed, and stays.

import { browserClipboard, readClipboard } from '../lib/clipboard.ts';
import { DialogError, DialogFooter, DialogHeader, useModal } from '../ui/MacDialog.tsx';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';

interface TypeTextDialogProps {
  open: boolean;
  owner: string | null;
  current: () => boolean;
  deviceName: string;
  onClose: () => void;
  /**
   * Sends the text and resolves when the device has answered, with why it was not typed. `keep`
   * leaves the text in the box for another try.
   */
  onSend: (text: string) => Promise<{ refusal: string | null; keep: boolean }>;
}

export function TypeTextDialog({ open, owner, current, deviceName, onClose, onSend }: TypeTextDialogProps) {
  const dialogRef = useModal(open);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const pasteRequest = useRef(0);
  const [text, setText] = useState('');
  const [refusal, setRefusal] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  // Each opening of the sheet: an answer that arrives after it closed changes nothing.
  const openingRef = useRef(0);

  // A refused draft can be retried only on the original device and hold.
  useLayoutEffect(() => {
    setText('');
    setRefusal(null);
  }, [owner]);
  useLayoutEffect(() => {
    openingRef.current++;
    pasteRequest.current++;
    setSending(false);
  }, [open, owner]);
  useEffect(() => {
    if (open) {
      inputRef.current?.focus();
    } else {
      setRefusal(null);
    }
  }, [open]);

  async function paste() {
    if (!current()) return;
    // Clipboard permission may finish after the user has edited the text or reopened the sheet.
    const request = ++pasteRequest.current;
    const result = await readClipboard(browserClipboard());
    if (!current() || !dialogRef.current?.open || request !== pasteRequest.current) return;
    if ('refused' in result) {
      setRefusal('The browser couldn’t read the clipboard. Paste the text into the field.');
    } else if (!result.text) {
      setRefusal('The clipboard holds no text to paste.');
    } else {
      setText(result.text);
      setRefusal(null);
    }
    inputRef.current?.focus();
  }

  async function submit() {
    if (!current() || !text || sending) return;
    pasteRequest.current++;
    const opening = openingRef.current;
    setSending(true);
    setRefusal(null);
    const { refusal: reason, keep } = await onSend(text);
    if (!current() || opening !== openingRef.current) return;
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
        <DialogHeader
          id="type-text-title"
          title={`Type Text on ${deviceName}`}
          subtitle="Tether types this into whatever has keyboard focus on the device."
        />

        <textarea
          ref={inputRef}
          rows={4}
          aria-label="Text to type"
          value={text}
          placeholder="Enter or paste text…"
          readOnly={sending}
          aria-busy={sending}
          aria-describedby={refusal ? 'type-text-refusal' : undefined}
          onChange={(event) => {
            pasteRequest.current++;
            setText(event.target.value);
            setRefusal(null);
          }}
          onKeyDown={(event) => {
            if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
              event.preventDefault();
              void submit();
            }
          }}
          className="mac-textarea font-mono text-[13px] min-h-[120px]"
        />

        <DialogError id="type-text-refusal" message={refusal} />
        <DialogFooter action="Type" ready={!!text} cancelWhileBusy busyLabel={sending ? `Typing on ${deviceName}…` : undefined} onClose={onClose} leading={
          <button type="button" disabled={sending} className="push-button mr-auto" onClick={() => void paste()}>Paste</button>
        } />
      </form>
    </dialog>
  );
}
