// Keep the Mac's navigation, capture and rotation controls below the mirror.

import { DestructiveButton } from '../ui/MacControls.tsx';
import { LockKeyholeOpen, Mic, Trash2 } from 'lucide-react';
import { useEffect, useState } from 'react';
import { pageMicrophone } from '../lib/microphone.ts';
import { ORIENTATIONS } from '../lib/deviceActions.ts';
import { isAndroidFlip, postureAngle } from '../lib/frame.ts';
import { SESSION_RECORD, SHORTCUTS } from '../lib/shortcuts.ts';
import { formatDuration } from '../lib/tools.ts';
import type {
  Device, DeviceCapabilities, FoldableState, HardwareButton, Orientation, Posture,
} from '../types.ts';
import { MacContextMenu, MacMenuItem, MacMenuRadioGroup, MacMenuSeparator } from '../ui/MacMenu.tsx';
import { MacSlider } from '../ui/MacSlider.tsx';
import { MacTooltip, MacTooltipGroup } from '../ui/MacTooltip.tsx';
import type { AgentStore } from '../lib/agents.ts';
import { Icon } from './Icon.tsx';
import { McpPill } from './McpPill.tsx';

interface ToolbarProps {
  /** A dashboard booking offers only navigation, text, touches and turns. */
  screenOnly?: boolean;
  microphoneStatus: 'off' | 'waiting' | 'live';
  device: Device | null;
  connected: boolean;
  capabilities: DeviceCapabilities | undefined;
  posture: FoldableState | null;
  pendingAngle: number | null;
  /** The posture asked for while the hinge moves there: pressed in place of the one it passes. */
  pendingPosture?: Posture | null;
  capturingScreenshot: boolean;
  canRecord: boolean;
  /** Fleet handles a second shortcut. The browser preview uses the Live shortcut. */
  sessionRecordingShortcut: boolean;
  canGoBack: boolean;
  recording: boolean;
  recordingBusy: boolean;
  /** When the recording under way began, in `Date.now()` time. */
  recordingStartedAt: number | null;
  onPressButton: (button: HardwareButton) => void;
  /**
   * Asks the person at the Mac to unlock the device. Only for a host without the page's own keypad,
   * which cannot say whether the device is locked.
   */
  onRequestUnlock?: () => void;
  unlocking: boolean;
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
  screenOnly = false,
  device,
  connected,
  capabilities,
  posture,
  pendingAngle,
  pendingPosture = null,
  capturingScreenshot,
  canRecord,
  sessionRecordingShortcut,
  canGoBack,
  recording,
  recordingBusy,
  recordingStartedAt,
  onPressButton,
  onGoBack,
  onRequestUnlock,
  unlocking,
  onScreenshot,
  microphoneStatus,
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
    : sessionRecordingShortcut ? 'Start Recording' : 'Record Screen';

  const reason = posture && !posture.settable.length && !posture.angleSettable
    ? posture.unsupportedReason ?? 'This device can’t be folded from here.'
    : '';
  const displayedAngle = pendingAngle ?? postureAngle(posture);
  const microphoneLabel = microphoneStatus === 'live' ? 'Stop Sharing Microphone' : 'Cancel Microphone Sharing';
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
            {!screenOnly && <span className="w-px h-4 mx-0.5 bg-separator flex-none" aria-hidden="true" />}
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

        {!screenOnly && onRequestUnlock && (
          <MacTooltip label={unlocking ? 'Waiting for the Mac…' : 'Request Unlock on Mac'} side="top">
            <button type="button" className="capsule-button" aria-label="Request Unlock on Mac"
              disabled={!connected || unlocking} onClick={onRequestUnlock}>
              <LockKeyholeOpen className="icon w-4 h-4" />
            </button>
          </MacTooltip>
        )}
        {!screenOnly && <MacTooltip label="Screenshot" shortcut={SHORTCUTS.screenshot.symbols} side="top">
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
        </MacTooltip>}

        {!screenOnly && canRecord && (
          <MacTooltip
            label={recordLabel}
            shortcut={sessionRecordingShortcut ? SESSION_RECORD.symbols : SHORTCUTS.record.symbols}
            side="top"
          >
            <button
              id="button-record"
              type="button"
              className="capsule-button record-button inline-flex items-center justify-center"
              aria-label={recordLabel}
              aria-keyshortcuts={sessionRecordingShortcut ? 'Meta+Shift+Y Meta+Alt+R' : 'Meta+Alt+R'}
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
            <DestructiveButton icon={Trash2} className="size-8!" aria-label="Discard Recording" onClick={onDiscardRecording} />
          </MacTooltip>
        )}

        {/* Starting microphone sharing belongs to More Actions. Stopping stays one click away. */}
        {microphoneStatus !== 'off' && (
          <MacTooltip label={microphoneLabel} side="top">
            <button
              type="button"
              id="button-microphone"
              className="capsule-button"
              aria-label={microphoneLabel}
              data-microphone={microphoneStatus}
              onClick={() => pageMicrophone.stop()}
            >
              <Mic className="icon w-4 h-4" aria-hidden />
            </button>
          </MacTooltip>
        )}
      </div>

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

        {!screenOnly && device && <McpPill store={agents} deviceId={device.id} onShowAllActivity={onShowAgentActivity} />}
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
