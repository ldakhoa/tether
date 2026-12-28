// The box that opens a link on the device: one field, which starts empty each time.

import { Link2 } from 'lucide-react';
import { DialogError, DialogHeader, useModal } from '../ui/MacDialog.tsx';
import { useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import type { Device } from '../types.ts';

interface OpenURLDialogProps {
  /** The device the link goes to; the box is open while there is one. */
  device: Device | null;
  onClose: () => void;
  /** Opens the link, and says why the device did not take it, or null. */
  onOpen: (device: Device, url: string) => Promise<string | null>;
  /** The device took the link. */
  onOpened: (device: Device) => void;
  /** A refusal that came after the box was closed. */
  onLateFailure: (message: string) => void;
}

export function OpenURLDialog({ device, onClose, onOpen, onOpened, onLateFailure }: OpenURLDialogProps) {
  const open = device !== null;
  const dialogRef = useModal(open);
  const inputRef = useRef<HTMLInputElement>(null);
  const [url, setURL] = useState('');
  const [failure, setFailure] = useState<string | null>(null);
  const [opening, setOpening] = useState(false);
  /** Counts the openings of the box, so an answer knows whether its box is still there. */
  const openingRef = useRef(0);

  useEffect(() => {
    if (open) {
      inputRef.current?.focus();
    } else {
      openingRef.current += 1;
      setURL('');
      setFailure(null);
      setOpening(false);
    }
  }, [open]);

  useEffect(() => {
    if (failure && dialogRef.current?.open &&
        (document.activeElement === document.body || document.activeElement === dialogRef.current)) {
      inputRef.current?.focus();
    }
  }, [failure]);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!device || opening || !url.trim()) return;
    const asked = openingRef.current;
    setOpening(true);
    setFailure(null);
    const reason = await onOpen(device, url);
    if (asked !== openingRef.current) {
      if (reason) onLateFailure(reason);
      else onOpened(device);
      return;
    }
    setOpening(false);
    if (reason) {
      setFailure(reason);
      return;
    }
    onOpened(device);
    onClose();
  }

  return (
    <dialog
      ref={dialogRef}
      id="open-url-dialog"
      className="dialog"
      aria-labelledby="open-url-title"
      onClose={onClose}
    >
      <form className="flex flex-col gap-3" onSubmit={(event) => void submit(event)}>
        <DialogHeader
          id="open-url-title"
          title="Open URL"
          subtitle={`On ${device?.name ?? 'the device'}, in the app it chooses`}
          icon={<Link2 className="size-7 shrink-0 text-accent" strokeWidth={1.6} aria-hidden />}
        />

        <input
          ref={inputRef}
          type="text"
          inputMode="url"
          autoCapitalize="off"
          autoComplete="off"
          autoCorrect="off"
          spellCheck={false}
          value={url}
          placeholder="https://example.com or myapp://path"
          aria-label="URL"
          aria-describedby={failure ? 'open-url-failure' : undefined}
          onChange={(event) => {
            setURL(event.target.value);
            setFailure(null);
          }}
          className="mac-input w-full"
        />

        <DialogError id="open-url-failure" message={failure} />

        <div className="dialog-actions">
          <button type="button" className="push-button" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="push-button primary" disabled={!url.trim() || opening}>
            {opening ? 'Opening…' : 'Open'}
          </button>
        </div>
      </form>
    </dialog>
  );
}
