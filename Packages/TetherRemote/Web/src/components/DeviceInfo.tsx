// Device Info & Session inspector tab matching Tether Mac's Info pane: hardware & OS metadata,
// active foldable posture, screen resolution, live stream metrics, and Reconnect / Start / Shut Down.

import { InfoRow } from './InspectorRows.tsx';
import { Popover } from '@base-ui/react/popover';
import { Check, Copy, Info, Loader2, Play, Power, RefreshCw } from 'lucide-react';
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import type { Connection } from '../lib/connection.ts';
import { popoverReturnFocus } from '../lib/inspectorFocus.ts';
import { controlLabel, type ControlStatus } from '../lib/deviceControl.ts';
import { describeState } from '../lib/devices.ts';
import { SESSION_ENDED_LABEL } from '../lib/fleetPage.ts';
import { postureAngle } from '../lib/frame.ts';
import type { StatisticsStore } from '../lib/liveStore.ts';
import { keyboardSummary, sessionLatency, streamStatus, type SessionStatus } from '../lib/sessionStatus.ts';
import { displayPixels, formatScreen, pngSize } from '../lib/screenInfo.ts';
import {
  BUILD_SHARED_CACHE,
  DESCRIBE_SIMULATOR,
  RESTART_DEVICE,
  SHARED_CACHE_BUILD,
  SHARED_CACHE_BUILDING,
  SHARED_CACHE_RESTART,
  SHARED_CACHE_TITLE,
  type SimulatorDetails,
  parseSimulatorDetails,
  sharedCacheCommands,
  sharedCacheBuildArguments,
  sharedCacheExplanation,
  sharedCacheFailure,
  sharedCacheQuestion,
  sharedCacheValue,
  SHARED_CACHE_QUESTION_MESSAGE,
  SIMULATOR_DETAILS_BUILDING_REFRESH_MS,
  SIMULATOR_DETAILS_REFRESH_MS,
  showsSlimDetails,
  slimExplanation,
  slimFootnote,
  slimRestartArguments,
  slimRestartTitle,
  slimVersion,
} from '../lib/simulatorDetails.ts';
import { callToolMessage, replyText } from '../lib/tools.ts';
import type { Device, MirrorView, Size } from '../types.ts';
import { DestructiveButton, MacSection } from '../ui/MacControls.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { DialogFooter, DialogHeader, useModal } from '../ui/MacDialog.tsx';
import { useEndedHere } from './Sessions.tsx';

export interface ControlAction {
  status?: ControlStatus;
  open: () => void;
}

interface DeviceInfoProps {
  control?: ControlAction;
  device: Device | null;
  mirrorView: MirrorView;
  statistics: StatisticsStore;
  session: SessionStatus | null;
  hasStream: boolean;
  /** A PNG of the device's screen, for its size in pixels. */
  readScreenshot: (deviceId: string) => Promise<Uint8Array>;
  booting: boolean;
  canShutdown: boolean;
  shuttingDown: boolean;
  onReconnect: () => void;
  onBoot: (device: Device) => void;
  onShutdown: (device: Device) => void;
  /** Asks the host about simulators and restarts or builds for them; null hides those rows. */
  connection?: Connection | null;
  /** The tools the host offers this page. */
  toolNames?: ReadonlySet<string>;
}

const PLATFORM_NAMES: Record<Device['platform'], string> = {
  ios: 'iOS',
  ipadOs: 'iPadOS',
  watchOs: 'watchOS',
  tvOs: 'tvOS',
  visionOs: 'visionOS',
  android: 'Android',
};

const CONNECTION_NAMES: Record<Device['kind'], string> = {
  simulator: 'Simulator',
  emulator: 'Android Emulator',
  physical: 'Physical device',
};

const MIRROR_STATUS_LABELS: Record<MirrorView['status'], string> = {
  live: 'Live',
  starting: 'Connecting…',
  ended: 'Can’t Connect',
  idle: 'Stopped',
};

const POSTURE_LABELS: Record<string, string> = {
  closed: 'Cover',
  halfOpen: 'Half Open',
  open: 'Inner',
};

/** Each display's pixels, once read: they do not change while the page is open. */
const knownPixels = new Map<string, Size>();

/** The pixels of the display `points` describes, from one screenshot of it. */
function useDisplayPixels(
  deviceId: string | undefined,
  points: Size | null,
  readScreenshot: DeviceInfoProps['readScreenshot'],
): Size | null {
  const key = deviceId && points ? `${deviceId} ${points.width}×${points.height}` : null;
  const [, setRead] = useState(0);
  // The key stands for the points, which are a new object each time.
  useEffect(() => {
    if (!key || !deviceId || !points || knownPixels.has(key)) return;
    let current = true;
    readScreenshot(deviceId).then((png) => {
      const picture = pngSize(png);
      const pixels = picture && displayPixels(picture, points);
      if (!pixels) return;
      knownPixels.set(key, pixels);
      if (current) setRead((count) => count + 1);
    }).catch(() => {});
    return () => { current = false; };
  }, [key, deviceId, readScreenshot]);
  return (key && knownPixels.get(key)) || null;
}

function identifierLabel(device: Device): string {
  if (device.preview) return 'Browser ID';
  if (device.platform !== 'android') return 'UDID';
  return device.kind === 'emulator' ? 'AVD Name' : 'ADB Serial';
}

/**
 * What the host says about the simulator with `describe_simulator`, in every state: read when
 * the simulator or its state changes, after `reread`, and every few seconds while the tab is
 * shown (sooner while a build runs), so a shared cache built or a build started anywhere (the
 * Mac app, the `tether` command, an agent) shows here too. The host leaves these reads out of
 * its activity list.
 */
function useSimulatorDetails(device: Device | null, connection: Connection | null | undefined, offered: boolean) {
  const [details, setDetails] = useState<{ id: string; details: SimulatorDetails } | null>(null);
  const [revision, setRevision] = useState(0);
  const id = device && device.kind === 'simulator' && offered ? device.id : null;
  const state = device?.state;
  useEffect(() => {
    if (!id || !connection) return;
    let current = true;
    connection.request((requestId) => callToolMessage(requestId, id, DESCRIBE_SIMULATOR, { format: 'json' }))
      .then((result) => { if (current) setDetails({ id, details: parseSimulatorDetails(result) }); })
      .catch(() => {});
    return () => { current = false; };
  }, [id, state, connection, revision]);
  const shown = id && details?.id === id ? details.details : null;
  const building = shown?.building ?? false;
  useEffect(() => {
    if (!id || !connection) return;
    const timer = window.setTimeout(
      () => setRevision((count) => count + 1),
      building ? SIMULATOR_DETAILS_BUILDING_REFRESH_MS : SIMULATOR_DETAILS_REFRESH_MS,
    );
    return () => window.clearTimeout(timer);
  }, [id, connection, building, revision]);
  const reread = useCallback(() => setRevision((count) => count + 1), []);
  return { details: shown, reread };
}

/** An (i) button that opens a popover beside the Info tab, like the Mac app's. */
function InfoPopover({ label, title, children }: { label: string; title: string; children: React.ReactNode }) {
  const trigger = useRef<HTMLButtonElement>(null);
  const previous = useRef<HTMLElement | null>(null);
  return (
    <Popover.Root modal={false}>
      <MacTooltip label={label}>
        <Popover.Trigger
          ref={trigger}
          type="button"
          onPointerDownCapture={() => {
            const active = document.activeElement;
            previous.current = active instanceof HTMLElement && active !== document.body ? active : null;
          }}
          onKeyDownCapture={() => { previous.current = null; }}
          aria-label={label}
          className="grid place-items-center flex-none w-5 h-5 rounded-[5px] text-tertiary hover:text-primary hover:bg-hover transition-colors"
        >
          <Info className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />
        </Popover.Trigger>
      </MacTooltip>
      <Popover.Portal>
        <Popover.Positioner side="left" align="start" sideOffset={8} className="z-50 outline-none">
          <Popover.Popup
            finalFocus={kind => popoverReturnFocus(kind, previous.current, trigger.current)}
            className="mac-popover w-[280px] p-4 flex flex-col gap-2.5 outline-none text-[12px]">
            <Popover.Title className="text-[13px] font-semibold text-primary">{title}</Popover.Title>
            {children}
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

/** The question before a shared-cache build, like the sidebar's Erase and Delete. */
function BuildCacheDialog({ details, open, onClose, onConfirm }: {
  details: SimulatorDetails;
  open: boolean;
  onClose: () => void;
  onConfirm: () => void;
}) {
  const dialogRef = useModal(open);
  return (
    <dialog
      ref={dialogRef}
      id="build-cache-dialog"
      className="dialog"
      aria-labelledby="build-cache-title"
      aria-describedby="build-cache-message"
      onClose={onClose}
    >
      <form
        className="flex flex-col gap-4"
        onSubmit={(event) => {
          event.preventDefault();
          onConfirm();
          onClose();
        }}
      >
        <DialogHeader id="build-cache-title" title={sharedCacheQuestion(details)}
          subtitleId="build-cache-message" subtitle={SHARED_CACHE_QUESTION_MESSAGE} />
        <DialogFooter action={SHARED_CACHE_BUILD} ready={open} onClose={onClose} />
      </form>
    </dialog>
  );
}

/**
 * The Version row of a running simulator and the Shared Cache row of any simulator, with their
 * (i) popovers. Whether a build runs comes from the host (`details.building`), not from this
 * page's own call, so it holds after a reload, a dropped connection or a build started elsewhere.
 */
function SimulatorRows({ device, details, connection, toolNames, onChange }: {
  device: Device;
  details: SimulatorDetails;
  connection: Connection;
  toolNames: ReadonlySet<string>;
  onChange: () => void;
}) {
  const [restarting, setRestarting] = useState(false);
  // From the click until the host says the build runs (or the call ends).
  const [starting, setStarting] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const runtime = details.runtime;
  const building = details.building || starting;

  useEffect(() => {
    if (details.building) setStarting(false);
  }, [details.building]);

  async function restart(args: Record<string, unknown>) {
    setRestarting(true);
    setFailure(null);
    try {
      replyText(await connection.request((id) => callToolMessage(id, device.id, RESTART_DEVICE, args)), 'restart reply');
    } catch (error) {
      setFailure(error instanceof Error ? error.message : String(error));
    } finally {
      setRestarting(false);
      onChange();
    }
  }

  function build() {
    if (!runtime || building) return;
    setFailure(null);
    setStarting(true);
    connection.request((id) => callToolMessage(id, device.id, BUILD_SHARED_CACHE, sharedCacheBuildArguments()))
      .then((result) => { replyText(result, 'build reply'); })
      // A timeout or a dropped connection says nothing about the build itself: the next read of
      // the host's state decides what shows, and the failure only while no build runs.
      .catch((error: unknown) => { setFailure(sharedCacheFailure(error instanceof Error ? error.message : String(error))); })
      .finally(() => { setStarting(false); onChange(); });
    // Asks soon whether the build started, so Building… follows the host and not this call.
    window.setTimeout(onChange, 1000);
  }

  const running = device.state === 'booted';
  const canRestart = running && toolNames.has(RESTART_DEVICE);
  const slimTitle = slimRestartTitle(details);
  const cacheValue = sharedCacheValue(details);
  return (
    <>
      {running && (
        <InfoRow
          label="Version"
          value={slimVersion(details)}
          action={showsSlimDetails(details) && (
            <InfoPopover label={`About ${slimVersion(details)} Simulators`} title={`${slimVersion(details)} Simulator`}>
              <p className="text-secondary">{slimExplanation(details)}</p>
              {canRestart && slimTitle && (
                <>
                  <button
                    type="button"
                    className="push-button small self-start"
                    disabled={restarting}
                    onClick={() => void restart(slimRestartArguments(details))}
                  >
                    {restarting ? 'Restarting…' : slimTitle}
                  </button>
                  <p className="text-[11px] text-secondary">{slimFootnote(details)}</p>
                </>
              )}
            </InfoPopover>
          )}
        />
      )}
      {cacheValue && (
        <InfoRow
          label={SHARED_CACHE_TITLE}
          value={cacheValue}
          action={(
            <InfoPopover label="About the Shared Cache" title={SHARED_CACHE_TITLE}>
              <p className="text-secondary">{sharedCacheExplanation(details)}</p>
              {details.sharedCache === 'restart_needed' ? canRestart && (
                <button
                  type="button"
                  className="push-button small self-start"
                  disabled={restarting}
                  onClick={() => void restart({})}
                >
                  {restarting ? 'Restarting…' : SHARED_CACHE_RESTART}
                </button>
              ) : building ? (
                <p className="flex items-center gap-1.5 text-primary" role="status">
                  <Loader2 className="w-3.5 h-3.5 animate-spin" strokeWidth={2} aria-hidden />
                  {SHARED_CACHE_BUILDING}
                </p>
              ) : toolNames.has(BUILD_SHARED_CACHE) && runtime && (
                <button type="button" className="push-button small self-start" onClick={() => setConfirming(true)}>
                  {`${SHARED_CACHE_BUILD}…`}
                </button>
              )}
              {failure && !building && <p className="text-error select-text" role="alert">{failure}</p>}
              <p className="text-[11px] text-secondary select-text">{sharedCacheCommands(details)}</p>
            </InfoPopover>
          )}
        />
      )}
      <BuildCacheDialog details={details} open={confirming} onClose={() => setConfirming(false)} onConfirm={build} />
    </>
  );
}

/** Only the Session rows need to update with each sample. */
function StreamRows({ statistics, session, mirrorView, input }: {
  statistics: StatisticsStore;
  session: SessionStatus | null;
  mirrorView: MirrorView;
  input: string;
}) {
  const stats = useSyncExternalStore(statistics.subscribe, statistics.getSnapshot);
  const { activity, note } = streamStatus(stats);
  const decoder = session?.decoding;
  const codec = mirrorView.info?.codec;
  const source = decoder?.label ?? (codec === 'mjpeg' ? 'JPEG' : codec === 'hevc' ? 'HEVC'
    : codec === 'h264' ? mirrorView.softwareDecoding ? 'H.264 (software)' : 'H.264 (WebCodecs)' : '–');
  return (
    <>
      {mirrorView.isModel3D && <InfoRow label="Mirror" value="3D Foldable (WebGL2)" />}
      <InfoRow label={mirrorView.isModel3D ? 'Decoder' : 'Mirror'} value={source}
        action={decoder && (
          <InfoPopover label="About video decoding" title={source === 'JPEG' ? 'JPEG fallback' : source}>
            <p>{decoder.summary}</p>
            {decoder.advice && <p>{decoder.advice}</p>}
          </InfoPopover>
        )}
      />
      <InfoRow label="Frame rate" value={stats ? `${Math.round(stats.fps)} fps` : '–'} />
      <InfoRow label="Latency" value={sessionLatency(stats?.latencyMedianMs, stats?.latencyP95Ms)} />
      <InfoRow label="Bitrate" value={stats ? `${stats.bitrateMbps.toFixed(1)} Mb/s` : '–'} />
      {stats?.roundTripMs !== undefined && (
        <InfoRow label="Round trip" value={`${stats.roundTripMs.toFixed(1)} ms`} />
      )}
      {input && <InfoRow label="Input" value={input} />}
      {session && mirrorView.capabilities?.keyboard && (
        <InfoRow label="Keyboard" value={session.keys ? 'Device' : 'Page'} action={
          <InfoPopover label="About keyboard input" title="Keyboard">
            <p>{keyboardSummary(session.keys, session.deviceName)}</p>
          </InfoPopover>
        } />
      )}
      <InfoRow label="Status" value={activity} action={stats && (
        <InfoPopover label="About stream status" title={activity}>
          {note && <p>{note}</p>}
          <p>{stats.details}</p>
        </InfoPopover>
      )} />
    </>
  );
}

export function DeviceInfo({
  control,
  device,
  mirrorView,
  statistics,
  session,
  hasStream,
  readScreenshot,
  booting,
  canShutdown,
  shuttingDown,
  onReconnect,
  onBoot,
  onShutdown,
  connection = null,
  toolNames = new Set<string>(),
}: DeviceInfoProps) {
  const [copiedId, setCopiedId] = useState(false);
  const info = device && mirrorView.deviceId === device.id ? mirrorView.info : null;
  const points = info?.pointWidth && info.pointHeight ? { width: info.pointWidth, height: info.pointHeight } : null;
  const pixels = useDisplayPixels(connection ? device?.id : undefined, points, readScreenshot);
  const endedHere = useEndedHere(device?.id);
  const simulator = useSimulatorDetails(connection ? device : null, connection, toolNames.has(DESCRIBE_SIMULATOR));

  if (!device) {
    return (
      <p className="px-1 py-3 text-[12px] text-secondary">
        Choose a device in the sidebar to see its details.
      </p>
    );
  }

  const isSelectedMirror = mirrorView.deviceId === device.id;
  const screenText = points ? formatScreen(device.platform, points, pixels) : null;
  const posture = isSelectedMirror ? mirrorView.posture : null;
  const angle = postureAngle(posture);
  const displayText = posture
    ? [POSTURE_LABELS[posture.posture] ?? posture.posture, angle !== undefined ? `${Math.round(angle)}°` : null]
      .filter(Boolean)
      .join(' · ')
    : null;

  const caps = isSelectedMirror ? mirrorView.capabilities : undefined;
  const inputLabels = caps
    ? [
      caps.touch ? (caps.multiTouch ? 'Multi-touch' : 'Touch') : null,
      caps.keyboard ? 'Keyboard' : null,
      caps.buttons ? 'Buttons' : null,
      caps.rotation ? 'Rotation' : null,
    ].filter((item): item is string => Boolean(item))
    : [];

  function copyIdentifier() {
    if (!device) return;
    navigator.clipboard?.writeText(device.id).then(() => {
      setCopiedId(true);
      setTimeout(() => setCopiedId(false), 1600);
    }).catch(() => {});
  }

  return (
    <div className="flex flex-1 flex-col gap-3.5 min-h-0 overflow-y-auto thin-scroll pb-3">
      <MacSection title="Device">
        <div className="divide-y divide-separator">
          <InfoRow label="Name" value={device.name} />
          {device.modelName && <InfoRow label="Model" value={device.modelName} />}
          {device.preview ? <InfoRow label="Runtime" value={device.preview.runtime} /> : (
            <InfoRow label={PLATFORM_NAMES[device.platform] ?? device.platform} value={device.osVersion || '—'} />
          )}
          {displayText && <InfoRow label="Display" value={displayText} />}
          {screenText && <InfoRow label="Screen" value={screenText} />}
          {simulator.details && connection && (
            <SimulatorRows
              device={device}
              details={simulator.details}
              connection={connection}
              toolNames={toolNames}
              onChange={simulator.reread}
            />
          )}
          <InfoRow label="Connection" value={CONNECTION_NAMES[device.kind] ?? device.kind} />
          <InfoRow
            label={identifierLabel(device)}
            value={device.id}
            mono
            action={(
              <MacTooltip label={copiedId ? 'Copied' : `Copy ${identifierLabel(device)}`}>
                <button
                  type="button"
                  aria-label={`Copy ${identifierLabel(device)}`}
                  onClick={copyIdentifier}
                  className="grid place-items-center flex-none w-5 h-5 rounded-[5px] text-tertiary hover:text-primary hover:bg-hover transition-colors"
                >
                  {copiedId
                    ? <Check className="w-3 h-3 text-success" strokeWidth={2.2} aria-hidden />
                    : <Copy className="w-3 h-3" strokeWidth={1.8} aria-hidden />}
                </button>
              </MacTooltip>
            )}
          />
        </div>
      </MacSection>

      {device.preview && (
        <MacSection title="App">
          <div className="divide-y divide-separator">
            <InfoRow label="Name" value={device.preview.name} />
            <InfoRow label="Build" value={device.preview.build ?? 'Not installed'} mono />
            {device.preview.notices && (
              <a href="/licenses.txt" target="_blank" rel="noreferrer" className="block p-2.5 text-[12px] text-accent-text">
                Preview licenses
              </a>
            )}
          </div>
        </MacSection>
      )}

      {device.state === 'unavailable' && device.unavailabilityReason && (
        <MacSection title="Status">
          <InfoRow label="Problem" value={device.unavailabilityReason} />
        </MacSection>
      )}

      {control && <MacSection title="Control">
        <div className="divide-y divide-separator">
          {control.status && <InfoRow label="Input" value={control.status.stage != null ? 'Setting up…'
            : control.status.enabled ? 'Control enabled' : 'View only'} />}
          <div className="flex flex-col items-start gap-2 px-3 py-2.5">
            <p className="text-[12px] text-secondary">{control.status?.enabled
              ? 'Agents can tap and type. Reading the screen’s elements uses live accessibility when available or a configured test runner.'
              : 'Set up control to tap and type. Devices with live input can be controlled without installing a test runner.'}</p>
            <button type="button" className="push-button" onClick={control.open}>{controlLabel(control.status)}</button>
          </div>
        </div>
      </MacSection>}

      <MacSection title="Session" titleId="session-info-title">
        <div className="divide-y divide-separator">
          {device.state === 'booted' && isSelectedMirror && hasStream ? (
            <StreamRows statistics={statistics} session={session} mirrorView={mirrorView} input={inputLabels.join(', ')} />
          ) : (
            <InfoRow
              label="Status"
              value={device.state === 'booted' && isSelectedMirror
                ? mirrorView.status === 'ended' && endedHere ? SESSION_ENDED_LABEL : MIRROR_STATUS_LABELS[mirrorView.status]
                : describeState(device)}
            />
          )}
        </div>
      </MacSection>

      <div className="mac-card p-2 flex flex-wrap items-center gap-1.5">
        {device.state === 'booted' && (
          <button
            type="button"
            className="push-button small flex-1"
            onClick={onReconnect}
          >
            <RefreshCw className="w-3 h-3" strokeWidth={2} aria-hidden />
            Reconnect
          </button>
        )}
        {device.state === 'shutdown' && device.canBoot && (
          <button
            type="button"
            className="push-button small primary flex-1"
            disabled={booting}
            onClick={() => onBoot(device)}
          >
            <Play className="w-3 h-3 fill-current" strokeWidth={1.8} aria-hidden />
            {booting ? 'Starting…' : 'Start'}
          </button>
        )}
        {device.state === 'booted' && device.kind !== 'physical' && canShutdown && (
          <DestructiveButton icon={Power} className="small"
            disabled={shuttingDown}
            onClick={() => onShutdown(device)}
          >
            {shuttingDown ? 'Shutting Down…' : 'Shut Down'}
          </DestructiveButton>
        )}
      </div>
    </div>
  );
}
