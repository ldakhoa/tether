// The sheet Send Clipboard and Get Clipboard fall back to when the browser does not let the page
// use its clipboard: one to paste text into for the device, one holding the device's text,
// selected, to copy by hand.

import { DialogError, DialogFooter, DialogHeader, useModal } from '../ui/MacDialog.tsx';
import { useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';

/** Which way the text goes: to the device, or from it (with the text it held). */
export type ClipboardSheet = { mode: 'send' } | { mode: 'get'; text: string };

interface ClipboardDialogProps {
  sheet: ClipboardSheet | null;
  deviceName: string;
  onClose: () => void;
  /** Puts the text on the device's pasteboard. */
  onSend: (text: string) => void;
  /** Tries the browser's clipboard again, from the click the browser may want first. */
  onCopy: (text: string) => Promise<boolean>;
}

export function ClipboardDialog({ sheet, deviceName, onClose, onSend, onCopy }: ClipboardDialogProps) {
  const dialogRef = useModal(!!sheet);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const [text, setText] = useState('');
  const [copyFailed, setCopyFailed] = useState(false);

  useEffect(() => {
    if (!sheet) return;
    setText(sheet.mode === 'get' ? sheet.text : '');
    setCopyFailed(false);
    const frame = requestAnimationFrame(() => {
      inputRef.current?.focus();
      if (sheet.mode === 'get') inputRef.current?.select();
    });
    return () => cancelAnimationFrame(frame);
  }, [sheet]);

  const sending = sheet?.mode !== 'get';

  async function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (!text) return;
    if (sending) {
      onSend(text);
      onClose();
      return;
    }
    if (await onCopy(text)) {
      onClose();
    } else {
      setCopyFailed(true);
      inputRef.current?.select();
    }
  }

  return (
    <dialog
      ref={dialogRef}
      id="clipboard-dialog"
      className="dialog"
      aria-labelledby="clipboard-title"
      onClose={onClose}
    >
      <form className="flex flex-col gap-3" onSubmit={(event) => void handleSubmit(event)}>
        <DialogHeader
          id="clipboard-title"
          title={sending ? 'Send Clipboard' : 'Get Clipboard'}
          subtitle={sending
            ? `The browser did not let the page read the clipboard. Paste the text here to put it on ${deviceName}’s pasteboard.`
            : `The text on ${deviceName}’s pasteboard. The browser did not let the page copy it, so copy it from here.`}
        />

        <textarea
          ref={inputRef}
          rows={4}
          aria-label={sending ? 'Text to send' : 'Clipboard text'}
          value={text}
          readOnly={!sending}
          placeholder={sending ? 'Paste text…' : undefined}
          aria-describedby={copyFailed ? 'clipboard-refusal' : undefined}
          onChange={(event) => setText(event.target.value)}
          className="mac-textarea font-mono text-[13px] min-h-[120px]"
        />

        <DialogError id="clipboard-refusal" message={copyFailed ? 'The browser still refused. Press ⌘C or Ctrl+C to copy the selected text.' : null} />
        <DialogFooter cancel={sending ? 'Cancel' : 'Done'} action={sending ? 'Send' : 'Copy'} ready={!!text} onClose={onClose} />
      </form>
    </dialog>
  );
}
