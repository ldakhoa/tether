import { MacDisclosure } from '../ui/MacCollapsible.tsx';
import { MacSelect } from '../ui/MacSelect.tsx';
import { MacCheckbox } from '../ui/MacControls.tsx';
import { useLayoutEffect, useRef, useState } from 'react';
import type { RefObject } from 'react';
import type { Connection } from '../lib/connection.ts';
import { flowSteps, isPress } from '../lib/flowCapture.ts';
import type { CaptureScreen, FlowCapture, ReplayStep } from '../lib/flowCapture.ts';
import { changeKey, changes } from '../lib/flowEffects.ts';
import type { Change } from '../lib/flowEffects.ts';
import { finishPass, inputNames, replayFlow } from '../lib/flowReplay.ts';
import type { Pass, Progress, ReplayNetwork, StepResult, Verification } from '../lib/flowReplay.ts';
import type { FrameSource, Mismatch } from '../lib/flowPictures.ts';
import { tapReasons } from '../lib/flowTaps.ts';
import { hostComputer } from '../lib/host.ts';
import { actionName, PictureDifference, StepImage, stepTitle } from './FlowPictures.tsx';
import { description } from './ExpectedChanges.tsx';

interface ReplayProps {
  mode: Pass;
  connection: Connection;
  screen: CaptureScreen;
  capture: FlowCapture;
  selection: ReturnType<FlowCapture['selection']>;
  launch: string;
  clear: boolean;
  canReset: boolean;
  installsBuild: boolean;
  onResetChange: (clear: boolean) => void;
  freshCommand: string | null;
  observe: boolean;
  verification: Verification | null;
  frame?: FrameSource;
  network?: ReplayNetwork;
  simulatorKeyboard: boolean;
  stop: RefObject<AbortController | null>;
  authorize?: () => Promise<boolean>;
  onStart: () => void;
  onFinish: (verification?: Verification) => void;
  onEdit: (index?: number, suggestedId?: string) => void;
  onReviewChecks: (index: number, unmet?: number[]) => void;
  onExport: () => void;
}

const phases = { checking: 'Checking', comparing: 'Comparing the screen before', running: 'Running', rotating: 'Waiting for rotation at', observing: 'Reading changes after', finished: 'Finished' };
const reachLabels = { delivered: 'Gesture sent', verified: 'Target confirmed', unchecked: 'Target not confirmed by device' };

function Evidence({ step, next, result, observed, proposed, fleet }: {
  step: ReplayStep; next?: ReplayStep; result: StepResult; observed?: Change[] | null; proposed?: Change[]; fleet: boolean;
}) {
  const unmet = fleet ? result.unmetIndices : undefined;
  const { reach, effect, state_change } = result.evidence;
  const required = isPress(step) ? changes(step.expect) : [];
  const followedByCheck = typeof next === 'object' && ('visible' in next || 'absent' in next);
  const note = result.checked !== undefined && observed ? `The control turned ${result.checked ? 'on' : 'off'} during capture and Match.`
    : observed === null ? 'The screen could not be compared. No change was inferred.'
    : observed?.length === 0 ? 'No stable change detected in the readable controls.'
    : observed?.length && !required.length && !followedByCheck ? 'The screen changed, but this run didn’t check what changed.' : '';
  return <>
    {unmet ? <p className="text-error">{unmet.length === 1 ? 'One check was not met.' : `${unmet.length} checks were not met.`}</p>
      : result.message && <p className="text-error break-words">{result.message}</p>}
    {state_change === 'already_satisfied' && <p>The switch was already set. No press was needed.</p>}
    {state_change === 'uncertain' && <p>Check the switch before trying again.</p>}
    {state_change === 'refused' && <p>The switch was not pressed.</p>}
    {reach && state_change !== 'uncertain' && <p>{reachLabels[reach]}{effect ? ` · change ${effect}` : followedByCheck ? ' · separate check follows' : ' · no change checked'}</p>}
    {reach === 'unchecked' && <p>The host didn’t return a target receipt. The gesture may have landed on another control.</p>}
    {reach === 'delivered' && isPress(step) && <p>{step.viewport
      ? 'A position has no control ID to confirm.' : 'The host didn’t confirm which control received the gesture.'}</p>}
    {note && <p className="text-primary">{note}</p>}
    {required.length > 0 && <MacDisclosure title={`Required changes (${required.length})`} defaultOpen={result.status === 'failed'}>
      <ul className="pl-3 break-words">{required.map((row, index) => <li key={changeKey(row)}>
        {unmet?.includes(index) && <strong className="text-error">Not met · </strong>}{description(row)}
      </li>)}</ul>
    </MacDisclosure>}
    {Boolean(proposed?.length) && <MacDisclosure title={`Optional checks in Preview (${proposed?.length})`}>
      <ul className="pl-3 break-words">{proposed?.map(row => <li key={changeKey(row)}>{description(row)}</li>)}</ul>
    </MacDisclosure>}
  </>;
}

function SkippedTaps({ capture, excluded, keep, onChange }: {
  capture: FlowCapture; excluded: number[]; keep: Set<number>; onChange: (chosen: Set<number>) => void;
}) {
  const [preview, setPreview] = useState(excluded[0]);
  const frame = capture.picture(preview);
  return <div className="flex flex-col gap-2 rounded-lg bg-control p-2">
    <p className="font-medium text-primary">{excluded.length} skipped {excluded.length === 1 ? 'tap' : 'taps'} · {excluded.length - keep.size} left out of YAML</p>
    <p>Check any recorded taps to restore in Edit. Verify the revised flow before saving.</p>
    <div className="flex gap-2">
      <div className="max-h-40 min-w-0 flex-1 space-y-2 overflow-auto">
        {excluded.map(position => {
          const tap = capture.tapDecision(position);
          return <label key={position} className="flex items-start gap-2" onMouseEnter={() => setPreview(position)} onFocus={() => setPreview(position)}>
            <MacCheckbox className="mt-0.5" checked={keep.has(position)} onChange={event => {
              const next = new Set(keep);
              if (event.target.checked) next.add(position); else next.delete(position);
              setPreview(position);
              onChange(next);
            }} />
            <span><strong className="text-primary">Keep tap {position + 1}</strong> · {tap && tapReasons[tap.reason]}</span>
          </label>;
        })}
      </div>
      <div className="w-1/4 text-center">{frame ? <StepImage frame={frame} small /> : 'No picture'}</div>
    </div>
  </div>;
}

export function ReplayFlow({ authorize, mode, connection, screen, capture, selection, launch, clear, canReset, installsBuild, onResetChange, freshCommand, observe, verification, frame, network, simulatorKeyboard, stop, onStart, onFinish, onEdit, onReviewChecks, onExport }: ReplayProps) {
  const [status, setStatus] = useState<'ready' | 'running' | 'passed' | 'failed' | 'stopped'>('ready');
  const [progress, setProgress] = useState<Progress>({ index: 0, phase: 'checking' });
  const [results, setResults] = useState<Map<number, StepResult>>(new Map());
  const [accepted, setAccepted] = useState<Set<number>>(new Set());
  const [scrolls, setScrolls] = useState<Set<number>>(new Set());
  const [keep, setKeep] = useState<Set<number>>(new Set());
  const retryTap = useRef<number | null>(null);
  const observing = useRef(false);
  const [restored, setRestored] = useState<number | null>(null);
  const [ready, setReady] = useState(false);
  const [fresh, setFresh] = useState(false);
  const [decision, setDecision] = useState<{ mismatch: Mismatch; proceed: () => void } | null>(null);
  const latest = useRef(screen);
  const fields = useRef<HTMLDivElement>(null);
  const { steps, positions, excluded } = selection;
  const actions = flowSteps(steps, launch, clear, selection.rotation);
  const names = inputNames(actions);
  const retained = new Set(steps.flatMap(step => typeof step === 'object' && 'type' in step && capture.fields.mode(step) ? [step.type.secret] : []));
  const offset = actions.length - steps.length;
  const matching = mode === 'match';
  const preceding = decision ? excluded.filter(position => position < positions[progress.index - offset]).at(-1) : undefined;
  const running = status === 'running';
  const title = matching ? 'Match' : 'Verify';
  const compare = matching && frame && capture.canObserve && capture.pictureCount > 0 && names.length === 0;

  useLayoutEffect(() => { latest.current = screen; }, [screen]);
  useLayoutEffect(() => {
    if ((matching && !frame && capture.pictureCount > 0) || (observing.current && !observe)) stop.current?.abort();
  }, [matching, frame, capture, stop, observe]);
  useLayoutEffect(() => {
    const hide = () => { if (document.hidden) stop.current?.abort(); };
    document.addEventListener('visibilitychange', hide);
    return () => {
      document.removeEventListener('visibilitychange', hide);
      stop.current?.abort();
      stop.current = null;
    };
  }, [connection, screen.deviceId, stop]);

  function restart(position: number | null = null) {
    setReady(false);
    setResults(new Map());
    setAccepted(new Set());
    setScrolls(new Set());
    setKeep(new Set());
    setRestored(position);
    setStatus('ready');
  }

  async function start() {
    const confirmation = fields.current;
    if (stop.current || document.hidden || !ready || !confirmation) return;
    if (authorize && (!await authorize() || stop.current || document.hidden || fields.current !== confirmation)) return;
    const inputs = capture.fields.forReplay(steps);
    for (const field of fields.current!.querySelectorAll<HTMLInputElement>('input[type=password]')) {
      if (!field.value) return;
      inputs.set(field.name, field.value);
    }
    const controller = new AbortController();
    stop.current = controller;
    observing.current = observe && !names.length;
    if (matching) capture.startMatch();
    const completed = new Map<number, StepResult>();
    onStart();
    setStatus('running');
    const decide = (mismatch: Mismatch) => new Promise<boolean>(resolve => {
      if (controller.signal.aborted || document.hidden) return resolve(false);
      const cancel = () => resolve(false);
      controller.signal.addEventListener('abort', cancel, { once: true });
      setDecision({ mismatch, proceed: () => {
        controller.signal.removeEventListener('abort', cancel);
        setDecision(null);
        resolve(!controller.signal.aborted && !document.hidden);
      } });
    });
    const outcome = await replayFlow({ connection, steps: actions, screen: () => latest.current, mode, inputs, observe, network, simulatorKeyboard, capture,
      pictures: compare ? { capture, frame, decide } : undefined,
      signal: controller.signal, progress: update => {
        setProgress(update);
        const result = update.result;
        if (result) {
          completed.set(update.index, result);
          setResults(new Map(completed));
        }
      } });
    if (stop.current !== controller) return;
    stop.current = null;
    setDecision(null);
    setStatus(outcome);
    onFinish(outcome === 'passed' ? finishPass(capture, mode, actions, completed) : undefined);
    const restore = retryTap.current;
    retryTap.current = null;
    if (restore !== null && outcome === 'stopped') {
      capture.chooseTaps(new Map([[restore, true]]));
      restart(restore);
    }
  }

  function edit() {
    if (keep.size) capture.chooseTaps(new Map([...keep].map(position => [position, true])));
    for (const [index, result] of results) {
      const position = positions[index - offset];
      if (position === undefined) continue;
      if (result.id && accepted.has(index)) capture.editPress(position, { id: result.id, matched: true, at: result.at });
      const press = actions[index];
      if (status === 'passed' && observe && result.checked !== undefined && accepted.has(index) && isPress(press)) {
        capture.applySwitch(position, press, result.checked);
      }
      if (result.listScroll && observe && scrolls.has(index) && (!result.id || accepted.has(index))) {
        capture.setListScroll(position - 1, result.listScroll);
      }
    }
    onEdit(positions[progress.index - offset] ?? 0);
  }

  if (status === 'ready' && !matching && fresh) return <>
    <p className="text-primary">Verify on a disposable device</p>
    {freshCommand ? <>
      <p>Preview and save this YAML. In the download folder, use a signed-in Fleet terminal with TETHER_HUB_URL set to this hub.
        The runner books a single-use device and releases it for deletion afterwards. This browser session stays open.</p>
      <code className="block select-all break-all rounded-lg bg-control p-2">{freshCommand}</code>
      {!installsBuild && <p>The test app must already be on the image. To install a build, open it in Fleet before capturing.</p>}
      {clear && <p className="text-error">The saved steps also clear app data after approval on the {hostComputer()}.</p>}
      <p>Check the result in the terminal. This separate run cannot mark the current session as verified.</p>
    </> : <p role="alert">The selected build or device is no longer available. Review the flow in Edit.</p>}
    <div className="flex flex-wrap justify-end gap-2">
      <button type="button" className="push-button" onClick={() => setFresh(false)}>Back to Verify</button>
      {freshCommand && <button type="button" className="push-button primary" onClick={onExport}>Preview YAML</button>}
    </div>
  </>;

  if (status === 'ready') return <>
    {!matching && <label className="flex flex-wrap items-center gap-2 text-primary">Starting state
      <MacSelect ariaLabel="Starting state" className="max-w-full" value={clear ? 'app' : 'keep'}
        options={[
          { value: 'keep', label: 'Keep app data' },
          { value: 'app', label: 'Clear app data here', disabled: !canReset },
          ...(connection.config?.fleetHub ? [{ value: 'device', label: 'New device in Fleet CLI…', disabled: !freshCommand }] : []),
        ]}
        onValueChange={value => {
          setReady(false);
          if (value === 'device') setFresh(true);
          else onResetChange(value === 'app');
        }} />
    </label>}
    {!matching && !canReset && <p>To clear app data, set the exact app ID in Edit and leave room for the clear step.</p>}
    {!matching && clear && <p>Clearing data also applies to Match and the saved YAML. Other apps and the simulator keychain stay as they are.</p>}
    {restored !== null && <p role="status" className="text-primary">Recorded tap {restored + 1} is back in the flow. Restore the starting state before replaying from the beginning.</p>}
    <p>{matching ? 'Replay positions and look for unique control IDs. You choose which replacements to keep.'
      : 'Run the edited steps with the same checks as the command line. A delivered touch alone doesn’t check what the app did.'}</p>
    {capture.pictureCount > 0 && <p>{compare ? 'Match compares available pictures before sending input. If the screen still differs after three seconds, replay pauses. Quick swipes and taps immediately after them aren’t compared.'
      : `${title} won’t compare step pictures on this pass.`}</p>}
    <p className="text-primary">This sends {actions.length} real {actions.length === 1 ? 'step' : 'steps'}{launch.trim() && <> including launch of <strong className="break-all">{launch.trim()}</strong></>}.{!clear && ' It won’t reset the app or its data.'}</p>
    {excluded.length > 0 && <p>Skipping {excluded.length} recorded {excluded.length === 1 ? 'tap' : 'taps'}. Go back to Edit to change this before replay.</p>}
    {selection.rotation && <p>Replay turns the device to {selection.rotation.replace('_', ' ')}. It won’t turn back automatically.</p>}
    {actions.some(step => typeof step === 'object' && 'type' in step && step.type.clear) && <p>Replacement steps overwrite the focused field. Enter the complete final text.</p>}
    {actions.includes('ime_action') && <p>Pressing the keyboard action can submit a form or move to another field.</p>}
    {actions.some(step => typeof step === 'object' && 'scroll' in step) && <p>Scroll steps look for the destination for up to 10 seconds. They may send more than one drag.</p>}
    {matching && observe && !names.length && actions.some(step => typeof step === 'object' && 'swipe' in step) && (
      <p>Match checks for moving lists before suggesting a scroll to the next tap. It still replays the original swipe.</p>
    )}
    {network && <p>{network.kind === 'emulator' ? 'Replay turns off airplane mode on this emulator.' : 'Replay releases this session’s offline filter.'} This happens before the first step, even if you later stop replay.</p>}
    {simulatorKeyboard && launch.trim() && <p>Before the first step, replay resets the simulator’s keyboard to its first language for new apps. Stopping won’t undo this.</p>}
    {clear && <p className="text-error">After approval on the {hostComputer()}, this pass stops the app and permanently clears its data before launch. Stopping replay cannot undo this.</p>}
    {names.length > 0 ? <p>Use test values only. They go to the focused field and may appear on screen. Only values marked Keep as Text are saved in YAML. ID matching and change suggestions are off for this run.</p>
      : observe && <p>Review observed changes after Match. After Verify, you can include them as checks in Preview YAML. If Verify can’t find a target, the page reads the screen for similar IDs.</p>}
    <div key={clear ? 'clear' : 'keep'} ref={fields} className="flex max-h-48 flex-col gap-2 overflow-auto" onInput={event => {
      setReady(Array.from(event.currentTarget.querySelectorAll('input')).every(field => field.checkValidity()));
    }}>
      {names.map(name => retained.has(name) ? <p key={name} className="break-all">{name} · Using field value kept in this tab</p>
        : <label key={name}>{name}<input className="mac-input w-full" required type="password" name={name} autoComplete="off" /></label>)}
      <label className="flex items-start gap-2 text-primary"><MacCheckbox required className="mt-0.5" />
        {clear ? 'It’s safe to delete this test app’s data and replay.' : 'I restored the starting screen and it’s safe to replay.'}</label>
    </div>
    <div className="flex flex-wrap justify-end gap-2">
      <button className="push-button" type="button" onClick={() => onEdit()}>Back to Edit</button>
      <button className="push-button primary" type="button" disabled={!ready} onClick={() => void start()}>Start {title}</button>
    </div>
  </>;

  if (decision) return <>
    <p role="status" className="text-primary">Paused before step {progress.index + 1} of {actions.length} · {actionName(actions[progress.index])}</p>
    <PictureDifference mismatch={decision.mismatch} positions={positions} offset={offset} />
    <div className="flex flex-wrap justify-end gap-2">
      <button type="button" className="push-button" onClick={() => stop.current?.abort()}>Stop Replay</button>
      {preceding !== undefined && <button type="button" className="push-button" onClick={() => {
        retryTap.current = preceding;
        stop.current?.abort();
      }}>Put Back Tap {preceding + 1} &amp; Retry…</button>}
      <button type="button" className="push-button primary" onClick={decision.proceed}>Continue Anyway</button>
    </div>
  </>;

  return <>
    <p role="status" className="text-primary">{progress.phase === 'network'
      ? running ? 'Checking the device network…' : status === 'failed' ? 'Network check failed. Check the network button and Mac host version. No steps ran.' : 'Stopped before the first step.'
      : progress.phase === 'keyboard'
      ? running ? 'Preparing the simulator keyboard…' : status === 'failed' ? 'Could not reset the keyboard. Check the session and Mac host version. No steps ran.' : 'Stopped before the first step.'
      : running ? `${phases[progress.phase]} step ${progress.index + 1} of ${actions.length}…`
      : `${title} ${status}${status === 'failed' ? ` at step ${progress.index + 1}` : ''}.`}</p>
    <progress aria-label="Steps completed" className="mac-progress w-full" max={actions.length} value={results.size} />
    {matching && status === 'passed' && excluded.length > 0 && <SkippedTaps capture={capture} excluded={excluded} keep={keep} onChange={setKeep} />}
    {running && clear && progress.phase === 'running' && progress.index === 0 && <p>Check the {hostComputer()} for a request to clear app data.</p>}
    <ol className="flex max-h-64 flex-col gap-2 overflow-auto">
      {[...results].reverse().map(([index, result]) => (
        <li key={index} className="border-b border-separator pb-1.5">
          <div className="flex gap-2 font-medium"><span className="min-w-0 break-words text-primary">{index + 1}. {index >= offset ? stepTitle(steps[index - offset]) : selection.rotation && index === offset - 1 ? `Rotate · ${selection.rotation.replace('_', ' ')}` : actionName(actions[index])}</span>
            <span className={result.status === 'failed' ? 'text-error' : 'text-secondary'}>{result.status}</span>
            <span className="ml-auto tabular-nums">{result.elapsed_ms} ms</span></div>
          <Evidence result={result} fleet={connection.config?.fleetHub === true} step={actions[index]} next={actions[index + 1]} observed={observe ? result.observed : undefined}
            proposed={isPress(actions[index]) ? verification?.additions.get(actions[index]) : undefined} />
          {connection.config?.fleetHub && !matching && status === 'failed' && result.status === 'failed'
            && isPress(actions[index]) && actions[index].expect && positions[index - offset] !== undefined &&
            <button type="button" className="push-button mt-1" onClick={() => onReviewChecks(positions[index - offset], result.unmetIndices)}>
              Edit Expected Changes…
            </button>}
          {observe && !running && Boolean(result.repairs?.length) && <div className="mt-1 space-y-1">
            <p>Similar IDs on the screen after failure. Select one to review before replacing the target.</p>
            <div className="flex flex-wrap gap-1">
              {result.repairs?.map(id => <button type="button" key={id} className="push-button max-w-full" title={id}
                onClick={() => onEdit(positions[index - offset], id)}><span className="truncate">{id}</span></button>)}
            </div>
          </div>}
          {observe && status === 'passed' && result.checked !== undefined && <label className="flex items-start gap-2 text-primary">
            <MacCheckbox className="mt-0.5" checked={accepted.has(index)} onChange={event => {
              const next = new Set(accepted);
              if (event.target.checked) next.add(index); else next.delete(index);
              setAccepted(next);
            }} />
            <span>Turn {result.checked ? 'on' : 'off'} during replay. Skip the tap if the control is already {result.checked ? 'on' : 'off'}.</span>
          </label>}
          {result.id && <label className="flex items-start gap-2 text-primary"><MacCheckbox disabled={running} className="mt-0.5" checked={accepted.has(index)}
            onChange={event => {
              const next = new Set(accepted);
              if (event.target.checked) next.add(index); else next.delete(index);
              setAccepted(next);
              if (!event.target.checked && scrolls.has(index)) {
                const revised = new Set(scrolls);
                revised.delete(index);
                setScrolls(revised);
              }
            }} /><span className="break-all">Use ID {result.id}{result.at && ' at ' + result.at.map(n => Math.round(n * 100) + '%').join(', ')}</span></label>}
          {result.listScroll && observe && status === 'passed' && <label className="flex items-start gap-2 text-primary">
            <MacCheckbox className="mt-0.5" checked={scrolls.has(index)} onChange={event => {
              const revised = new Set(scrolls);
              if (event.target.checked) {
                revised.add(index);
                if (result.id) setAccepted(new Set(accepted).add(index));
              } else revised.delete(index);
              setScrolls(revised);
            }} />
            <span className="break-all">Replace swipe {index} with a scroll {result.listScroll.scroll.direction} to ID: {result.listScroll.scroll.until.id}. Use this ID for the tap.</span>
          </label>}
        </li>
      ))}
    </ol>
    {status === 'stopped' && <p>An action already sent may still finish. Restore the starting state before trying again.</p>}
    <div className="flex flex-wrap justify-end gap-2">
      {running ? <button type="button" className="push-button" onClick={() => stop.current?.abort()}>Stop Replay</button> : <>
        {status !== 'passed' && <button type="button" className="push-button" onClick={() => restart()}>Start Again…</button>}
        <button type="button" className="push-button" onClick={edit}>{accepted.size || keep.size || (observe && scrolls.size) ? 'Apply and Edit' : 'Back to Edit'}</button>
        {!matching && <button type="button" className="push-button primary" onClick={onExport}>{status === 'passed' ? 'Preview YAML' : 'Export Anyway…'}</button>}
      </>}
    </div>
  </>;
}
