// Asks before a device is restarted or erased from where it is being used.

import { DialogHeader, useModal } from '../ui/MacDialog.tsx';
import { DestructiveButton } from '../ui/MacControls.tsx';
import { Eraser, RotateCcw } from 'lucide-react';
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
  const dialogRef = useModal(!!device);
  const confirmRef = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  // The last question, so the words stay put while the dialog closes.
  const lastRef = useRef<{ device: Device; kind: CycleKind } | null>(null);
  if (device) lastRef.current = { device, kind };
  const shown = lastRef.current ?? { kind, device: { name: '', kind: 'simulator', state: 'booted' } as Device };
  const prompt = cyclePrompt(shown.kind, shown.device);

  useEffect(() => {
    // Return alone never erases.
    if (device?.id) (kind === 'erase' ? cancelRef : confirmRef).current?.focus();
  }, [device?.id, kind]);

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (device) onConfirm(kind, device);
    onClose();
  }

  const Icon = prompt.destructive ? Eraser : RotateCcw;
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
        <DialogHeader id="power-cycle-title" title={prompt.title}
          subtitleId="power-cycle-message" subtitle={prompt.message}
          icon={<Icon className={`size-7 shrink-0 ${prompt.destructive ? 'text-error' : 'text-accent'}`} strokeWidth={1.6} aria-hidden />} />
        <div className="dialog-actions">
          <button ref={cancelRef} type="button" className="push-button" onClick={onClose}>
            Cancel
          </button>
          {prompt.destructive ? (
            <DestructiveButton icon={Eraser} ref={confirmRef} type="submit">{prompt.button}</DestructiveButton>
          ) : (
            <button ref={confirmRef} type="submit" className="push-button primary">{prompt.button}</button>
          )}
        </div>
      </form>
    </dialog>
  );
}
