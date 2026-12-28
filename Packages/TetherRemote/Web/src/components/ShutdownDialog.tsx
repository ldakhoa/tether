// Asks before a simulator or emulator is shut down, in the words of the Mac's sidebar.

import { DestructiveButton } from '../ui/MacControls.tsx';
import { Power } from 'lucide-react';
import { DialogHeader, useModal } from '../ui/MacDialog.tsx';
import { useEffect, useRef } from 'react';
import type { FormEvent } from 'react';
import { shutDownPrompt } from '../lib/deviceActions.ts';
import type { Device } from '../types.ts';

export function ShutdownDialog({ device, onClose, onConfirm }: {
  /** The device asked about; null closes the dialog. */
  device: Device | null;
  onClose: () => void;
  onConfirm: (device: Device) => void;
}) {
  const dialogRef = useModal(!!device);
  const confirmRef = useRef<HTMLButtonElement>(null);
  const prompt = shutDownPrompt(device ?? { name: '' });

  useEffect(() => {
    if (device?.id) confirmRef.current?.focus();
  }, [device?.id]);

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (device) onConfirm(device);
    onClose();
  }

  return (
    <dialog
      ref={dialogRef}
      id="shutdown-dialog"
      className="dialog"
      aria-labelledby="shutdown-title"
      aria-describedby="shutdown-message"
      onClose={onClose}
    >
      <form className="flex flex-col gap-4" onSubmit={handleSubmit}>
        <DialogHeader
          id="shutdown-title"
          title={prompt.title}
          subtitleId="shutdown-message"
          subtitle={prompt.message}
          icon={<Power className="size-7 text-accent shrink-0" strokeWidth={1.6} aria-hidden />}
        />
        <div className="dialog-actions">
          <button type="button" className="push-button" onClick={onClose}>
            Cancel
          </button>
          <DestructiveButton icon={Power} ref={confirmRef} type="submit">
            Shut Down
          </DestructiveButton>
        </div>
      </form>
    </dialog>
  );
}
