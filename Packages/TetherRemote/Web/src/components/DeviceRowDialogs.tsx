// Sidebar sheets for naming a device or its copy, and confirming destructive changes.

import { Copy, Eraser, Pencil, Trash2 } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import { errorMessage, type Device } from '../types.ts';
import {
  CLONE_TOOL, RENAME_TOOL, deletePrompt, eraseSimulatorPrompt, renameArguments, renameProblem, wipeDataPrompt,
} from '../lib/deviceActions.ts';
import type { EraseKind, ErasePrompt } from '../lib/deviceActions.ts';
import { MAX_SIMULATOR_NAME } from '../lib/newSimulator.ts';
import { replyText } from '../lib/tools.ts';
import { ErrorBox, Footer, Header, useModal } from './EmulatorEditDialogs.tsx';
import type { CallDeviceTool } from './EmulatorEditDialogs.tsx';

export function NameDeviceDialog({ device, clone, onClose, callDeviceTool, onSaved }: {
  device: Device | null;
  clone: boolean;
  onClose: () => void;
  callDeviceTool: CallDeviceTool;
  onSaved: (message: string) => void;
}) {
  const dialogRef = useModal(device !== null);
  const [name, setName] = useState('');
  const [renaming, setRenaming] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const deviceId = device?.id ?? null;

  useEffect(() => {
    if (!device) return;
    setName(clone ? `${Array.from(device.name).slice(0, MAX_SIMULATOR_NAME - 5).join('').trimEnd()} Copy` : device.name);
    setRenaming(false);
    setError(null);
    // Only when another device is opened: the list refreshing must not undo typing.
  }, [deviceId, clone]);

  const problem = device ? renameProblem(device, name) : null;
  const args = device ? renameArguments(device, name) : null;
  const ready = args !== null && !renaming;

  async function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (!device || !args || renaming) return;
    setRenaming(true);
    setError(null);
    try {
      onSaved(replyText(await callDeviceTool(device.id, clone ? CLONE_TOOL : RENAME_TOOL, args), 'answer'));
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setRenaming(false);
    }
  }

  const Icon = clone ? Copy : Pencil;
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
          icon={<Icon className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />}
          title={clone ? 'Clone Simulator' : 'Rename Device'}
          subtitle={clone ? `Copy “${device?.name ?? ''}” with its apps, data and settings.` : `Enter a new name for “${device?.name ?? ''}”.`}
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
        <Footer busy={renaming} busyLabel={clone ? 'Cloning…' : 'Renaming…'} action={clone ? 'Clone' : 'Rename'} ready={ready} onClose={onClose} />
      </form>
    </dialog>
  );
}

/** Asks before erasing `device`, then calls the tool and waits for it: the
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
  // The last device asked about, so the words stay put while the dialog closes.
  const lastRef = useRef<{ device: Device; kind: EraseKind } | null>(null);
  if (device) lastRef.current = { device, kind };
  const shown = lastRef.current;

  const prompt = shown?.kind === 'wipeData'
    ? wipeDataPrompt(shown.device)
    : shown?.kind === 'erase'
      ? eraseSimulatorPrompt(shown.device)
      : deletePrompt(shown?.device ?? { name: '', kind: 'simulator' });

  return (
    <ConfirmEraseDialog
      id="erase-device"
      kind={shown?.kind ?? kind}
      target={device?.id}
      prompt={prompt}
      onClose={onClose}
      onConfirm={async () => {
        if (device) onErased(replyText(await callDeviceTool(device.id, prompt.tool, {}), 'answer'));
      }}
    />
  );
}

/** Only the destructive button submits. Cancel receives initial focus. */
export function ConfirmEraseDialog({ id, kind, target, prompt, onClose, onConfirm }: {
  id: string;
  kind: EraseKind | 'clearAppData' | 'clearNotifications';
  target?: string;
  prompt: Omit<ErasePrompt, 'tool'>;
  onClose: () => void;
  onConfirm: () => Promise<void>;
}) {
  const dialogRef = useModal(Boolean(target));
  const [erasing, setErasing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setErasing(false);
    setError(null);
  }, [target, kind]);

  async function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (!target || erasing) return;
    setErasing(true);
    setError(null);
    try {
      await onConfirm();
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setErasing(false);
    }
  }

  const Icon = kind === 'delete' ? Trash2 : Eraser;
  return (
    <dialog
      ref={dialogRef}
      id={`${id}-dialog`}
      className="dialog"
      data-kind={kind}
      aria-labelledby={`${id}-title`}
      aria-describedby={`${id}-message`}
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
            <h2 id={`${id}-title`} className="text-[14px] font-semibold text-primary break-words">
              {prompt.title}
            </h2>
            <p id={`${id}-message`} className="mt-1 text-[12px] leading-relaxed text-secondary break-words">
              {prompt.message}
            </p>
          </div>
        </div>
        <ErrorBox message={error} />
        <Footer
          busy={erasing}
          busyLabel={prompt.busyLabel}
          action={prompt.button}
          ready={Boolean(target) && !erasing}
          onClose={onClose}
          destructive
        />
      </form>
    </dialog>
  );
}
