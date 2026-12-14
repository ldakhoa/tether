// The sheet Send Clipboard and Get Clipboard fall back to when the browser does not let the page
// use its clipboard: one to paste text into for the device, one holding the device's text,
// selected, to copy by hand.

import { ClipboardCopy, ClipboardPaste, Send } from 'lucide-react';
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
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const [text, setText] = useState('');
  const [copyFailed, setCopyFailed] = useState(false);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (sheet) {
      setText(sheet.mode === 'get' ? sheet.text : '');
      setCopyFailed(false);
      if (!dialog.open) dialog.showModal();
      requestAnimationFrame(() => {
        inputRef.current?.focus();
        if (sheet.mode === 'get') inputRef.current?.select();
      });
    } else if (dialog.open) {
      dialog.close();
    }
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
        <div className="flex items-center gap-2.5">
          <div className="flex items-center justify-center w-9 h-9 rounded-xl bg-accent/14 text-accent flex-none">
            {sending
              ? <ClipboardPaste className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />
              : <ClipboardCopy className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />}
          </div>
          <div className="min-w-0">
            <h2 id="clipboard-title" className="text-[14px] font-semibold text-primary">
              {sending ? 'Send Clipboard' : 'Get Clipboard'}
            </h2>
            <p className="text-[11.5px] text-secondary">
              {sending
                ? `The browser did not let the page read the clipboard. Paste the text here to put it on ${deviceName}’s pasteboard.`
                : `The text on ${deviceName}’s pasteboard. The browser did not let the page copy it, so copy it from here.`}
            </p>
          </div>
        </div>

        <textarea
          ref={inputRef}
          rows={4}
          value={text}
          readOnly={!sending}
          placeholder={sending ? 'Paste text…' : undefined}
          aria-describedby={copyFailed ? 'clipboard-refusal' : undefined}
          onChange={(event) => setText(event.target.value)}
          className="mac-textarea font-sans text-[12.5px] min-h-[100px]"
        />

        {copyFailed && (
          <p id="clipboard-refusal" className="text-[11.5px] leading-relaxed text-error" role="alert">
            The browser still refused. The text is selected: press ⌘C or Ctrl+C.
          </p>
        )}

        <div className="flex items-center justify-end gap-2">
          <button type="button" className="push-button" onClick={onClose}>
            {sending ? 'Cancel' : 'Done'}
          </button>
          <button type="submit" className="push-button primary" disabled={!text}>
            {sending
              ? <Send className="w-3 h-3" strokeWidth={2} aria-hidden />
              : <ClipboardCopy className="w-3 h-3" strokeWidth={2} aria-hidden />}
            {sending ? 'Send' : 'Copy'}
          </button>
        </div>
      </form>
    </dialog>
  );
}
