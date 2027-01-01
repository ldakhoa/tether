// Modal sheet for making a new simulator or Android emulator on the Mac, following Tether Mac's
// CreateSimulatorSheet: a platform (Apple or Android, when the Mac has an Android SDK), a device
// type grouped by family, an OS version or system image that runs it (newest first), and a name
// that follows the type until the person types their own. On Android the AVD ID made from the
// name is shown when it differs from it. The rules live in lib/newSimulator.ts.

import { browserPreview } from '../lib/browserPreview.ts';
import { Loader2 } from 'lucide-react';
import { DialogError, DialogFooter, DialogHeader, useModal } from '../ui/MacDialog.tsx';
import { useEffect, useMemo, useState } from 'react';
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
import { hostComputer, isLinuxHost } from '../lib/host.ts';
import { replyText } from '../lib/tools.ts';
import { MacSegmentedControl } from '../ui/MacControls.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { errorMessage } from '../types.ts';

type NewSimulatorDialogProps = {
  open: boolean;
  onClose: () => void;
} & ({
  /** Calls a tool that acts on the Mac (no device). */
  callHostTool: (tool: string, args: Record<string, unknown>) => Promise<RemoteResult>;
  onCreated: (id: string | null) => void;
  previewCatalog?: never;
  onCreatePreview?: never;
} | {
  /** A tab-local WebAssembly simulator needs neither a host tool nor a native runtime. */
  previewCatalog: SimulatorCatalog;
  onCreatePreview: (model: string, name: string) => void;
  callHostTool?: never;
  onCreated?: never;
});

type CatalogState =
  | { name: 'loading' }
  | { name: 'loaded'; catalog: SimulatorCatalog }
  | { name: 'failed'; message: string };

const EMPTY_FORM: NewSimulatorForm = { modelId: null, runtimeId: null, name: '', nameEdited: false };

const PLATFORM_OPTIONS: ReadonlyArray<{ value: NewDevicePlatform; label: string }> = [
  { value: 'apple', label: 'Apple' },
  { value: 'android', label: 'Android' },
];

export function NewSimulatorDialog({ open, onClose, callHostTool, onCreated, previewCatalog, onCreatePreview }: NewSimulatorDialogProps) {
  const dialogRef = useModal(open);
  const [catalogState, setCatalogState] = useState<CatalogState>({ name: 'loading' });
  const [form, setForm] = useState<NewSimulatorForm>(EMPTY_FORM);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Reads the types and OS versions afresh each time the sheet opens, as the Mac's sheet does.
  useEffect(() => {
    if (!open) return undefined;
    let cancelled = false;
    setCatalogState({ name: 'loading' });
    setForm(EMPTY_FORM);
    setCreating(false);
    setError(null);
    if (previewCatalog) {
      setCatalogState({ name: 'loaded', catalog: previewCatalog });
      setForm(initialForm(previewCatalog));
      return;
    }
    callHostTool('list_simulator_models', { format: 'json' })
      .then((result) => {
        if (cancelled) return;
        const catalog = parseSimulatorCatalog(result);
        setCatalogState({ name: 'loaded', catalog });
        setForm(initialForm(catalog));
      })
      .catch((reason: unknown) => {
        if (!cancelled) setCatalogState({ name: 'failed', message: errorMessage(reason) });
      });
    return () => { cancelled = true; };
  }, [open, callHostTool, previewCatalog]);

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
      if (onCreatePreview) {
        onCreatePreview(args.model, args.name);
        return;
      }
      const answer = replyText(await callHostTool('create_simulator', args), 'answer');
      onCreated(createdSimulatorId(answer));
    } catch (reason) {
      setError(errorMessage(reason));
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
      className="dialog device-form-dialog"
      aria-labelledby="new-simulator-title"
      aria-busy={creating || catalogState.name === 'loading'}
      onCancel={(event) => {
        if (creating) event.preventDefault();
      }}
      onClose={onClose}
    >
      <form className="flex flex-col gap-4" onSubmit={handleSubmit}>
        <DialogHeader id="new-simulator-title" title={labels.title} subtitle={previewCatalog || browserPreview
          ? 'Runs in this browser tab. Start it to install and launch the current build.'
          : `Made on the ${hostComputer()}, shut down until you start it`} />

        {catalogState.name === 'loading' && (
          <p className="flex items-center gap-2 text-[12px] text-secondary">
            <Loader2 className="w-3.5 h-3.5 animate-spin" aria-hidden />
            {browserPreview ? 'Reading device types…' : `Reading the device types on the ${hostComputer()}…`}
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
            {isLinuxHost() ? 'No iOS is installed for x86Sim yet. Install one with x86Sim.'
              : 'No installed OS can run a simulator. Install one in Xcode › Settings › Components on the Mac.'}
          </p>
        )}

        {catalog && platformReason && (
          <p className="text-[12px] text-secondary" role="status">{platformReason}</p>
        )}

        {catalog && model && (
          <div className="form-fields">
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
              {previewCatalog ? 'Runtime' : labels.runtime}
            </label>
            {runtimeOptions.length > 0 ? (
              <MacSelect
                id="new-simulator-runtime"
                ariaLabel={previewCatalog ? 'Runtime' : labels.runtime}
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

        <DialogError message={error} />
        <DialogFooter busyLabel={creating ? 'Creating…' : undefined} action="Create" ready={ready} onClose={onClose} />
      </form>
    </dialog>
  );
}
