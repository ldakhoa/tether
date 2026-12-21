// Keep the Mac's navigation, capture and rotation controls below the mirror.
// Link, audio and review share a capsule beside the device when there is room.

import { Mic, MicOff, Trash2 } from 'lucide-react';
import { useEffect, useState, useSyncExternalStore } from 'react';
import { pageMicrophone } from '../lib/microphone.ts';
import { ORIENTATIONS } from '../lib/deviceActions.ts';
import { isAndroidFlip, postureAngle } from '../lib/frame.ts';
import { SESSION_RECORD, SHORTCUTS } from '../lib/shortcuts.ts';
import { formatDuration } from '../lib/tools.ts';
import type {
  Device, DeviceCapabilities, FoldableState, HardwareButton, MirrorStatus, Orientation, Posture,
} from '../types.ts';
import { MacContextMenu, MacMenuItem, MacMenuRadioGroup, MacMenuSeparator } from '../ui/MacMenu.tsx';
import { MacSlider } from '../ui/MacSlider.tsx';
import { MacTooltip, MacTooltipGroup } from '../ui/MacTooltip.tsx';
import type { AgentStore } from '../lib/agents.ts';
import { Icon } from './Icon.tsx';
import type { SpeakerControl } from '../lib/sound.ts';
import { SpeakerButton } from './Speaker.tsx';
import { McpPill } from './McpPill.tsx';

function MicrophoneButton({ streamId, side }: { streamId?: number; side: 'top' | 'left' }) {
  const streams = useSyncExternalStore(pageMicrophone.available.subscribe, pageMicrophone.available.getSnapshot);
  const status = useSyncExternalStore(pageMicrophone.status.subscribe, pageMicrophone.status.getSnapshot);
  if (!streamId || !streams.has(streamId)) return null;
  const label = status === 'live' ? 'Stop Sharing Microphone' : status === 'waiting' ? 'Cancel Microphone Sharing' : 'Share Microphone with Device';
  const Glyph = status === 'off' ? MicOff : Mic;
  return <MacTooltip label={label} side={side}>
    <button type="button" id="button-microphone" className="capsule-button" aria-label={label}
      aria-pressed={status === 'live'} data-microphone={status} onClick={() => void pageMicrophone.toggle(streamId)}>
      <Glyph className="icon w-4 h-4" aria-hidden />
    </button>
  </MacTooltip>;
}

interface ToolbarProps {
  utilities?: React.ReactNode;
  device: Device | null;
  connected: boolean;
  capabilities: DeviceCapabilities | undefined;
  posture: FoldableState | null;
  pendingAngle: number | null;
  /** The posture asked for while the hinge moves there: pressed in place of the one it passes. */
  pendingPosture?: Posture | null;
  capturingScreenshot: boolean;
  canRecord: boolean;
  canGoBack: boolean;
  recording: boolean;
  recordingBusy: boolean;
  /** When the recording under way began, in `Date.now()` time. */
  recordingStartedAt: number | null;
  onPressButton: (button: HardwareButton) => void;
  onGoBack: () => void;
  onScreenshot: () => void;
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
}

interface DeviceUtilitiesProps {
  mirrorStatus: MirrorStatus;
  connected: boolean;
  position: { bottom: string; left: string } | null;
  microphoneStream?: number;
  /** Opens the Open URL box; absent when the host cannot open links. */
  onOpenURL?: () => void;
  /** The speaker for the selected device's sound; absent when there is nothing to hear. */
  speaker?: { control: SpeakerControl | null; onClick: () => void } | null;
  /** Visual review button (shown when the host offers `save_review`). */
  canReview?: boolean;
  reviewing?: boolean;
  onToggleReview?: () => void;
}

export function DeviceUtilities({
  position,
  connected,
  mirrorStatus,
  onOpenURL,
  speaker = null,
  microphoneStream,
  canReview = false,
  reviewing = false,
  onToggleReview,
}: DeviceUtilitiesProps) {
  const side = position ? 'left' : 'top';
  return (
    <div className="capsule device-utilities" role="group" aria-label="Device tools"
      data-docked={position ? 'true' : undefined} style={position ?? undefined}>
      {onOpenURL && (
        <MacTooltip label="Open URL…" shortcut={SHORTCUTS.openURL.symbols} side={side}>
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

      {speaker?.control && <SpeakerButton side={side} control={speaker.control} onClick={speaker.onClick} />}
      <MicrophoneButton streamId={microphoneStream} side={side} />
      {canReview && onToggleReview && (
        <MacTooltip label={reviewing ? 'Exit Review' : 'Review Screen'} side={side}>
          <button
            id="button-review"
            type="button"
            className={`capsule-button ${reviewing ? 'bg-accent text-white' : ''}`}
            aria-label={reviewing ? 'Exit Review' : 'Review Screen'}
            aria-pressed={reviewing}
            disabled={!reviewing && !(connected && mirrorStatus === 'live')}
            onClick={onToggleReview}
          >
            <Icon name="review" className="icon w-4 h-4" />
          </button>
        </MacTooltip>
      )}
    </div>
  );
}

const POSTURE_BUTTONS: { preset: Posture; label: string; bookIcon: string; flipIcon: string }[] = [
  { preset: 'closed', label: 'Closed', bookIcon: 'fold-closed', flipIcon: 'flip-closed' },
  { preset: 'halfOpen', label: 'Partially Open', bookIcon: 'fold-half-open', flipIcon: 'flip-half-open' },
  { preset: 'open', label: 'Open', bookIcon: 'fold-open', flipIcon: 'flip-open' },
];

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
  capabilities,
  posture,
  pendingAngle,
  pendingPosture = null,
  capturingScreenshot,
  canRecord,
  canGoBack,
  recording,
  recordingBusy,
  recordingStartedAt,
  onPressButton,
  onGoBack,
  onScreenshot,
  utilities,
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
}: ToolbarProps) {
  const isAndroid = device?.platform === 'android';
  const flipFoldable = isAndroidFlip(device);
  const preparingRecording = recording && recordingStartedAt === null && onDiscardRecording !== undefined;
  const recordLabel = preparingRecording ? 'Cancel Recording' : recording ? 'Stop Recording'
    : onDiscardRecording ? 'Start Recording' : 'Record Screen';

  const reason = posture && !posture.settable.length && !posture.angleSettable
    ? posture.unsupportedReason ?? 'This device can’t be folded from here.'
    : '';
  const displayedAngle = pendingAngle ?? postureAngle(posture);
  const angleLabel = displayedAngle !== undefined ? `${Math.round(displayedAngle)}°` : '–';

  return (
    <MacTooltipGroup disabled={!device}>
    <div
      id="toolbar"
      // What does not fit in one row, such as Android's buttons on a phone, goes to a second.
      className="relative flex flex-none flex-wrap items-center justify-center gap-2 max-[420px]:gap-x-1.5"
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
      </div>

      {utilities}

      {/* Wrap the view controls and MCP together so the agent button never sits on its own. */}
      <div className="device-view-controls">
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
            <PostureControls
              posture={posture}
              pendingPosture={pendingPosture}
              displayedAngle={displayedAngle}
              angleLabel={angleLabel}
              reason={reason}
              flipFoldable={flipFoldable}
              onFoldPosture={onFoldPosture}
              onFoldAngle={onFoldAngle}
            />
          )}
        </div>

        {device && <McpPill store={agents} deviceId={device.id} onShowAllActivity={onShowAgentActivity} />}
      </div>

      <p
        id="posture-reason"
        className="basis-full text-center text-[11px] text-secondary"
        role="status"
        hidden={!reason}
      >
        {reason}
      </p>
    </div>
    </MacTooltipGroup>
  );
}

/** How near an end of the slider a drag lets the hinge go all the way, in degrees. */
const HINGE_SNAP_DEGREES = 10;

/** Whether the Option (Alt) key is held, as long as the page has the keyboard. */
function useOptionKey(): boolean {
  const [down, setDown] = useState(false);
  useEffect(() => {
    const update = (event: KeyboardEvent) => setDown(event.altKey);
    // Option let go while another window had the keyboard is never reported here.
    const release = () => setDown(false);
    window.addEventListener('keydown', update);
    window.addEventListener('keyup', update);
    window.addEventListener('blur', release);
    return () => {
      window.removeEventListener('keydown', update);
      window.removeEventListener('keyup', update);
      window.removeEventListener('blur', release);
    };
  }, []);
  return down;
}

/**
 * A foldable's posture, as the Mac's bar shows it: a button per pose, the one asked for (or the
 * device's) pressed. While Option is held the buttons give way to a hinge slider of the same
 * width, and the device folds as it is dragged; let go near an end, the hinge goes all the way.
 */
function PostureControls({
  posture, pendingPosture, displayedAngle, angleLabel, reason, flipFoldable, onFoldPosture, onFoldAngle,
}: {
  posture: FoldableState;
  pendingPosture: Posture | null;
  displayedAngle: number | undefined;
  angleLabel: string;
  reason: string;
  flipFoldable: boolean;
  onFoldPosture: (posture: Posture) => void;
  onFoldAngle: (degrees: number) => void;
}) {
  const optionDown = useOptionKey();
  // The value while it is dragged, so the slider stays if Option is let go mid-drag.
  const [dragging, setDragging] = useState<number | null>(null);
  const showsHinge = posture.angleSettable && (optionDown || dragging !== null);
  const shown = dragging ?? (Number.isFinite(displayedAngle) ? (displayedAngle as number) : 0);
  const hingeHint = posture.angleSettable ? ' Hold Option to set the hinge angle.' : '';

  return (
    <div
      id="posture-controls"
      className="posture-controls relative flex flex-none items-center gap-0.5 ml-0.5 pl-1.5 border-l border-separator"
      role="group"
      aria-label="Posture"
      aria-describedby="posture-reason"
    >
      {/* The buttons keep their place under the slider, so the bar does not change width. */}
      <div
        className={`flex items-center gap-0.5 ${showsHinge ? 'opacity-0 pointer-events-none' : ''}`}
        aria-hidden={showsHinge || undefined}
      >
        {POSTURE_BUTTONS.map(({ preset, label, bookIcon, flipIcon }) => (
          <MacTooltip key={preset} label={reason || `${label}.${hingeHint}`} side="top">
            <button
              type="button"
              className="capsule-button"
              data-posture={preset}
              aria-pressed={(pendingPosture ?? posture.posture) === preset}
              aria-label={label}
              tabIndex={showsHinge ? -1 : undefined}
              disabled={!posture.settable?.includes(preset)}
              onClick={() => onFoldPosture(preset)}
            >
              <Icon name={flipFoldable ? flipIcon : bookIcon} className="icon w-4 h-4" />
            </button>
          </MacTooltip>
        ))}
      </div>

      {showsHinge && (
        <div className="absolute inset-y-0 right-0 left-1.5 flex items-center gap-1.5 px-1">
          <span className="visually-hidden">Hinge Angle</span>
          <MacSlider
            id="hinge-angle"
            min={0}
            max={180}
            step={1}
            value={shown}
            ariaLabel="Hinge Angle"
            ariaValueText={angleLabel === '–' ? 'Unknown' : `${Math.round(shown)}°`}
            title={`Hinge Angle, ${Math.round(shown)}°`}
            className="flex-1"
            onValueChange={(degrees) => {
              const whole = Math.round(degrees);
              if (whole === dragging) return;
              setDragging(whole);
              onFoldAngle(whole);
            }}
            onValueCommitted={(degrees) => {
              setDragging(null);
              const stopped = Math.round(degrees);
              if (stopped < HINGE_SNAP_DEGREES) onFoldPosture('closed');
              else if (stopped > 180 - HINGE_SNAP_DEGREES) onFoldPosture('open');
            }}
          />
          <output
            id="hinge-value"
            htmlFor="hinge-angle"
            aria-hidden="true"
            className="w-[4ch] flex-none text-[11px] font-medium text-secondary tabular-nums text-right"
          >
            {`${Math.round(shown)}°`}
          </output>
        </div>
      )}
    </div>
  );
}
