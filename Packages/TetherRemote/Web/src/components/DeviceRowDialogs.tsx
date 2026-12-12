// The sheets a sidebar row's context menu opens, following Tether Mac's: Rename… for a simulator
// or an Android emulator (through `rename_simulator`), and the confirmations of Delete… and Wipe
// Data…, in the Mac's words, which erase the device only once the person answers here. The rules
// live in lib/deviceActions.ts; Shut Down… asks through ShutdownDialog.

import { Eraser, Pencil, Trash2 } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import type { Device } from '../types.ts';
import { RENAME_TOOL, WIPE_TOOL, deletePrompt, renameArguments, renameProblem, wipeDataPrompt } from '../lib/deviceActions.ts';
import type { EraseKind } from '../lib/deviceActions.ts';
import { MAX_SIMULATOR_NAME } from '../lib/newSimulator.ts';
import { replyText } from '../lib/tools.ts';
import { ErrorBox, Footer, Header, useModal } from './EmulatorEditDialogs.tsx';
import type { CallDeviceTool } from './EmulatorEditDialogs.tsx';

export function RenameDeviceDialog({ device, onClose, callDeviceTool, onRenamed }: {
  /** The device being renamed; the sheet is shown while there is one. */
  device: Device | null;
  onClose: () => void;
  callDeviceTool: CallDeviceTool;
  onRenamed: (message: string) => void;
}) {
  const dialogRef = useModal(device !== null);
  const [name, setName] = useState('');
  const [renaming, setRenaming] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const deviceId = device?.id ?? null;

  useEffect(() => {
    if (!device) return;
    setName(device.name);
    setRenaming(false);
    setError(null);
    // Only when another device is opened: the list refreshing must not undo typing.
  }, [deviceId]);

  const problem = device ? renameProblem(device, name) : null;
  const args = device ? renameArguments(device, name) : null;
  const ready = args !== null && !renaming;

  async function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (!device || !args || renaming) return;
    setRenaming(true);
    setError(null);
    try {
      onRenamed(replyText(await callDeviceTool(device.id, RENAME_TOOL, args), 'answer'));
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setRenaming(false);
    }
  }

  return (
    <dialog
      ref={dialogRef}
      id="rename-device-dialog"
      className="dialog"
      aria-labelledby="rename-device-title"
      aria-busy={renaming}
      onCancel={(event) => {
        if (renaming) event.preventDefault();
      }}
      onClose={onClose}
    >
      <form className="flex flex-col gap-4" onSubmit={(event) => void handleSubmit(event)}>
        <Header
          id="rename-device-title"
          icon={<Pencil className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />}
          title="Rename Device"
          subtitle={`Enter a new name for “${device?.name ?? ''}”.`}
        />
        <div className="flex flex-col gap-1.5">
          <input
            id="rename-device-name"
            type="text"
            className="mac-input w-full"
            aria-label="Name"
            value={name}
            maxLength={MAX_SIMULATOR_NAME * 2}
            spellCheck={false}
            autoComplete="off"
            disabled={renaming}
            aria-invalid={problem !== null}
            aria-describedby={problem ? 'rename-device-name-problem' : undefined}
            onChange={(event) => setName(event.target.value)}
          />
          {problem && (
            <p id="rename-device-name-problem" className="text-[11px] text-error break-words">{problem}</p>
          )}
        </div>
        <ErrorBox message={error} />
        <Footer busy={renaming} busyLabel="Renaming…" action="Rename" ready={ready} onClose={onClose} />
      </form>
    </dialog>
  );
}

/** Asks before Delete… or Wipe Data… erases `device`, then calls the tool and waits for it: the
 *  dialog stays up, with the reason, when Tether refuses or fails. Cancel has the focus first, so
 *  Return alone erases nothing. */
export function EraseDeviceDialog({ device, kind, onClose, callDeviceTool, onErased }: {
  /** The device asked about; null closes the dialog. */
  device: Device | null;
  kind: EraseKind;
  onClose: () => void;
  callDeviceTool: CallDeviceTool;
  onErased: (message: string) => void;
}) {
  const dialogRef = useModal(device !== null);
  const [erasing, setErasing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const deviceId = device?.id ?? null;
  // The last device asked about, so the words stay put while the dialog closes.
  const lastRef = useRef<{ device: Device; kind: EraseKind } | null>(null);
  if (device) lastRef.current = { device, kind };
  const shown = lastRef.current;

  useEffect(() => {
    if (!device) return;
    setErasing(false);
    setError(null);
  }, [deviceId, kind]);

  const prompt = shown?.kind === 'wipeData'
    ? wipeDataPrompt(shown.device)
    : deletePrompt(shown?.device ?? { name: '', kind: 'simulator' });

  async function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (!device || erasing) return;
    setErasing(true);
    setError(null);
    try {
      onErased(replyText(await callDeviceTool(device.id, prompt.tool, {}), 'answer'));
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setErasing(false);
    }
  }

  const Icon = prompt.tool === WIPE_TOOL ? Eraser : Trash2;
  return (
    <dialog
      ref={dialogRef}
      id="erase-device-dialog"
      className="dialog"
      data-kind={shown?.kind ?? kind}
      aria-labelledby="erase-device-title"
      aria-describedby="erase-device-message"
      aria-busy={erasing}
      onCancel={(event) => {
        if (erasing) event.preventDefault();
      }}
      onClose={onClose}
    >
      <form className="flex flex-col gap-4" onSubmit={(event) => void handleSubmit(event)}>
        <div className="flex items-start gap-2.5">
          <div className="flex items-center justify-center w-9 h-9 rounded-xl bg-error/14 text-error flex-none">
            <Icon className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />
          </div>
          <div className="min-w-0">
            <h2 id="erase-device-title" className="text-[14px] font-semibold text-primary break-words">
              {prompt.title}
            </h2>
            <p id="erase-device-message" className="mt-1 text-[12px] leading-relaxed text-secondary">
              {prompt.message}
            </p>
          </div>
        </div>
        <ErrorBox message={error} />
        <Footer
          busy={erasing}
          busyLabel={prompt.busyLabel}
          action={prompt.button}
          ready={device !== null && !erasing}
          onClose={onClose}
          destructive
        />
      </form>
    </dialog>
  );
}
