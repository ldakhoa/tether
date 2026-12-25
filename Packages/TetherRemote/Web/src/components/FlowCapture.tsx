import { ListChecks, Pause, Play, Trash2 } from 'lucide-react';
import { useCallback, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import type { ReactNode } from 'react';
import type { Connection } from '../lib/connection.ts';
import { FlowCapture, HISTORY_LIMIT, STEP_LIMIT, canClearApp, flowFile, inputNameError, isPress, matchTargets, viewport } from '../lib/flowCapture.ts';
import type { Action, CaptureBuild, CaptureScreen, FlowInput } from '../lib/flowCapture.ts';
import { withChecks } from '../lib/flowChecks.ts';
import { changes, effectSample, observeChanges } from '../lib/flowEffects.ts';
import { FlowKeyboard, readKeyboard, type KeyboardStatus } from '../lib/flowKeyboard.ts';
import { canTakePicture, samePicture, takePicture } from '../lib/flowPictures.ts';
import type { FrameSource, Picture } from '../lib/flowPictures.ts';
import { tapReasons, watchScroll } from '../lib/flowTaps.ts';
import { holdStream } from '../lib/streamHold.ts';
import type { ElementTree, Rect } from '../types.ts';
import { copyText, saveBlob } from '../lib/saving.ts';
import { freshDeviceCommand, readTree } from '../lib/flowReplay.ts';
import type { Pass, ReplayNetwork, Verification } from '../lib/flowReplay.ts';
import { ReplayFlow } from './ReplayFlow.tsx';
import { STEP_PAGE, StepImage, StepPages, StepRange, stepTitle } from './FlowPictures.tsx';
import { ExpectedChanges, ObservedChanges } from './ExpectedChanges.tsx';
import { checkLabel } from '../lib/flowLabels.ts';
import { AfterTap, ExpectedLabels } from './AfterTap.tsx';

interface CaptureProps {
  automatic?: { draft: { capture: FlowCapture }; check: () => Promise<boolean>; valid: () => boolean };
  connection: Connection;
  frame: FrameSource;
  screen: CaptureScreen;
  canMatch: boolean;
  canReplay: boolean;
  network?: ReplayNetwork;
  keyboardDevice?: 'ios' | 'android';
  kept: boolean;
  build: CaptureBuild | null;
  onClose: () => void;
}

function Sheet({ title, onCancel, children }: { title: string; onCancel: () => void; children: ReactNode }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const box = dialog.current!;
    box.showModal();
    return () => box.close();
  }, []);
  return (
    <dialog ref={dialog} className="dialog w-[min(540px,calc(100vw-32px))]!"
      aria-labelledby="flow-title" onCancel={(event) => { event.preventDefault(); onCancel(); }}>
      <div className="flex flex-col gap-3 text-[12px] leading-relaxed text-secondary">
        <div className="flex items-center gap-2.5">
          <div className="flex items-center justify-center w-9 h-9 rounded-xl bg-accent/14 text-accent">
            <ListChecks className="w-4.5 h-4.5" aria-hidden />
          </div>
          <h2 id="flow-title" className="text-[14px] font-semibold text-primary">{title}</h2>
        </div>
        {children}
      </div>
    </dialog>
  );
}

export function FlowCaptureLayer(props: CaptureProps) {
  const [capture, setCapture] = useState<FlowCapture | null>(null);
  const [coordinates, setCoordinates] = useState(false);
  const [suggest, setSuggest] = useState(false);
  const [pictures, setPictures] = useState(false);
  const [detect, setDetect] = useState(false);
  const [remember, setRemember] = useState(false);
  const [matchLabels, setMatchLabels] = useState(false);
  const canDetect = props.canMatch && !!props.keyboardDevice;
  if (props.automatic) return <CaptureBar {...props} capture={props.automatic.draft.capture}
    suggest={false} pictures={false} detect={false} stopDetecting={() => {}} remember={false} />;
  if (capture) return <CaptureBar {...props} capture={capture} suggest={suggest} pictures={pictures && props.canMatch}
    matchLabels={matchLabels} detect={detect} stopDetecting={() => setDetect(false)} remember={remember && canDetect} />;
  return (
    <Sheet title="Capture Flow" onCancel={props.onClose}>
      <p>Turn actions you send to this device into a test you can run with <code>tether flow</code>. Steps stay in this tab until you save them. Leaving this device or losing the connection discards them.</p>
      {props.canMatch && <p>Choose <strong>Match Next</strong> before a tap to look up the control’s accessibility identifier. Without a match, touches are omitted unless you include positions.</p>}
      {props.canMatch && <label className="flex items-start gap-2">
        <input className="mt-0.5" type="checkbox" checked={matchLabels} onChange={event => setMatchLabels(event.target.checked)} />
        <span><strong className="text-primary">Match by label when an ID is missing</strong><br />Match Next can save a unique label verbatim in the flow. Use test screens only. Review labels before sharing.</span>
      </label>}
      {props.canMatch && <label className="flex items-start gap-2">
        <input className="mt-0.5" type="checkbox" checked={suggest} onChange={(event) => setSuggest(event.target.checked)} />
        <span><strong className="text-primary">Suggest expected changes</strong><br />Read the screen twice after a matched press. Match also checks for swipes that can scroll to an ID. Suggestions may include private labels. Choose checks individually or include observed changes after Verify.</span>
      </label>}
      {props.canMatch && <label className="flex items-start gap-2">
        <input className="mt-0.5" type="checkbox" checked={pictures} onChange={event => setPictures(event.target.checked)} />
        <span><strong className="text-primary">Keep step pictures in this tab</strong><br />Compare screens, review skipped taps and pick labels after a tap. Pictures and labels may show personal data. Use test screens only. Pictures stay in this tab. Only labels you choose go in the file.</span>
      </label>}
      {(canDetect || detect) && <label className="flex items-start gap-2">
        <input className="mt-0.5" type="checkbox" checked={detect} onChange={event => setDetect(event.target.checked)} />
        <span><strong className="text-primary">Detect on-screen keys</strong><br />{canDetect
          ? 'Check keyboard bounds during capture. Group recognized keys into a private input and add Done or Search only if the keyboard closes. Wait for each check before tapping.'
          : 'Detection is unavailable. Turn it off to start capture.'}</span>
      </label>}
      {(canDetect || remember) && <label className="flex items-start gap-2">
        <input className="mt-0.5" type="checkbox" checked={remember} onChange={event => setRemember(event.target.checked)} />
        <span><strong className="text-primary">Keep matched field values in this tab</strong><br />{canDetect
          ? 'Test data only. Read the screen twice after typing pauses. Wait for confirmation before Done or Search. Only input names go in YAML unless you choose Keep as Text.'
          : 'Field reading is unavailable. Turn it off to start capture.'}</span>
      </label>}
      <label className="flex items-start gap-2 text-primary">
        <input className="mt-0.5" type="checkbox" checked={coordinates} onChange={(event) => setCoordinates(event.target.checked)} />
        Include positions for swipes and unmatched touches
      </label>
      <p>Positions can reveal keyboard or PIN taps. Choose Group Keys before touching the on-screen keyboard, or pause. Computer keystrokes and pasted text become placeholders. The file never includes pictures or links.</p>
      <div className="flex justify-end gap-2">
        <button type="button" className="push-button" onClick={props.onClose}>Cancel</button>
        <button type="button" className="push-button primary" disabled={(detect || remember) && !canDetect} onClick={() => setCapture(new FlowCapture(coordinates))}>Start Capture</button>
      </div>
    </Sheet>
  );
}

function FieldValue({ capture, steps, index, connection, deviceId, canRead }: {
  capture: FlowCapture; steps: readonly Action[]; index: number; connection: Connection; deviceId: string; canRead: boolean;
}) {
  const [reading, setReading] = useState(false);
  const [error, setError] = useState('');
  const token = useRef(0);
  useLayoutEffect(() => {
    setReading(false);
    setError('');
    const hide = () => {
      if (!document.hidden) return;
      token.current++;
      setReading(false);
    };
    document.addEventListener('visibilitychange', hide);
    return () => {
      token.current++;
      document.removeEventListener('visibilitychange', hide);
    };
  }, [capture, connection, steps, index, deviceId, canRead]);
  const step = steps[index];
  if (typeof step !== 'object' || !('type' in step) || !step.type.clear) return null;
  const mode = capture.fields.mode(step);
  const source = canRead && capture.fields.source(steps, index);
  async function read() {
    if (!source || document.hidden || reading) return;
    const request = ++token.current;
    setReading(true);
    setError('');
    const tree = await readTree(connection, deviceId).catch(() => null);
    if (token.current !== request || document.hidden) return;
    setReading(false);
    if (!tree || !capture.readField(steps, index, tree)) {
      setError('Couldn’t confirm the complete value of the same focused, nonsecure field. Supply it at replay instead.');
    }
  }
  function change(next: 'text' | 'secret' | 'forget') {
    if (!capture.changeField(index, next)) setError('Separate shared input names first. Text cannot include variable references or another private value.');
  }
  if (!mode && !source) return null;
  return <div className="space-y-2 rounded-lg bg-control p-2">
    {mode ? <>
      <p>Match and Verify will use the field value kept in this tab. {mode === 'text'
        ? 'It will be visible in the YAML file.' : 'Only the name goes in YAML. Keep as Text includes the value in the file.'}</p>
      <div className="flex flex-wrap gap-2">
        <button type="button" className="push-button" onClick={() => change(mode === 'text' ? 'secret' : 'text')}>
          {mode === 'text' ? 'Make Secret' : 'Keep as Text'}
        </button>
        <button type="button" className="push-button" onClick={() => change('forget')}>Forget Value</button>
      </div>
    </> : <>
      <p>Read the current screen once to keep the final value of <code className="break-all">{source}</code> in this tab for replay. Use only on test data. By default, YAML includes just the input name.</p>
      <button type="button" className="push-button" disabled={reading} onClick={() => void read()}>{reading ? 'Reading…' : 'Read Focused Field'}</button>
    </>}
    {error && <p role="status" className="text-error">{error}</p>}
  </div>;
}

function CaptureBar({ connection, frame, screen, canMatch, canReplay, network, kept, keyboardDevice, build,
  onClose, automatic, capture, suggest, pictures, detect, stopDetecting, remember, matchLabels = false }: CaptureProps & {
  capture: FlowCapture; matchLabels?: boolean; suggest: boolean; pictures: boolean; detect: boolean; stopDetecting: () => void; remember: boolean;
}) {
  const { steps, paused, grouping, matching, omitted, dropped, refused } = useSyncExternalStore(capture.subscribe, capture.getSnapshot);
  const [page, setPage] = useState<'capture' | 'edit' | 'range' | 'after' | 'changes' | 'export' | 'discard' | Pass>('capture');
  const [initialLabel, setInitialLabel] = useState<string>();
  const [unmetIndices, setUnmetIndices] = useState<number[]>();
  const [running, setRunning] = useState(false);
  const [verified, setVerified] = useState<(Verification & { draft: typeof steps }) | null>(null);
  const [includeChanges, setIncludeChanges] = useState(false);
  const [exportNotice, setExportNotice] = useState('');
  const preview = useRef<HTMLTextAreaElement>(null);
  const [name, setName] = useState('Captured flow');
  const [tags, setTags] = useState('');
  const [launch, setLaunch] = useState(build?.bundleId ?? '');
  const [clear, setClear] = useState(false);
  const [index, setIndex] = useState(0);
  const [selector, setSelector] = useState('');
  const [operation, setOperation] = useState('visible');
  const [notice, setNotice] = useState('');
  const [reading, setReading] = useState(false);
  const request = useRef(0);
  const observing = useRef(-1);
  const before = useRef<ReturnType<typeof effectSample>>(null);
  const pendingPicture = useRef<{ picture: Picture; time: number } | null>(null);
  const { deviceId, streamId, orientation, displayRevision, pointWidth, pointHeight } = screen;
  const full = steps.length >= HISTORY_LIMIT;
  const offset = index - index % STEP_PAGE;
  const replay = page === 'match' || page === 'verify';
  const canClear = canClearApp(launch, build);
  const stopReplay = useRef<AbortController | null>(null);
  const keyboard = useRef<FlowKeyboard | null>(null);
  const [keyboardStatus, setKeyboardStatus] = useState<KeyboardStatus>('checking');

  // A new stream would end the gesture, the typing and the reading of the screen under way.
  useLayoutEffect(() => (paused ? undefined : holdStream(deviceId)), [deviceId, paused]);

  useLayoutEffect(() => {
    if (!detect || paused || grouping) return;
    const display = { deviceId, streamId, orientation, displayRevision, pointWidth, pointHeight };
    if (!canMatch || !keyboardDevice || refused || document.hidden) {
      setKeyboardStatus('unavailable');
      return;
    }
    const watcher = new FlowKeyboard(display, () => readKeyboard(connection, display), setKeyboardStatus, confirmed => {
      const current = capture.getSnapshot();
      if (current.paused || current.grouping || current.refused || document.hidden) return;
      capture.receive({ deviceId, action: confirmed ? 'ime_action' : 'unsupported' }, display, performance.now());
      setNotice(confirmed ? 'Keyboard action added' : 'Keyboard action not confirmed. Check in Review.');
    });
    keyboard.current = watcher;
    return () => {
      watcher.stop();
      keyboard.current = null;
    };
  }, [detect, paused, grouping, refused, canMatch, keyboardDevice, capture, connection,
    deviceId, streamId, orientation, displayRevision, pointWidth, pointHeight]);

  const preparePicture = useCallback((tree: ElementTree) => {
    if (!pictures || !capture.canPhotograph || document.hidden) return;
    const display = { deviceId, streamId, orientation, displayRevision, pointWidth, pointHeight };
    const size = viewport(display);
    const picture = canTakePicture(tree, size) ? takePicture(frame, display, size) : null;
    const time = performance.now();
    capture.preparePicture(tree, size, picture, time);
    pendingPicture.current = picture ? { picture, time } : null;
  }, [capture, pictures, frame, deviceId, streamId, orientation, displayRevision, pointWidth, pointHeight]);

  useLayoutEffect(() => {
    if (clear && !canClear) {
      setClear(false);
      setVerified(null);
      capture.forgetObservations();
      setPage('edit');
    }
    if (replay && (!canReplay || (clear && !canClear))) {
      stopReplay.current?.abort();
      setRunning(false);
      setPage('edit');
    }
  }, [replay, canReplay, clear, canClear, capture]);

  useLayoutEffect(() => {
    let motion: { area: Rect; token: number; time: number } | undefined;
    let recent: { picture: Picture; token: number; time: number } | undefined;
    const cancelMatch = () => {
      request.current++;
      pendingPicture.current = null;
      motion = undefined;
      recent = undefined;
      setReading(false);
      setNotice('');
    };
    cancelMatch();
    const stopInput = connection.on('flowInput', (event: FlowInput) => {
      if (automatic && !automatic.valid()) return;
      if ('deviceId' in event ? event.deviceId !== deviceId : event.streamId !== streamId || event.displayRevision !== displayRevision) return;
      const now = performance.now();
      const previous = capture.getSnapshot();
      const filter = detect && !previous.grouping;
      const input = filter && keyboard.current ? keyboard.current.filter(event, now)
        : filter && 'touches' in event ? (event.touches.some(touch => touch.phase === 'began')
          ? { deviceId, action: 'unclassified' as const } : null) : event;
      const pending = pendingPicture.current ?? (recent && recent.token === request.current && now - recent.time <= 350 ? recent : null);
      const moving = motion && motion.token === request.current && now - motion.time <= 160 ? motion.area : undefined;
      cancelMatch();
      if (!input) {
        before.current = null;
        return;
      }
      const display = { deviceId, streamId, orientation, displayRevision, pointWidth, pointHeight };
      const start = 'action' in input ? input.action !== 'private' && input.action !== 'unsupported' && input.action !== 'unclassified'
        : input.touches[0]?.phase === 'began';
      const live = pending && start && pictures && !document.hidden && capture.canPhotograph && now - pending.time < 10000
        && takePicture(frame, display, viewport(display));
      capture.receive(input, display, now, live && samePicture(pending.picture, live) ? pending.picture : undefined, moving);
      const state = capture.getSnapshot();
      if (remember && !document.hidden && capture.canReadTyping) {
        const token = request.current;
        const active = () => token === request.current && !document.hidden;
        setNotice('Checking field…');
        void capture.readTyping(() => readTree(connection, deviceId), active).then(saved => {
          if (active()) setNotice(saved ? 'Value kept for replay' : 'Supply input at replay');
        });
      }
      if (state.matching) return;
      const sample = before.current;
      before.current = null;
      const press = state.steps.at(-1);
      if (previous.steps === state.steps || state.paused || !capture.canObserve) return;
      const current = request.current;
      const active = () => current === request.current && !document.hidden && capture.canObserve;
      if (pictures && typeof press === 'object' && 'swipe' in press && press.swipe.duration_ms < 300) {
        void watchScroll(press.swipe, press.viewport, () => readTree(connection, deviceId), active, area => {
          motion = area ? { area, token: current, time: performance.now() } : undefined;
        }).catch(() => { if (active()) motion = undefined; });
      }
      if (!isPress(press)) return;
      const last = capture.picture(state.steps.length - 1);
      if (last && 'tap' in press) recent = { picture: last.picture, token: current, time: now };
      if (!sample || !previous.matching || press.viewport) {
        if (pictures && capture.canPhotograph && 'tap' in press) setNotice('Reading tap result…');
        return;
      }
      observing.current = current;
      setNotice('Checking changes…');
      setReading(true);
      void observeChanges(sample, () => readTree(connection, deviceId), active, undefined, pictures ? preparePicture : undefined).then(rows => {
        if (!active()) return;
        capture.suggest(press, rows);
        setNotice(rows.length ? 'Suggestions ready in Review' : 'No stable changes found');
      }).catch(() => {
        if (active()) setNotice('Couldn’t check changes');
      }).finally(() => {
        if (current === request.current) setReading(false);
      });
    });
    const stopRefused = connection.on('inputRefused', (event: { deviceId: string }) => {
      if ((automatic && !automatic.valid()) || event.deviceId !== deviceId || capture.getSnapshot().paused) return;
      cancelMatch();
      before.current = null;
      capture.refused();
    });
    const pauseHidden = () => {
      if (document.hidden) {
        cancelMatch();
        before.current = null;
        capture.setPaused(true);
      }
    };
    document.addEventListener('visibilitychange', pauseHidden);
    return () => {
      request.current++;
      pendingPicture.current = null;
      before.current = null;
      stopInput();
      stopRefused();
      capture.screenChanged();
      document.removeEventListener('visibilitychange', pauseHidden);
    };
  }, [automatic, capture, connection, canMatch, deviceId, streamId, orientation, displayRevision, pointWidth, pointHeight, pictures, frame, preparePicture, detect, remember]);

  useLayoutEffect(() => {
    if (!pictures || paused || !capture.canPhotograph) return;
    const token = request.current;
    let cancelled = false;
    const active = () => !cancelled && token === request.current && !document.hidden && capture.canPhotograph;
    const timer = setTimeout(() => {
      if (!active() || token === observing.current) return;
      void readTree(connection, deviceId).then(tree => {
        if (active()) preparePicture(tree);
      }).catch(() => {}).finally(() => {
        if (cancelled || token !== request.current) return;
        const ready = capture.afterTap(steps.length - 1);
        setNotice(value => value === 'Reading tap result…' ? (ready ? 'Tap result ready' : 'Tap picture unavailable') : value);
      });
    }, 450);
    return () => { cancelled = true; clearTimeout(timer); };
  }, [capture, connection, pictures, deviceId, preparePicture, paused, grouping, steps, omitted]);

  function pause(value: boolean) {
    if (!value) setVerified(null);
    request.current++;
    pendingPicture.current = null;
    before.current = null;
    setReading(false);
    setNotice('');
    capture.setPaused(value);
  }

  async function match() {
    pendingPicture.current = null;
    if (matching) {
      before.current = null;
      capture.matchNext([]);
      setNotice('');
      return;
    }
    const current = ++request.current;
    setReading(true);
    setNotice('');
    try {
      const tree = await readTree(connection, deviceId);
      if (current !== request.current) return;
      const targets = matchTargets(tree, screen, matchLabels && capture.canObserve);
      preparePicture(tree);
      const available = targets.some(target => target.id || target.label);
      before.current = suggest && available && capture.canObserve ? effectSample(tree) : null;
      capture.matchNext(targets, performance.now());
      if (!available) setNotice(matchLabels && capture.canObserve ? 'No unique identifiers or safe labels on this screen.' : 'No unique identifiers on this screen.');
      else if (capture.canObserve && !steps.length && targets.some(target => target.focused)) setNotice('Type within 3 seconds to include a tap on the focused field.');
      else if (suggest && !capture.canObserve) setNotice('Suggestions off after private or refused input');
    } catch {
      if (current === request.current) setNotice('Couldn’t read the controls.');
    } finally {
      if (current === request.current) setReading(false);
    }
  }

  async function review() {
    if (automatic && !await automatic.check()) return;
    pause(true);
    setIndex(Math.max(0, steps.length - 1));
    setPage('edit');
  }

  function selectStep(position: number) {
    setIndex(position);
    setOperation('visible');
    setSelector('');
  }

  const selected = steps[index];
  const next = steps[index + 1];
  const passed = verified?.draft === steps;
  const observations = suggest && canMatch && capture.canObserve;
  const verifiedChanges = observations && passed ? verified : null;
  const candidates = observations && isPress(selected) ? capture.candidates(selected) : undefined;
  const selectedFrame = capture.picture(index);
  const result = capture.afterTap(index);
  const labels = result?.checks.map(checkLabel) ?? [];
  const missing = new Set(result?.checks.flatMap(check => 'absent' in check ? [check.absent.label] : []));
  const tap = capture.tapDecision(index);
  const selection = useMemo(() => paused ? capture.selection() : { steps: [], positions: [], excluded: [], rotation: undefined }, [capture, paused, steps]);
  const startup = (clear ? 2 : launch.trim() ? 1 : 0) + Number(Boolean(selection.rotation));
  const remaining = STEP_LIMIT - selection.steps.length - startup;
  const openResult = (label?: string) => { setInitialLabel(label); setPage('after'); };
  const canReplace = selected && typeof selected === 'object' && ('tap' in selected || 'long_press' in selected || 'pinch' in selected);
  const canRename = typeof selected === 'object' && 'type' in selected;
  const rename = operation === 'secret';
  const renameError = rename && selector ? inputNameError(steps, index, selector.trim(), capture.fields) : null;
  const validSelector = selector.trim() && !selector.includes('${');
  const canEdit = validSelector && tap?.kept !== false && (rename ? canRename && !renameError : operation === 'target' ? canReplace : !full && remaining > 0);
  function applyEdit() {
    if (!canEdit) return;
    if (rename) {
      capture.renameInput(index, selector.trim());
      setSelector('');
      return;
    }
    const target = { id: selector.trim() };
    if (operation === 'target' && isPress(selected)) {
      capture.editPress(index, target);
      setSelector('');
      return;
    }
    if (operation === 'target' && canReplace) {
      if ('pinch' in selected) capture.replace(index, { pinch: { ...selected.pinch, target } });
    } else {
      const position = Math.min(index + 1, steps.length);
      const check = operation.endsWith('Label') ? { label: selector.trim(), exact: true as const } : target;
      capture.splice(position, 0, operation.startsWith('absent') ? { absent: check } : { visible: check });
      setIndex(position);
    }
    setSelector('');
  }

  const reviewing = page === 'edit' || page === 'export' || replay;
  const additions = page === 'export' && includeChanges ? verifiedChanges?.additions : undefined;
  const file = useMemo(() => {
    if (!reviewing || remaining < 0) return null;
    const actions = additions ? selection.steps.map(step => isPress(step) ? withChecks(step, additions) : step) : selection.steps;
    return flowFile(name, tags, actions, launch, clear, selection.rotation, capture.fields);
  }, [reviewing, remaining, name, tags, selection, launch, clear, additions, capture]);
  const canReset = useMemo(() => page === 'verify' && canClear && (clear || (remaining > 0
    && !flowFile(name, tags, selection.steps, launch, true, selection.rotation, capture.fields).tooLarge)),
  [page, canClear, clear, remaining, name, tags, selection, launch, capture]);
  const showExport = async () => {
    if (automatic && !await automatic.check()) return;
    setExportNotice(''); setIncludeChanges(false); setPage('export'); };
  const note = [dropped ? `${dropped} older steps dropped` : '', omitted ? `${omitted} omitted` : '', refused ? 'Input refused' : ''].filter(Boolean).join(' · ');
  const validLaunch = !launch.trim() || /^[A-Za-z0-9_][A-Za-z0-9_.-]*$/.test(launch.trim());
  const canRun = validLaunch && selection.steps.length > 0 && remaining >= 0 && !file?.tooLarge && (!clear || canClear);
  useLayoutEffect(() => {
    if (replay && !canRun) {
      stopReplay.current?.abort();
      setRunning(false);
      setPage('edit');
    }
  }, [replay, canRun]);
  function changeStartup(identifier: string, reset: boolean) {
    if (reset && !canClearApp(identifier, build)) return;
    setLaunch(identifier);
    setClear(reset);
    setVerified(null);
    capture.forgetObservations();
  }
  return (
    <>
      <div className="flex flex-none flex-wrap items-center gap-2 border-b border-separator bg-control px-4 py-1.5 text-[12px] text-secondary">
        <span className="flex items-center gap-1.5 flex-1" role="status">
          <span className={`w-2 h-2 rounded-full ${paused ? 'bg-secondary' : 'bg-error'}`} />
          {paused ? 'Flow paused' : grouping ? 'Grouping keys' : 'Capturing flow'} · {steps.length} {steps.length === 1 ? 'step' : 'steps'}
          {pictures && ` · ${capture.canObserve ? `${capture.pictureCount} ${capture.pictureCount === 1 ? 'picture' : 'pictures'}` : 'Pictures off'}`}
          {detect && !paused && !grouping && ` · ${{
            checking: 'Checking keyboard… Wait before tapping', confirming: 'Checking dismissal…',
            unavailable: 'Keyboard unknown. Touches skipped', ready: 'No keyboard detected', visible: 'Grouping detected keys',
          }[keyboardStatus]}`}
          {note && ` · ${note}`}{notice && ` · ${notice}`}
        </span>
        {canMatch && !paused && !grouping && <button type="button" className="push-button" disabled={reading}
          onClick={() => void match()}>
          {reading ? 'Reading…' : matching ? 'Cancel Match' : 'Match Next'}
        </button>}
        {detect && !grouping && !paused && !refused && canMatch && keyboardDevice && keyboardStatus === 'unavailable' && (
          <button type="button" className="push-button" onClick={() => keyboard.current?.retry()}>Check Again</button>
        )}
        {detect && !grouping && <button type="button" className="push-button" onClick={stopDetecting}>Stop Detecting</button>}
        {!paused && <button type="button" className="push-button" aria-pressed={grouping} onClick={() => {
          request.current++;
          pendingPicture.current = null;
          before.current = null;
          setReading(false);
          setNotice('');
          capture.groupKeys(!grouping);
        }}>{grouping ? 'Stop Grouping' : 'Group Keys'}</button>}
        <button type="button" className="push-button" onClick={() => pause(!paused)}>
          {paused ? <Play size={12} aria-hidden /> : <Pause size={12} aria-hidden />}{paused ? 'Resume' : 'Pause'}
        </button>
        <button type="button" className="push-button" onClick={review}>Review…</button>
        {grouping && <p className="basis-full">All device touches count as private typing. Stop grouping before tapping another field. For Done or Search, add a keyboard action in Review.</p>}
      </div>
      {page === 'edit' && <Sheet title="Review Flow" onCancel={() => setPage('capture')}>
        <p>{passed ? 'Verify passed on this device.' : 'These steps haven’t been verified.'} Remove sensitive positions, identifiers and labels before saving.</p>
        {selection.steps.some(step => typeof step === 'object' && 'viewport' in step) && <p>Position steps require the same screen size and layout. Replace a position with a control ID when possible.</p>}
        {selection.excluded.length > 0 && <p role="status" className="text-primary">{selection.excluded.length} {selection.excluded.length === 1 ? 'tap is' : 'taps are'} left out of replay and YAML. Select a skipped tap to put it back.</p>}
        {omitted > 0 && <p role="status">{omitted} unsupported, cancelled or unmatched actions left out.</p>}
        {dropped > 0 && <p role="status">Capture dropped {dropped} older {dropped === 1 ? 'step' : 'steps'}. Check the starting screen before replay.</p>}
        {refused && <p className="text-error">The host refused input during capture. Remove affected steps before running.</p>}
        <div className="grid grid-cols-2 gap-2">
          <label>Name<input className="mac-input w-full" value={name} maxLength={100} onChange={(event) => setName(event.target.value)} /></label>
          <label>Tags<input className="mac-input w-full" value={tags} placeholder="smoke, login" maxLength={200} onChange={(event) => setTags(event.target.value)} /></label>
        </div>
        <label>Launch first (optional)<input className="mac-input w-full" value={launch} placeholder="Bundle ID or package name" maxLength={255}
          onChange={event => changeStartup(event.target.value, false)} /></label>
        {!validLaunch && <p className="text-error">Enter an app identifier, not a link or path.</p>}
        {selection.rotation && <p>Start in {selection.rotation.replace('_', ' ')}. Replay and YAML include a turn {launch.trim() ? 'after launch' : 'before the first step'}.</p>}
        <label className="flex items-start gap-2 text-primary"><input type="checkbox" className="mt-0.5" disabled={!canClear}
          checked={clear} onChange={event => changeStartup(launch, event.target.checked)} />Clear app data before launch</label>
        {clear ? <p className="text-error">Match, Verify and the saved flow will each ask to permanently delete this app’s data. The app stays installed. Simulator Keychain items remain.</p>
          : !canClear && <p>{!build ? 'Enter the exact bundle ID or package name to enable clearing data.'
            : build.bundleId ? 'Use the build’s app identifier to enable clearing data.' : 'Cannot verify this build’s app identifier. Clearing is unavailable.'}</p>}
        {remaining < 0 && <p className="text-error">Choose a shorter range or remove {-remaining} {remaining === -1 ? 'step' : 'steps'}. Replay and export allow {STEP_LIMIT} steps including startup actions and checks.</p>}
        {file?.tooLarge && <p className="text-error">This flow exceeds 1 MiB. Remove steps or checks before replay or export.</p>}
        {steps.length ? <>
          <div className="flex items-start gap-2">
            <div className="min-w-0 flex-1">
              <StepPages count={steps.length} index={index} onChange={selectStep} />
              <select className="mac-input w-full h-auto!" aria-label="Captured steps" size={Math.min(7, Math.max(2, steps.length))}
                value={index} onChange={event => selectStep(Number(event.target.value))}>
                {steps.slice(offset, offset + STEP_PAGE).map((step, local) => {
                  const position = offset + local;
                  return <option key={position} value={position} className="py-1" title={JSON.stringify(step)}>
                    {position + 1}. {capture.tapDecision(position)?.kept === false && 'Skipped · '}{capture.fragile(position) && 'Fragile · '}{typeof step === 'object' && 'scroll' in step && 'Auto · '}{stepTitle(step)}{capture.afterTap(position)?.checks.length ? ' · Checked' : ''}
                  </option>;
                })}
              </select>
              <div className="mt-1 flex flex-wrap items-center gap-1 text-[11px]">
                {capture.fragile(index) && <span className="rounded bg-warning/15 px-1.5 text-warning">Fragile</span>}
                {typeof selected === 'object' && 'scroll' in selected && <span className="rounded bg-accent/15 px-1.5 text-primary">Auto</span>}
                {typeof selected === 'object' && 'viewport' in selected && <span className="rounded bg-control px-1.5">Position · {selected.viewport?.join(' × ')}</span>}
                {selected && <details className="min-w-0"><summary className="cursor-pointer">Step details</summary><code className="break-all">{JSON.stringify(selected)}</code></details>}
              </div>
            </div>
            {capture.pictureCount > 0 && <div className="w-1/4 text-center [&>canvas]:max-h-36">{selectedFrame ? <StepImage frame={selectedFrame} /> : 'No picture'}</div>}
          </div>
          {tap && <div className="flex items-center gap-2 rounded-lg bg-control p-2">
            <span className="flex-1">{tapReasons[tap.reason]} <strong>{tap.kept ? 'Included.' : 'Not in the flow.'}</strong></span>
            <button type="button" className="push-button" onClick={() => capture.chooseTaps(new Map([[index, !tap.kept]]))}>{tap.kept ? 'Leave Out' : 'Put Back'}</button>
          </div>}
          {labels.length > 0 && <ExpectedLabels labels={labels} missing={missing} onSelect={openResult}
            onRemove={label => capture.setLabelChecks(index, labels.filter(item => item !== label), startup)} />}
          {candidates && isPress(selected) && tap?.kept !== false && <ObservedChanges candidates={candidates}
            confirmed={verifiedChanges ? verifiedChanges.additions.get(selected) ?? [] : undefined}
            checked={Boolean(selected.expect || labels.length || (typeof next === 'object' && ('visible' in next || 'absent' in next)))}
            onRemove={row => capture.removeCandidate(index, row)} />}
          {canRename && <>
            <label className="flex items-start gap-2 text-primary">
              <input className="mt-0.5" type="checkbox" checked={Boolean(selected.type.clear)} disabled={Boolean(capture.fields.mode(selected))}
                onChange={event => capture.replaceContents(index, event.target.checked)} />Replace the focused field’s contents
            </label>
            <p>{selected.type.clear ? 'Replacement uses the entire final text and needs Android 13 or later on emulators.' : 'Replay types at the cursor without clearing the field.'}</p>
            <FieldValue capture={capture} steps={steps} index={index} connection={connection} deviceId={deviceId}
              canRead={!!keyboardDevice && canMatch && !refused} />
          </>}
          {selected === 'ime_action' && <p>Uses the focused field’s action, such as Next, Search or Done. This can submit a form. Requires Android 11 or later or a visible iPhone or iPad simulator keyboard.</p>}
          {typeof selected === 'object' && 'scroll' in selected && <div className="flex items-center gap-2 rounded-lg bg-control p-2">
            <p className="flex-1">Search for the next tap’s control for up to 10 seconds. Changing the target or removing the tap restores the recorded swipe.</p>
            <button type="button" className="push-button" onClick={() => capture.setListScroll(index)}>Restore Swipe</button>
          </div>}
          {pictures && !result && isPress(selected) && 'tap' in selected && tap?.kept !== false && <p>No picture after this tap. On screens without input fields, wait for the result before the next action or Review.</p>}
          <div className="flex flex-wrap gap-2">
            {steps.length > 1 && <button type="button" className="push-button" onClick={() => setPage('range')}>Choose Range…</button>}
            {canRename && next !== 'ime_action' && <button type="button" className="push-button" disabled={full || remaining <= 0} onClick={() => {
              capture.splice(index + 1, 0, 'ime_action');
              setIndex(index + 1);
              setOperation('visible');
              setSelector('');
            }}>Add Keyboard Action</button>}
            {result && <button type="button" className="push-button" disabled={tap?.kept === false || ((!pictures || !capture.canObserve) && !labels.length)}
              onClick={() => openResult()}>After This Tap…</button>}
            {isPress(selected) && <button type="button" className="push-button" disabled={tap?.kept === false} onClick={() => {
              setUnmetIndices(undefined);
              setPage('changes');
            }}>
              Expected Changes…{selected.expect ? ` (${changes(selected.expect).length})` : capture.suggestions(selected).length ? ' •' : ''}
            </button>}
            <button type="button" className="push-button" disabled={!index} onClick={() => { capture.splice(0, index); setIndex(0); }}>Trim Before</button>
            <button type="button" className="push-button" disabled={index === steps.length - 1} onClick={() => capture.splice(index + 1, steps.length - index - 1)}>Trim After</button>
            <button type="button" className="push-button" onClick={() => {
              capture.splice(index, 1);
              setIndex(Math.max(0, Math.min(steps.length - 2, index)));
            }}><Trash2 size={12} aria-hidden />Remove</button>
          </div>
        </> : <p>No steps yet. Resume capture or add a check.</p>}
        <div className="flex flex-wrap items-center gap-2">
          <select className="mac-input" aria-label="Edit step" value={operation} onChange={(event) => { setOperation(event.target.value); setSelector(''); }}>
            <option value="visible">Check ID appears</option><option value="absent">Check ID disappears</option>
            <option value="visibleLabel">Check label appears</option><option value="absentLabel">Check label disappears</option>
            <option value="target" disabled={!canReplace}>Target by ID</option>
            <option value="secret" disabled={!canRename}>Rename private input</option>
          </select>
          <input className="mac-input min-w-0 flex-1" aria-label={rename ? 'Environment name' : 'Control identifier or label'} autoComplete="off" maxLength={160} value={selector}
            onChange={(event) => setSelector(event.target.value)} placeholder={rename ? 'Name, not value' : operation.endsWith('Label') ? 'Exact label' : 'Identifier'} />
          <button type="button" className="push-button" disabled={!canEdit} onClick={applyEdit}>{rename ? 'Rename' : operation === 'target' ? 'Replace' : 'Add After'}</button>
        </div>
        {renameError && <p role="status" className="text-error">{renameError}</p>}
        <div className="flex flex-wrap items-center justify-end gap-2">
          <button type="button" className="push-button mr-auto" onClick={() => setPage('discard')}>Discard…</button>
          <button type="button" className="push-button" onClick={() => setPage('capture')}>Back</button>
          {canReplay && <>
            <button type="button" className="push-button" disabled={!canRun} onClick={() => setPage('match')}>Match…</button>
            <button type="button" className="push-button" disabled={!canRun} onClick={() => setPage('verify')}>Verify…</button>
          </>}
          <button type="button" className="push-button primary" disabled={!canRun}
            onClick={showExport}>Preview YAML</button>
        </div>
      </Sheet>}
      {page === 'after' && result && <Sheet title={`After This Tap · Step ${index + 1}`} onCancel={() => setPage('edit')}>
        <AfterTap before={selectedFrame} result={result} initial={initialLabel} remaining={remaining}
          allowNew={pictures && capture.canObserve} onCancel={() => setPage('edit')} onSave={next => {
            if (!pictures && next.some(label => !labels.includes(label))) return false;
            if (!capture.setLabelChecks(index, next, startup)) return false;
            setPage('edit');
            return true;
          }} />
      </Sheet>}
      {page === 'range' && <Sheet title="Choose Range" onCancel={() => setPage('edit')}>
        <StepRange capture={capture} steps={steps} onCancel={() => setPage('edit')} onApply={(start, end, choices) => {
          if (end < steps.length) capture.splice(end, steps.length - end);
          if (start) capture.splice(0, start);
          capture.chooseTaps(new Map([...choices].map(([position, kept]) => [position - start, kept])));
          setIndex(0);
          setSelector('');
          setOperation('visible');
          setPage('edit');
        }} />
      </Sheet>}
      {replay && canReplay && <Sheet title={page === 'match' ? 'Match Controls' : 'Verify Flow'}
        onCancel={() => running ? stopReplay.current?.abort() : setPage('edit')}>
        <ReplayFlow authorize={automatic?.check} mode={page} connection={connection} screen={screen} capture={capture} selection={selection} launch={launch} clear={clear}
          canReset={canReset} installsBuild={!!build?.id}
          onResetChange={next => changeStartup(launch, next)}
          freshCommand={file && connection.config?.fleetHub ? freshDeviceCommand(file, build?.id, keyboardDevice, clear) : null}
          simulatorKeyboard={kept && keyboardDevice === 'ios'} frame={pictures ? frame : undefined}
          network={network} observe={observations} verification={verifiedChanges} stop={stopReplay}
          onStart={() => { setVerified(null); setRunning(true); }}
          onFinish={result => { setRunning(false); if (result) setVerified({ ...result, draft: steps }); }}
          onReviewChecks={(position, unmet) => { selectStep(position); setUnmetIndices(unmet); setPage('changes'); }}
          onEdit={(position, id) => {
            if (position !== undefined) setIndex(position);
            setSelector(id ?? '');
            setOperation(id ? 'target' : 'visible');
            setPage('edit');
          }} onExport={showExport} />
      </Sheet>}
      {page === 'changes' && isPress(selected) && <Sheet title={`Expected Changes · Step ${index + 1}`} onCancel={() => setPage('edit')}>
        <ExpectedChanges allowNumberMatching={connection.config?.fleetHub === true} unmetIndices={unmetIndices}
          initial={changes(selected.expect)} suggestions={observations ? capture.suggestions(selected) : []} onCancel={() => setPage('edit')}
          onSave={rows => { capture.editPress(index, { changes: rows }); setPage('edit'); }} />
      </Sheet>}
      {page === 'export' && file && <Sheet title={file.name} onCancel={() => setPage('edit')}>
        {verifiedChanges && verifiedChanges.count > 0 && <label className="flex items-start gap-2">
          <input type="checkbox" className="mt-0.5" checked={includeChanges} onChange={event => {
            setIncludeChanges(event.target.checked);
            setExportNotice('');
          }} />
          <span><strong className="text-primary">Include {verifiedChanges.count} observed {verifiedChanges.count === 1 ? 'change' : 'changes'} as checks</strong><br />
            {verifiedChanges.verifyOnly ? `${verifiedChanges.verifyOnly} seen only in Verify because Match couldn’t compare the screens. ` : ''}
            Check for private labels and changing values. IDs and labels are saved as plain text.</span>
        </label>}
        <textarea className="mac-input h-auto! max-h-64 overflow-auto font-mono text-[11px]" ref={preview} aria-label="Flow YAML"
          rows={Math.min(13, file.count + 5)} spellCheck={false} readOnly value={file.yaml} />
        {additions ? <div className="flex flex-wrap items-center gap-2">
          <p className="min-w-40 flex-1">Verify observed these changes but didn’t require them. Add them to the draft to test this exact file.</p>
          {canReplay && <button type="button" className="push-button" disabled={!canRun} onClick={() => {
            capture.adoptChecks(additions);
            setPage('verify');
          }}>Add &amp; Verify…</button>}
        </div> : <p>{passed ? 'Verify passed on this device.' : 'This version has not passed Verify.'}</p>}
        {file.tooLarge && <p className="text-error" role="alert">This file exceeds 1 MiB. Exclude changes or remove steps.</p>}
        {clear && <p className="text-error break-all">Running this file clears data for {launch.trim()} after approval. Use the exact simulator or emulator ID with <code>--device</code>.</p>}
        {selection.excluded.length > 0 && <p>Excluded from this file: {selection.excluded.map(position => `tap ${position + 1}`).join(', ')}.</p>}
        {file.secrets.length > 0 && <p>Set the named environment variables and run with <code>{file.secrets.map(name => `--secret ${name}`).join(' ')}</code>.</p>}
        <p>Validate with <code>tether flow check {file.name}</code> before running on a test device in the same starting state. Saving does not reset or replay the device.</p>
        {exportNotice && <p role="status">{exportNotice}</p>}
        <div className="flex flex-wrap justify-end gap-2">
          <button type="button" className="push-button mr-auto" onClick={() => setPage('edit')}>Back</button>
          <button type="button" className="push-button" disabled={!canRun} onClick={async () => {
            if (automatic && !await automatic.check()) return;
            const field = preview.current;
            const copied = await copyText(file.yaml);
            if (!field || field !== preview.current || field.value !== file.yaml) return;
            if (!copied) field.select();
            setExportNotice(copied ? 'YAML copied.' : 'YAML selected. Use your browser’s Copy command.');
          }}>Copy YAML</button>
          <button type="button" className="push-button primary" disabled={!canRun} onClick={async () => {
            if (automatic && !await automatic.check()) return;
            saveBlob(new Blob([file.yaml], { type: 'application/yaml' }), file.name);
            setExportNotice('Download requested. Go back to edit or save another version.');
          }}>Save Flow</button>
          {exportNotice && <button type="button" className="push-button" onClick={onClose}>Done</button>}
        </div>
      </Sheet>}
      {page === 'discard' && <Sheet title="Discard this flow?" onCancel={() => setPage('edit')}>
        <p>All captured steps and edits will be lost.</p>
        <div className="flex justify-end gap-2">
          <button type="button" className="push-button" onClick={() => setPage('edit')}>Cancel</button>
          <button type="button" className="push-button" onClick={onClose}>Discard Flow</button>
        </div>
      </Sheet>}
    </>
  );
}
