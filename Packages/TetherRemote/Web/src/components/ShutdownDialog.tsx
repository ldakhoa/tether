// Asks before a simulator or emulator is shut down, in the words of the Mac's sidebar.

import { Power } from 'lucide-react';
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
  const dialogRef = useRef<HTMLDialogElement>(null);
  const confirmRef = useRef<HTMLButtonElement>(null);
  const prompt = shutDownPrompt(device ?? { name: '' });

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (device && !dialog.open) {
      dialog.showModal();
      confirmRef.current?.focus();
    } else if (!device && dialog.open) {
      dialog.close();
    }
  }, [device]);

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
        <div className="flex items-start gap-2.5">
          <div className="flex items-center justify-center w-9 h-9 rounded-xl bg-accent/14 text-accent flex-none">
            <Power className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />
          </div>
          <div className="min-w-0">
            <h2 id="shutdown-title" className="text-[14px] font-semibold text-primary break-words">
              {prompt.title}
            </h2>
            <p id="shutdown-message" className="mt-1 text-[12px] leading-relaxed text-secondary">
              {prompt.message}
            </p>
          </div>
        </div>
        <div className="flex items-center justify-end gap-2">
          <button type="button" className="push-button" onClick={onClose}>
            Cancel
          </button>
          <button ref={confirmRef} type="submit" className="push-button primary">
            Shut Down
          </button>
        </div>
      </form>
    </dialog>
  );
}
