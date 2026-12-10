// The sheets a sidebar row's context menu opens, following Tether Mac's: Rename… for a stopped
// Android emulator (through `edit_emulator`, which changes only its name when given only a name),
// and the confirmation before Shut Down…. The rules live in lib/deviceActions.ts.

import { Pencil, Power } from 'lucide-react';
import { useEffect, useState } from 'react';
import type { FormEvent } from 'react';
import type { Device } from '../types.ts';
import { renameArguments, renameProblem, shutDownPrompt } from '../lib/deviceActions.ts';
import { EDIT_TOOL } from '../lib/emulatorEdit.ts';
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
      onRenamed(replyText(await callDeviceTool(device.id, EDIT_TOOL, args), 'answer'));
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

export function ShutDownDialog({ device, onClose, onShutDown }: {
  /** The device to shut down; the alert is shown while there is one. */
  device: Device | null;
  onClose: () => void;
  onShutDown: (device: Device) => void;
}) {
  const dialogRef = useModal(device !== null);
  const prompt = shutDownPrompt(device ?? { name: '' });

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (device) onShutDown(device);
    onClose();
  }

  return (
    <dialog
      ref={dialogRef}
      id="shut-down-device-dialog"
      className="dialog"
      role="alertdialog"
      aria-labelledby="shut-down-device-title"
      onClose={onClose}
    >
      <form className="flex flex-col gap-4" onSubmit={handleSubmit}>
        <Header
          id="shut-down-device-title"
          icon={<Power className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />}
          title={prompt.title}
          subtitle={prompt.message}
        />
        <Footer busy={false} busyLabel="" action="Shut Down" ready={device !== null} onClose={onClose} />
      </form>
    </dialog>
  );
}
