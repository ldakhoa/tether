// Glass capsules of device controls below the mirror, matching the Mac app's MirrorBottomBar:
// [Home | Screenshot | Record], [Rotate (+ foldable posture & hinge angle)], and a compact
// live/reconnect status pill, which also says whether keys reach the device and how the picture is
// decoded. The rotate button's context menu turns either way or picks an orientation, as the Mac's
// does.

import { Mic, MicOff, Trash2 } from 'lucide-react';
import { useEffect, useLayoutEffect, useState, useSyncExternalStore } from 'react';
import { pageMicrophone } from '../lib/microphone.ts';
import { ORIENTATIONS } from '../lib/deviceActions.ts';
import { isAndroidFlip, postureAngle } from '../lib/frame.ts';
import type { StatisticsStore } from '../lib/liveStore.ts';
import { IDLE_NOTE, STALL_NOTES, pictureActivity } from '../lib/sessionStatus.ts';
import type { Decoding } from '../lib/sessionStatus.ts';
import { SESSION_RECORD, SHORTCUTS } from '../lib/shortcuts.ts';
import { formatDuration } from '../lib/tools.ts';
import type {
  Device, DeviceCapabilities, FoldableState, HardwareButton, MirrorStatus, Orientation, Posture,
} from '../types.ts';
import { MacContextMenu, MacMenuItem, MacMenuRadioGroup, MacMenuSeparator } from '../ui/MacMenu.tsx';
import { MacSlider } from '../ui/MacSlider.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import type { AgentStore } from '../lib/agents.ts';
import { Icon } from './Icon.tsx';
import type { SpeakerControl } from '../lib/sound.ts';
import { SpeakerButton } from './Speaker.tsx';
import { McpPill } from './McpPill.tsx';
import { DecodingIndicator, KeyboardIndicator } from './SessionIndicators.tsx';

function MicrophoneButton({ streamId, session }: { streamId?: number; session?: string | null }) {
  const streams = useSyncExternalStore(pageMicrophone.available.subscribe, pageMicrophone.available.getSnapshot);
  const status = useSyncExternalStore(pageMicrophone.status.subscribe, pageMicrophone.status.getSnapshot);
  useLayoutEffect(() => () => pageMicrophone.stop(), [streamId, session]);
  if (!streamId || !session || !streams.has(streamId)) return null;
  const label = status === 'live' ? 'Stop Sharing Microphone' : status === 'waiting' ? 'Cancel Microphone Sharing' : 'Share Microphone with Device';
  const Glyph = status === 'off' ? MicOff : Mic;
  return <MacTooltip label={label} side="top">
    <button type="button" id="button-microphone" className="capsule-button" aria-label={label}
      aria-pressed={status === 'live'} data-microphone={status} onClick={() => void pageMicrophone.toggle(streamId)}>
      <Glyph className="icon w-4 h-4" aria-hidden />
    </button>
  </MacTooltip>;
}

interface ToolbarProps {
  microphoneStream?: number;
  microphoneSession?: string | null;
  device: Device | null;
  connected: boolean;
  mirrorStatus: MirrorStatus;
  mirrorDeviceId: string | null;
  capabilities: DeviceCapabilities | undefined;
  statistics: StatisticsStore;
  posture: FoldableState | null;
  pendingAngle: number | null;
  capturingScreenshot: boolean;
  canRecord: boolean;
  canGoBack: boolean;
  recording: boolean;
  recordingBusy: boolean;
  /** When the recording under way began, in `Date.now()` time. */
  recordingStartedAt: number | null;
  onRetryMirror: (id: string) => void;
  onPressButton: (button: HardwareButton) => void;
  /** Null where no one screen takes the keys, as in the grid. */
  session?: SessionStatus | null;
  onGoBack: () => void;
  onScreenshot: () => void;
  /** Opens the Open URL box; absent when the host cannot open links. */
  onOpenURL?: () => void;
  onToggleRecording: () => void;
  onDiscardRecording?: () => void;
  onRotateLeft: () => void;
  onRotateRight: () => void;
  /** The mirror's orientation, ticked in the picker. */
  orientation: Orientation;
  onSetOrientation: (orientation: Orientation) => void;
  onFoldPosture: (posture: Posture) => void;
  onFoldAngle: (angle: number) => void;
  /** The host's agent activity, for the MCP pill. */
  agents?: AgentStore | null;
  /** Opens the inspector's Agent tab. */
  onShowAgentActivity?: () => void;
  /** The speaker for the selected device's sound; absent when there is nothing to hear. */
  speaker?: { control: SpeakerControl | null; onClick: () => void } | null;
}

const MIRROR_STATES = {
  live: 'Live',
  starting: 'Connecting',
  ended: 'Can’t Connect',
  idle: 'Stopped',
};

const POSTURE_BUTTONS: { preset: Posture; label: string; bookIcon: string; flipIcon: string }[] = [
  { preset: 'closed', label: 'Closed', bookIcon: 'fold-closed', flipIcon: 'flip-closed' },
  { preset: 'halfOpen', label: 'Partially Open', bookIcon: 'fold-half-open', flipIcon: 'flip-half-open' },
  { preset: 'open', label: 'Open', bookIcon: 'fold-open', flipIcon: 'flip-open' },
];

/**
 * The statistics with each number in a box wide enough for its usual digits (two for the frame
 * rate, three for the latency or the dash that stands for an unknown one), so the centred toolbar
 * stays where it is as the numbers change.
 */
function StatisticsText({ text }: { text: string }) {
  let numbers = 0;
  return text.split(/(\d+|–)/).map((part, index) => {
    if (!/^(\d+|–)$/.test(part)) return part;
    numbers += 1;
    return (
      <span key={index} className={`inline-block text-right ${numbers === 1 ? 'min-w-[2ch]' : 'min-w-[3ch]'}`}>
        {part}
      </span>
    );
  });
}

/** What the bar says about the session beside the frame rate. */
export interface SessionStatus {
  /** Keys pressed now go to the device. */
  keys: boolean;
  deviceName: string;
  decoding: Decoding;
}

/** The statistics change every second, so only this renders when they do. */
function StatusPill({ statistics, state, label, session, onClick }: {
  statistics: StatisticsStore;
  state: MirrorStatus;
  label: string;
  session: SessionStatus | null;
  onClick: () => void;
}) {
  const stats = useSyncExternalStore(statistics.subscribe, statistics.getSnapshot);
  const activity = state === 'live' && stats ? pictureActivity(stats.fps, stats.stall) : null;
  const note = stats?.stall ? STALL_NOTES[stats.stall] : activity === 'Idle' ? IDLE_NOTE : null;
  const details = note ? `${note} ${stats?.details}` : stats?.details;
  return (
    <div id="mirror-pill" className="capsule status-pill" data-state={state} data-activity={activity?.toLowerCase()}>
      <MacTooltip
        label={state === 'ended' ? 'Try Again' : (details ?? label)}
        side="top"
        wrap={note !== null}
      >
        <button
          id="mirror-state"
          type="button"
          className="flex items-center gap-1.5 h-[30px] px-2.5 @max-[408px]/device-bar:px-1 rounded-full border-0 bg-transparent text-[12px] font-medium text-primary whitespace-nowrap tabular-nums hover:bg-hover disabled:hover:bg-transparent transition-colors"
          disabled={state !== 'ended'}
          onClick={onClick}
        >
          <span className="status-pill-dot" aria-hidden="true" />
          <span id="mirror-state-text">
            {activity && stats ? (
              <>
                <span className="session-activity">{activity}</span>
                <span className="session-gap">{' · '}</span>
                <StatisticsText text={stats.text} />
              </>
            ) : label}
          </span>
        </button>
      </MacTooltip>
      {session && (
        <>
          <KeyboardIndicator keys={session.keys} device={session.deviceName} />
          <DecodingIndicator decoding={session.decoding} />
        </>
      )}
    </div>
  );
}

/** How long the recording has run. It ticks here, so the rest of the page does not render with it. */
function RecordingTime({ startedAt }: { startedAt: number }) {
  const elapsed = () => Math.max(0, Math.floor((Date.now() - startedAt) / 1000));
  const [seconds, setSeconds] = useState(elapsed);
  useEffect(() => {
    const tick = () => setSeconds(elapsed());
    tick();
    const timer = setInterval(tick, 500);
    return () => clearInterval(timer);
  }, [startedAt]);
  return (
    <span className="text-[11px] font-semibold tabular-nums">
      {formatDuration(seconds)}
    </span>
  );
}

export function Toolbar({
  device,
  connected,
  mirrorStatus,
  mirrorDeviceId,
  capabilities,
  statistics,
  posture,
  pendingAngle,
  capturingScreenshot,
  canRecord,
  canGoBack,
  recording,
  recordingBusy,
  recordingStartedAt,
  onRetryMirror,
  onPressButton,
  session = null,
  onGoBack,
  onScreenshot,
  onOpenURL,
  onToggleRecording,
  onDiscardRecording,
  onRotateLeft,
  onRotateRight,
  orientation,
  onSetOrientation,
  onFoldPosture,
  onFoldAngle,
  agents = null,
  onShowAgentActivity = () => {},
  speaker = null,
  microphoneStream,
  microphoneSession,
}: ToolbarProps) {
  const isAndroid = device?.platform === 'android';
  const flipFoldable = isAndroidFlip(device);
  const shown = mirrorDeviceId === device?.id ? mirrorStatus : 'idle';
  const pillState = shown === 'idle' && device?.state === 'booted' && connected ? 'starting' : shown;
  const pillLabel = MIRROR_STATES[pillState];
  const preparingRecording = recording && recordingStartedAt === null && onDiscardRecording !== undefined;
  const recordLabel = preparingRecording ? 'Cancel Recording' : recording ? 'Stop Recording'
    : onDiscardRecording ? 'Start Recording' : 'Record Screen';

  const reason = posture && !posture.settable.length && !posture.angleSettable
    ? posture.unsupportedReason ?? 'This device can’t be folded from here.'
    : '';
  const displayedAngle = pendingAngle ?? postureAngle(posture);
  const angleLabel = displayedAngle !== undefined ? `${Math.round(displayedAngle)}°` : '–';

  return (
    <div
      id="toolbar"
      // What does not fit in one row, such as Android's buttons on a phone, goes to a second.
      className="relative flex flex-none flex-wrap items-center justify-center gap-2 max-[420px]:gap-x-1.5 px-4 pt-2 pb-3.5 overflow-hidden"
      role="toolbar"
      aria-label="Device controls"
      // A device that is not running keeps the bar's room, invisible, so the device drawn above
      // stays where it is when it starts, as the Mac's canvas does.
      hidden={!device}
      inert={device?.state !== 'booted'}
      style={device?.state === 'booted' ? undefined : { visibility: 'hidden' }}
    >
      {/* Capsule 1: Matches Mac MirrorBottomBar — Android gets Back / Home / Recents | Screenshot / Record;
          Apple devices get Home (grid) / Screenshot / Record. */}
      <div className="capsule">
        {isAndroid ? (
          <>
            {canGoBack && (
              <MacTooltip label="Back" side="top">
                <button
                  id="button-back"
                  type="button"
                  className="capsule-button"
                  aria-label="Back"
                  disabled={!(connected && device?.state === 'booted')}
                  onClick={onGoBack}
                >
                  <Icon name="back" className="icon w-4 h-4" />
                </button>
              </MacTooltip>
            )}
            <MacTooltip label="Home" shortcut={SHORTCUTS.home.symbols} side="top">
              <button
                id="button-home"
                type="button"
                className="capsule-button"
                aria-label="Home"
                disabled={!capabilities?.buttons}
                onClick={() => onPressButton('home')}
              >
                <Icon name="android-home" className="icon w-3.5 h-3.5" />
              </button>
            </MacTooltip>
            <MacTooltip label="Recents" side="top">
              <button
                id="button-recents"
                type="button"
                className="capsule-button"
                aria-label="Recents"
                disabled={!capabilities?.buttons}
                onClick={() => onPressButton('appSwitcher')}
              >
                <Icon name="android-recents" className="icon w-3.5 h-3.5" />
              </button>
            </MacTooltip>
            <span className="w-px h-4 mx-0.5 bg-separator flex-none" aria-hidden="true" />
          </>
        ) : (
          <MacTooltip label="Home" shortcut={SHORTCUTS.home.symbols} side="top">
            <button
              id="button-home"
              type="button"
              className="capsule-button"
              aria-label="Home"
              disabled={!capabilities?.buttons}
              onClick={() => onPressButton('home')}
            >
              <Icon name="home-grid" className="icon w-4 h-4" />
            </button>
          </MacTooltip>
        )}

        <MacTooltip label="Screenshot" shortcut={SHORTCUTS.screenshot.symbols} side="top">
          <button
            id="button-screenshot"
            type="button"
            className="capsule-button"
            aria-label="Screenshot"
            disabled={!(connected && device?.state === 'booted') || capturingScreenshot}
            onClick={onScreenshot}
          >
            <Icon name="viewfinder" className="icon w-4 h-4" />
          </button>
        </MacTooltip>

        {onOpenURL && (
          <MacTooltip label="Open URL…" shortcut={SHORTCUTS.openURL.symbols} side="top">
            <button
              id="button-open-url"
              type="button"
              className="capsule-button"
              aria-label="Open URL"
              aria-keyshortcuts="Meta+Control+U"
              disabled={!connected}
              onClick={onOpenURL}
            >
              <Icon name="link" className="icon w-4 h-4" />
            </button>
          </MacTooltip>
        )}

        {canRecord && (
          <MacTooltip
            label={recordLabel}
            shortcut={onDiscardRecording ? SESSION_RECORD.symbols : SHORTCUTS.record.symbols}
            side="top"
          >
            <button
              id="button-record"
              type="button"
              className="capsule-button record-button inline-flex items-center justify-center"
              aria-label={recordLabel}
              aria-keyshortcuts={onDiscardRecording ? 'Meta+Shift+Y Meta+Alt+R' : 'Meta+Alt+R'}
              aria-pressed={recording}
              data-recording={String(recording)}
              disabled={!(connected && device?.state === 'booted') || recordingBusy}
              onClick={onToggleRecording}
            >
              <Icon name={recording ? 'stop' : 'record'} className="icon w-4 h-4" />
              {recording && recordingStartedAt !== null && <RecordingTime startedAt={recordingStartedAt} />}
            </button>
          </MacTooltip>
        )}

        {recording && !preparingRecording && onDiscardRecording && (
          <MacTooltip label="Discard Recording" side="top">
            <button type="button" className="capsule-button" aria-label="Discard Recording" onClick={onDiscardRecording}>
              <Trash2 className="icon w-4 h-4" aria-hidden />
            </button>
          </MacTooltip>
        )}

        {speaker?.control && <SpeakerButton control={speaker.control} onClick={speaker.onClick} />}
        <MicrophoneButton streamId={microphoneStream} session={microphoneSession} />
      </div>

      {/* Capsule 2: Rotate (click = left, Option-click = right, a context menu for either and an
          orientation) + foldable posture controls. */}
      <div className="capsule">
        {(() => {
          const rotateButton = (
            <MacTooltip label="Rotate Left (⌥-click Right)" shortcut={SHORTCUTS.rotateLeft.symbols} side="top">
              <button
                id="button-rotate"
                type="button"
                className="capsule-button"
                aria-label="Rotate Left"
                disabled={!capabilities?.rotation}
                onClick={(event) => {
                  if (event.altKey) onRotateRight();
                  else onRotateLeft();
                }}
              >
                <Icon name="rotate" className="icon w-4 h-4" />
              </button>
            </MacTooltip>
          );
          if (!capabilities?.rotation) return rotateButton;
          return (
            <MacContextMenu trigger={<span id="rotate-menu-trigger" className="contents">{rotateButton}</span>}>
              <MacMenuItem label="Rotate Left" shortcut={SHORTCUTS.rotateLeft.symbols} onClick={onRotateLeft} />
              <MacMenuItem label="Rotate Right" shortcut={SHORTCUTS.rotateRight.symbols} onClick={onRotateRight} />
              <MacMenuSeparator />
              <MacMenuRadioGroup
                label="Orientation"
                value={orientation}
                options={ORIENTATIONS}
                onValueChange={onSetOrientation}
              />
            </MacContextMenu>
          );
        })()}

        {posture && (
          <div
            id="posture-controls"
            className="posture-controls flex flex-none items-center gap-0.5 ml-0.5 pl-1.5 border-l border-separator"
            role="group"
            aria-label="Posture"
            aria-describedby="posture-reason"
          >
            {POSTURE_BUTTONS.map(({ preset, label, bookIcon, flipIcon }) => (
              <MacTooltip key={preset} label={reason || label} side="top">
                <button
                  type="button"
                  className="capsule-button"
                  data-posture={preset}
                  aria-pressed={posture.posture === preset}
                  aria-label={label}
                  disabled={!posture.settable?.includes(preset)}
                  onClick={() => onFoldPosture(preset)}
                >
                  <Icon name={flipFoldable ? flipIcon : bookIcon} className="icon w-4 h-4" />
                </button>
              </MacTooltip>
            ))}

            <div className="flex items-center gap-2 px-1.5">
              <span className="visually-hidden">Hinge Angle</span>
              <MacSlider
                id="hinge-angle"
                min={0}
                max={180}
                step={1}
                disabled={!posture.angleSettable}
                value={Number.isFinite(displayedAngle) ? (displayedAngle as number) : 0}
                ariaLabel="Hinge Angle"
                ariaValueText={angleLabel === '–' ? 'Unknown' : angleLabel}
                title={reason || (angleLabel === '–' ? 'Hinge Angle' : `Hinge Angle, ${angleLabel}`)}
                className="w-[clamp(64px,11vw,96px)]"
                onValueChange={(degrees) => onFoldAngle(degrees)}
              />
              <output
                id="hinge-value"
                htmlFor="hinge-angle"
                aria-hidden="true"
                className="w-[4ch] flex-none text-[11px] font-medium text-secondary tabular-nums text-right"
              >
                {angleLabel}
              </output>
            </div>
          </div>
        )}
      </div>

      {/* Capsule 3: Compact live stats / reconnect status pill. */}
      <StatusPill
        statistics={statistics}
        state={pillState}
        label={pillLabel}
        session={session}
        onClick={() => {
          if (device && mirrorStatus === 'ended') onRetryMirror(device.id);
        }}
      />

      {/* Capsule 4: the MCP pill, while the host's MCP server is on. */}
      {device && <McpPill store={agents} deviceId={device.id} onShowAllActivity={onShowAgentActivity} />}

      <p
        id="posture-reason"
        className="basis-full text-center text-[11px] text-secondary"
        role="status"
        hidden={!reason}
      >
        {reason}
      </p>
    </div>
  );
}
