// The Edit… and Duplicate… sheets for a stopped Android emulator, opened from its row in the
// sidebar, following Tether Mac's EmulatorEditSheets. Edit reads the settings afresh each time
// it opens and saves only what changed; the internal storage is shown but can't change. Duplicate
// suggests "<name> Copy" and shows the AVD ID the copy gets. The rules live in lib/emulatorEdit.ts.

import { Copy, Loader2, SlidersHorizontal } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import type { FormEvent, ReactNode, RefObject } from 'react';
import type { Device, RemoteResult } from '../types.ts';
import {
  BOOT_EXPLANATIONS,
  BOOT_LABELS,
  DUPLICATE_TOOL,
  EDIT_TOOL,
  canSave,
  changesHardware,
  coreChoices,
  duplicateArguments,
  duplicateNameProblem,
  duplicatedId,
  editArguments,
  editForm,
  editNameProblem,
  memoryChoices,
  parseEmulatorSettings,
  sizeLabel,
  suggestedCopyName,
  takenAvdIds,
} from '../lib/emulatorEdit.ts';
import type { BootOption, EditForm, EmulatorSettings } from '../lib/emulatorEdit.ts';
import { MAX_SIMULATOR_NAME, avdId } from '../lib/newSimulator.ts';
import { replyText } from '../lib/tools.ts';
import { MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { errorMessage } from '../types.ts';

/** Calls a tool on one device. */
export type CallDeviceTool = (deviceId: string, tool: string, args: Record<string, unknown>) => Promise<RemoteResult>;

const BOOT_OPTIONS: ReadonlyArray<{ value: BootOption; label: string }> = [
  { value: 'quick', label: BOOT_LABELS.quick },
  { value: 'cold', label: BOOT_LABELS.cold },
];

/** Shows a `<dialog>` modally while `open`. */
export function useModal(open: boolean): RefObject<HTMLDialogElement | null> {
  const dialogRef = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (open) {
      if (!dialog.open) dialog.showModal();
    } else if (dialog.open) {
      dialog.close();
    }
  }, [open]);
  return dialogRef;
}

export function Header({ id, icon, title, subtitle }: { id: string; icon: ReactNode; title: string; subtitle: string }) {
  return (
    <div className="flex items-center gap-2.5">
      <div className="flex items-center justify-center w-9 h-9 rounded-xl bg-accent/14 text-accent flex-none">
        {icon}
      </div>
      <div className="min-w-0">
        <h2 id={id} className="text-[14px] font-semibold text-primary truncate">{title}</h2>
        <p className="text-[11.5px] text-secondary truncate">{subtitle}</p>
      </div>
    </div>
  );
}

export function ErrorBox({ message }: { message: string | null }) {
  if (!message) return null;
  return (
    <p className="px-2.5 py-1.5 rounded-[8px] bg-error/12 border border-error/25 text-[11.5px] text-error break-words" role="alert">
      {message}
    </p>
  );
}

export function Footer({ busy, busyLabel, action, ready, onClose, destructive = false }: {
  busy: boolean;
  busyLabel: string;
  action: string;
  ready: boolean;
  onClose: () => void;
  /** The action erases something: its button takes the error colour instead of the accent. */
  destructive?: boolean;
}) {
  return (
    <div className="flex items-center justify-end gap-2">
      {busy && (
        <span className="flex items-center gap-1.5 mr-auto text-[11.5px] text-secondary" role="status">
          <Loader2 className="w-3.5 h-3.5 animate-spin" aria-hidden />
          {busyLabel}
        </span>
      )}
      <button type="button" className="push-button" disabled={busy} onClick={onClose}>
        Cancel
      </button>
      <button type="submit" className={destructive ? 'push-button text-error' : 'push-button primary'} disabled={!ready}>
        {action}
      </button>
    </div>
  );
}

type SettingsState =
  | { name: 'loading' }
  | { name: 'loaded'; settings: EmulatorSettings }
  | { name: 'failed'; message: string };

export function EditEmulatorDialog({ device, onClose, callDeviceTool, onSaved }: {
  /** The emulator being edited; the sheet is shown while there is one. */
  device: Device | null;
  onClose: () => void;
  callDeviceTool: CallDeviceTool;
  onSaved: (message: string) => void;
}) {
  const open = device !== null;
  const dialogRef = useModal(open);
  const [state, setState] = useState<SettingsState>({ name: 'loading' });
  const [form, setForm] = useState<EditForm | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const deviceId = device?.id ?? null;

  useEffect(() => {
    if (!deviceId) return undefined;
    let cancelled = false;
    setState({ name: 'loading' });
    setForm(null);
    setSaving(false);
    setError(null);
    callDeviceTool(deviceId, EDIT_TOOL, { format: 'json' })
      .then((result) => {
        if (cancelled) return;
        const settings = parseEmulatorSettings(result);
        setState({ name: 'loaded', settings });
        setForm(editForm(settings));
      })
      .catch((reason: unknown) => {
        if (!cancelled) setState({ name: 'failed', message: errorMessage(reason) });
      });
    return () => { cancelled = true; };
  }, [deviceId, callDeviceTool]);

  const settings = state.name === 'loaded' ? state.settings : null;
  const memoryOptions = useMemo(() => (settings ? memoryChoices(settings) : []).map((value) => ({
    value: String(value), label: sizeLabel(value),
  })), [settings]);
  const coreOptions = useMemo(() => (settings ? coreChoices(settings) : []).map((value) => ({
    value: String(value), label: value === 1 ? '1 core' : `${value} cores`,
  })), [settings]);
  const problem = settings && form ? editNameProblem(settings, form) : null;
  const ready = settings !== null && form !== null && canSave(settings, form) && !saving;

  async function save() {
    if (!device || !settings || !form || !ready) return;
    const args = editArguments(settings, form);
    if (!args) return;
    setSaving(true);
    setError(null);
    try {
      onSaved(replyText(await callDeviceTool(device.id, EDIT_TOOL, args), 'answer'));
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setSaving(false);
    }
  }

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    void save();
  }

  const update = (change: Partial<EditForm>) => setForm((current) => (current ? { ...current, ...change } : current));

  return (
    <dialog
      ref={dialogRef}
      id="edit-emulator-dialog"
      className="dialog"
      aria-labelledby="edit-emulator-title"
      aria-busy={saving || state.name === 'loading'}
      onCancel={(event) => {
        if (saving) event.preventDefault();
      }}
      onClose={onClose}
    >
      <form className="flex flex-col gap-4" onSubmit={handleSubmit}>
        <Header
          id="edit-emulator-title"
          icon={<SlidersHorizontal className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />}
          title={`Edit ${device?.name ?? 'Emulator'}`}
          subtitle="Used from its next start"
        />

        {state.name === 'loading' && (
          <p className="flex items-center gap-2 text-[12px] text-secondary">
            <Loader2 className="w-3.5 h-3.5 animate-spin" aria-hidden />
            Reading the emulator's settings on the Mac…
          </p>
        )}
        {state.name === 'failed' && (
          <p className="text-[12px] text-error break-words" role="alert">{state.message}</p>
        )}

        {settings && form && (
          <div className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-3 gap-y-2.5">
            <label htmlFor="edit-emulator-name" className="text-[12px] text-secondary text-right">Name</label>
            <input
              id="edit-emulator-name"
              type="text"
              className="mac-input w-full"
              value={form.name}
              maxLength={MAX_SIMULATOR_NAME * 2}
              spellCheck={false}
              autoComplete="off"
              disabled={saving}
              aria-invalid={problem !== null}
              aria-describedby={problem ? 'edit-emulator-name-problem' : undefined}
              onChange={(event) => update({ name: event.target.value })}
            />
            {problem && (
              <p id="edit-emulator-name-problem" className="col-start-2 -mt-1 text-[11px] text-error break-words">
                {problem}
              </p>
            )}

            <label htmlFor="edit-emulator-memory" className="text-[12px] text-secondary text-right">Memory</label>
            <MacSelect
              id="edit-emulator-memory"
              ariaLabel="Memory"
              value={String(form.memoryMB)}
              options={memoryOptions}
              disabled={saving}
              container={dialogRef}
              align="start"
              className="w-full"
              onValueChange={(value) => update({ memoryMB: Number(value) })}
            />

            <label htmlFor="edit-emulator-cores" className="text-[12px] text-secondary text-right">Processor</label>
            <MacSelect
              id="edit-emulator-cores"
              ariaLabel="Processor cores"
              value={String(form.cores)}
              options={coreOptions}
              disabled={saving}
              container={dialogRef}
              align="start"
              className="w-full"
              onValueChange={(value) => update({ cores: Number(value) })}
            />

            <span className="text-[12px] text-secondary text-right">Storage</span>
            <span className="text-[12px] text-secondary truncate" title="Growing the internal storage loses the emulator's recent data, so it is not changed here.">
              {sizeLabel(settings.storageMB)}, fixed
            </span>

            <span className="text-[12px] text-secondary text-right">Boot</span>
            <MacSegmentedControl<BootOption>
              value={form.boot}
              options={BOOT_OPTIONS}
              ariaLabel="Boot"
              onChange={(boot) => {
                if (!saving) update({ boot });
              }}
            />
            <p className="col-start-2 -mt-1 text-[11px] text-secondary break-words">
              {changesHardware(settings, form)
                ? 'The next start is a cold boot, since the saved state was made with other hardware.'
                : BOOT_EXPLANATIONS[form.boot]}
            </p>
          </div>
        )}

        <ErrorBox message={error} />
        <Footer busy={saving} busyLabel="Saving…" action="Save" ready={ready} onClose={onClose} />
      </form>
    </dialog>
  );
}

export function DuplicateEmulatorDialog({ device, devices, onClose, callDeviceTool, onDuplicated }: {
  /** The emulator being copied; the sheet is shown while there is one. */
  device: Device | null;
  /** Every device listed, so the copy's AVD ID can be checked against them. */
  devices: readonly Device[];
  onClose: () => void;
  callDeviceTool: CallDeviceTool;
  /** The copy was made; its id when the answer named one. */
  onDuplicated: (id: string | null) => void;
}) {
  const open = device !== null;
  const dialogRef = useModal(open);
  const [name, setName] = useState('');
  const [duplicating, setDuplicating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const deviceId = device?.id ?? null;
  // Taken IDs are read when the sheet opens, as on the Mac.
  const [taken, setTaken] = useState<Set<string>>(new Set());

  useEffect(() => {
    if (!deviceId || !device) return;
    const ids = takenAvdIds(devices);
    setTaken(ids);
    setName(suggestedCopyName(device.name, ids));
    setDuplicating(false);
    setError(null);
  }, [deviceId]);

  const problem = duplicateNameProblem(name, taken);
  const avd = avdId(name);
  const ready = duplicateArguments(name, taken) !== null && !duplicating;

  async function duplicate() {
    if (!device || !ready) return;
    const args = duplicateArguments(name, taken);
    if (!args) return;
    setDuplicating(true);
    setError(null);
    try {
      const answer = replyText(await callDeviceTool(device.id, DUPLICATE_TOOL, args), 'answer');
      onDuplicated(duplicatedId(answer));
    } catch (reason) {
      setError(errorMessage(reason));
    } finally {
      setDuplicating(false);
    }
  }

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    void duplicate();
  }

  return (
    <dialog
      ref={dialogRef}
      id="duplicate-emulator-dialog"
      className="dialog"
      aria-labelledby="duplicate-emulator-title"
      aria-busy={duplicating}
      onCancel={(event) => {
        if (duplicating) event.preventDefault();
      }}
      onClose={onClose}
    >
      <form className="flex flex-col gap-4" onSubmit={handleSubmit}>
        <Header
          id="duplicate-emulator-title"
          icon={<Copy className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />}
          title={`Duplicate ${device?.name ?? 'Emulator'}`}
          subtitle="A copy with its apps and data, shut down until you start it"
        />

        <div className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-3 gap-y-2.5">
          <label htmlFor="duplicate-emulator-name" className="text-[12px] text-secondary text-right">Name</label>
          <input
            id="duplicate-emulator-name"
            type="text"
            className="mac-input w-full"
            value={name}
            maxLength={MAX_SIMULATOR_NAME * 2}
            spellCheck={false}
            autoComplete="off"
            disabled={duplicating}
            aria-invalid={problem !== null}
            aria-describedby={problem ? 'duplicate-emulator-name-problem' : undefined}
            onChange={(event) => setName(event.target.value)}
          />
          {avd && avd !== name.trim() && (
            <>
              <span className="text-[12px] text-secondary text-right">AVD ID</span>
              <span className="text-[11.5px] font-mono text-secondary truncate select-text" aria-label="AVD ID">{avd}</span>
            </>
          )}
          {problem && (
            <p id="duplicate-emulator-name-problem" className="col-start-2 -mt-1 text-[11px] text-error break-words">
              {problem}
            </p>
          )}
        </div>

        <ErrorBox message={error} />
        <Footer busy={duplicating} busyLabel="Duplicating…" action="Duplicate" ready={ready} onClose={onClose} />
      </form>
    </dialog>
  );
}
