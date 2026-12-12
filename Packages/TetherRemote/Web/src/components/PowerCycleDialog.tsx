// Asks before a device is restarted from where it is being used.

import { RotateCcw } from 'lucide-react';
import { useEffect, useRef } from 'react';
import type { FormEvent } from 'react';
import { cyclePrompt } from '../lib/powerCycle.ts';
import type { CycleKind } from '../lib/powerCycle.ts';
import type { Device } from '../types.ts';

export function PowerCycleDialog({ device, kind, onClose, onConfirm }: {
  /** The device asked about; null closes the dialog. */
  device: Device | null;
  kind: CycleKind;
  onClose: () => void;
  onConfirm: (kind: CycleKind, device: Device) => void;
}) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const confirmRef = useRef<HTMLButtonElement>(null);
  // The last question, so the words stay put while the dialog closes.
  const lastRef = useRef<{ device: Device; kind: CycleKind } | null>(null);
  if (device) lastRef.current = { device, kind };
  const shown = lastRef.current ?? { kind, device: { name: '', kind: 'simulator' } as Device };
  const prompt = cyclePrompt(shown.device);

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
    if (device) onConfirm(kind, device);
    onClose();
  }

  return (
    <dialog
      ref={dialogRef}
      id="power-cycle-dialog"
      className="dialog"
      data-kind={shown.kind}
      aria-labelledby="power-cycle-title"
      aria-describedby="power-cycle-message"
      onClose={onClose}
    >
      <form className="flex flex-col gap-4" onSubmit={handleSubmit}>
        <div className="flex items-start gap-2.5">
          <div className="flex items-center justify-center w-9 h-9 rounded-xl flex-none bg-accent/14 text-accent">
            <RotateCcw className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />
          </div>
          <div className="min-w-0">
            <h2 id="power-cycle-title" className="text-[14px] font-semibold text-primary break-words">
              {prompt.title}
            </h2>
            <p id="power-cycle-message" className="mt-1 text-[12px] leading-relaxed text-secondary">
              {prompt.message}
            </p>
          </div>
        </div>
        <div className="flex items-center justify-end gap-2">
          <button type="button" className="push-button" onClick={onClose}>
            Cancel
          </button>
          <button ref={confirmRef} type="submit" className="push-button primary">
            {prompt.button}
          </button>
        </div>
      </form>
    </dialog>
  );
}
