// Modal sheet for making a new simulator or Android emulator on the Mac, following Tether Mac's
// CreateSimulatorSheet: a platform (Apple or Android, when the Mac has an Android SDK), a device
// type grouped by family, an OS version or system image that runs it (newest first), and a name
// that follows the type until the person types their own. On Android the AVD ID made from the
// name is shown when it differs from it. The rules live in lib/newSimulator.ts.

import { Loader2, Smartphone } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import type { RemoteResult } from '../types.ts';
import {
  MAX_SIMULATOR_NAME,
  avdId,
  canCreate,
  createArguments,
  createdSimulatorId,
  groupModels,
  initialForm,
  nameProblem,
  parseSimulatorCatalog,
  platformLabels,
  platformsIn,
  runtimesFor,
  selectModel,
  selectPlatform,
  setName,
  unavailableReason,
} from '../lib/newSimulator.ts';
import type { NewDevicePlatform, NewSimulatorForm, SimulatorCatalog } from '../lib/newSimulator.ts';
import { replyText } from '../lib/tools.ts';
import { MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';

interface NewSimulatorDialogProps {
  open: boolean;
  onClose: () => void;
  /** Calls a tool that acts on the Mac (no device). */
  callHostTool: (tool: string, args: Record<string, unknown>) => Promise<RemoteResult>;
  /** The simulator was made; its id when the answer named one. */
  onCreated: (id: string | null) => void;
}

type CatalogState =
  | { name: 'loading' }
  | { name: 'loaded'; catalog: SimulatorCatalog }
  | { name: 'failed'; message: string };

const EMPTY_FORM: NewSimulatorForm = { modelId: null, runtimeId: null, name: '', nameEdited: false };

const PLATFORM_OPTIONS: ReadonlyArray<{ value: NewDevicePlatform; label: string }> = [
  { value: 'apple', label: 'Apple' },
  { value: 'android', label: 'Android' },
];

export function NewSimulatorDialog({ open, onClose, callHostTool, onCreated }: NewSimulatorDialogProps) {
  const dialogRef = useRef<HTMLDialogElement>(null);
  const nameRef = useRef<HTMLInputElement>(null);
  const [catalogState, setCatalogState] = useState<CatalogState>({ name: 'loading' });
  const [form, setForm] = useState<NewSimulatorForm>(EMPTY_FORM);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    if (open) {
      if (!dialog.open) dialog.showModal();
    } else if (dialog.open) {
      dialog.close();
    }
  }, [open]);

  // Reads the types and OS versions afresh each time the sheet opens, as the Mac's sheet does.
  useEffect(() => {
    if (!open) return undefined;
    let cancelled = false;
    setCatalogState({ name: 'loading' });
    setForm(EMPTY_FORM);
    setCreating(false);
    setError(null);
    callHostTool('list_simulator_models', { format: 'json' })
      .then((result) => {
        if (cancelled) return;
        const catalog = parseSimulatorCatalog(result);
        setCatalogState({ name: 'loaded', catalog });
        setForm(initialForm(catalog));
      })
      .catch((reason: unknown) => {
        if (!cancelled) setCatalogState({ name: 'failed', message: messageOf(reason) });
      });
    return () => { cancelled = true; };
  }, [open, callHostTool]);

  const catalog = catalogState.name === 'loaded' ? catalogState.catalog : null;
  const platform = form.platform ?? 'apple';
  const labels = platformLabels(platform);
  const platforms = useMemo(() => (catalog ? platformsIn(catalog) : []), [catalog]);
  const groups = useMemo(() => (catalog ? groupModels(catalog, platform) : []).map((group) => ({
    label: group.label,
    options: group.models.map((model) => ({ value: model.id, label: model.name })),
  })), [catalog, platform]);
  const model = catalog?.models.find((candidate) => candidate.id === form.modelId) ?? null;
  const platformReason = catalog ? unavailableReason(catalog, platform) : null;
  const avd = platform === 'android' ? avdId(form.name) : null;
  const runtimeOptions = useMemo(() => (catalog ? runtimesFor(catalog, form.modelId) : []).map((runtime) => ({
    value: runtime.id, label: runtime.name,
  })), [catalog, form.modelId]);
  // An empty name only disables Create; anything else Tether would refuse is said under the field.
  const problem = form.name === '' ? null : nameProblem(form.name, platform);
  const ready = catalog !== null && canCreate(catalog, form) && !creating;

  async function create() {
    if (!catalog || !ready) return;
    const args = createArguments(catalog, form);
    if (!args) return;
    setCreating(true);
    setError(null);
    try {
      const answer = replyText(await callHostTool('create_simulator', args), 'answer');
      onCreated(createdSimulatorId(answer));
    } catch (reason) {
      setError(messageOf(reason));
    } finally {
      setCreating(false);
    }
  }

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    void create();
  }

  return (
    <dialog
      ref={dialogRef}
      id="new-simulator-dialog"
      className="dialog"
      aria-labelledby="new-simulator-title"
      aria-busy={creating || catalogState.name === 'loading'}
      onCancel={(event) => {
        if (creating) event.preventDefault();
      }}
      onClose={onClose}
    >
      <form className="flex flex-col gap-4" onSubmit={handleSubmit}>
        <div className="flex items-center gap-2.5">
          <div className="flex items-center justify-center w-9 h-9 rounded-xl bg-accent/14 text-accent flex-none">
            <Smartphone className="w-4.5 h-4.5" strokeWidth={1.85} aria-hidden />
          </div>
          <div className="min-w-0">
            <h2 id="new-simulator-title" className="text-[14px] font-semibold text-primary">
              {labels.title}
            </h2>
            <p className="text-[11.5px] text-secondary truncate">
              Made on the Mac, shut down until you start it
            </p>
          </div>
        </div>

        {catalogState.name === 'loading' && (
          <p className="flex items-center gap-2 text-[12px] text-secondary">
            <Loader2 className="w-3.5 h-3.5 animate-spin" aria-hidden />
            Reading the device types on the Mac…
          </p>
        )}
        {catalogState.name === 'failed' && (
          <p className="text-[12px] text-error break-words" role="alert">{catalogState.message}</p>
        )}
        {catalog && platforms.length > 1 && (
          <MacSegmentedControl<NewDevicePlatform>
            value={platform}
            options={PLATFORM_OPTIONS}
            ariaLabel="Platform"
            onChange={(next) => {
              if (!creating) setForm((current) => selectPlatform(catalog, current, next));
            }}
          />
        )}

        {catalog && platforms.length === 0 && (
          <p className="text-[12px] text-secondary">
            No installed OS can run a simulator. Install one in Xcode › Settings › Components on the Mac.
          </p>
        )}

        {catalog && platformReason && (
          <p className="text-[12px] text-secondary" role="status">{platformReason}</p>
        )}

        {catalog && model && (
          <div className="grid grid-cols-[auto_minmax(0,1fr)] items-center gap-x-3 gap-y-2.5">
            <label id="new-simulator-type-label" htmlFor="new-simulator-type" className="text-[12px] text-secondary text-right">
              {labels.device}
            </label>
            <MacSelect
              id="new-simulator-type"
              ariaLabel={labels.device}
              value={form.modelId}
              groups={groups}
              disabled={creating}
              container={dialogRef}
              align="start"
              className="w-full"
              onValueChange={(modelId) => setForm((current) => selectModel(catalog, current, modelId))}
            />

            {model.hardware && (
              <>
                <span className="text-[12px] text-secondary text-right">Hardware</span>
                <span className="text-[12px] text-secondary truncate">{model.hardware}</span>
              </>
            )}

            <label htmlFor="new-simulator-runtime" className="text-[12px] text-secondary text-right">
              {labels.runtime}
            </label>
            {runtimeOptions.length > 0 ? (
              <MacSelect
                id="new-simulator-runtime"
                ariaLabel={labels.runtime}
                value={form.runtimeId}
                options={runtimeOptions}
                disabled={creating}
                container={dialogRef}
                align="start"
                className="w-full"
                onValueChange={(runtimeId) => setForm((current) => ({ ...current, runtimeId }))}
              />
            ) : (
              <span className="text-[12px] text-secondary">{labels.noRuntime}</span>
            )}

            <label htmlFor="new-simulator-name" className="text-[12px] text-secondary text-right">
              Name
            </label>
            <input
              ref={nameRef}
              id="new-simulator-name"
              type="text"
              className="mac-input w-full"
              value={form.name}
              maxLength={MAX_SIMULATOR_NAME * 2}
              spellCheck={false}
              autoComplete="off"
              disabled={creating}
              aria-invalid={problem !== null}
              aria-describedby={problem ? 'new-simulator-name-problem' : undefined}
              onChange={(event) => {
                const name = event.target.value;
                setForm((current) => setName(catalog, current, name));
              }}
            />
            {avd && avd !== form.name.trim() && (
              <>
                <span className="text-[12px] text-secondary text-right">AVD ID</span>
                <span className="text-[11.5px] font-mono text-secondary truncate select-text" aria-label="AVD ID">{avd}</span>
              </>
            )}
            {problem && (
              <p id="new-simulator-name-problem" className="col-start-2 -mt-1 text-[11px] text-error break-words">
                {problem}
              </p>
            )}
          </div>
        )}

        {error && (
          <p className="px-2.5 py-1.5 rounded-[8px] bg-error/12 border border-error/25 text-[11.5px] text-error break-words" role="alert">
            {error}
          </p>
        )}

        <div className="flex items-center justify-end gap-2">
          {creating && (
            <span className="flex items-center gap-1.5 mr-auto text-[11.5px] text-secondary" role="status">
              <Loader2 className="w-3.5 h-3.5 animate-spin" aria-hidden />
              Creating…
            </span>
          )}
          <button type="button" className="push-button" disabled={creating} onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="push-button primary" disabled={!ready}>
            Create
          </button>
        </div>
      </form>
    </dialog>
  );
}

function messageOf(reason: unknown): string {
  return reason instanceof Error ? reason.message : String(reason);
}
