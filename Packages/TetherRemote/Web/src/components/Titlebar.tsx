// The title bar above the mirror canvas, matching the Mac app's CanvasToolbar: sidebar toggle,
// device name/system, Capture Keyboard, Zoom (Out / Fit / 1:1 / In), Design Tools, Device Frame,
// More Actions (Type Text, Hide Keyboard, Copy Screen, Inspect Views, Show Touches, the System items,
// Lock, Volume, Mute, Siri or Assistant, Import Media, Reconnect, Start/Shut Down, Appearance), and
// the Right Inspector toggle.

import {
  Bell,
  ChevronLeft,
  Copy,
  Fingerprint,
  ImagePlus,
  Keyboard,
  KeyboardOff,
  Layers3,
  LayoutGrid,
  Lock,
  Mic,
  Monitor,
  Moon,
  Play,
  Power,
  RefreshCw,
  Search,
  SlidersHorizontal,
  Sun,
  Vibrate,
  Volume1,
  Volume2,
  VolumeX,
} from 'lucide-react';
import type { Ref } from 'react';
import { assistantButton, muteMenuItem } from '../lib/deviceActions.ts';
import type { SystemActionName, SystemMenuItem } from '../lib/deviceActions.ts';
import { describeSystem } from '../lib/devices.ts';
import type { StreamCodecPreference } from '../lib/streamCodec.ts';
import type {
  DesignToolsState,
  Device,
  DeviceCapabilities,
  HardwareButton,
  MirrorStatus,
} from '../types.ts';
import {
  MacMenu,
  MacMenuCheckboxItem,
  MacMenuItem,
  MacMenuRadioGroup,
  MacMenuSeparator,
} from '../ui/MacMenu.tsx';
import { MacTooltip } from '../ui/MacTooltip.tsx';
import { DesignToolsPopover } from './DesignToolsPopover.tsx';
import { Icon } from './Icon.tsx';

const SYSTEM_ICONS: Record<SystemActionName, typeof Bell> = {
  control_center: SlidersHorizontal,
  notification_center: Bell,
  spotlight: Search,
};

export type ThemeMode = 'system' | 'light' | 'dark';

export interface ZoomControlsState {
  mode: 'fit' | number;
  canZoomIn: boolean;
  canZoomOut: boolean;
}

interface TitlebarProps {
  gridActive: boolean;
  onToggleGrid: () => void;
  device: Device | null;
  activeDisplayLabel?: 'Cover' | 'Inner' | null;
  mirrorStatus: MirrorStatus;
  capabilities: DeviceCapabilities | undefined;
  sidebarShown: boolean;
  compact: boolean;
  onShowSidebar: () => void;
  showSidebarButtonRef: Ref<HTMLButtonElement>;
  capturesKeyboard: boolean;
  onToggleCaptureKeyboard: () => void;
  zoom: ZoomControlsState;
  onZoomOut: () => void;
  onZoomFit: () => void;
  onZoomActual: () => void;
  onZoomIn: () => void;
  designTools: DesignToolsState;
  onChangeDesignTools: (patch: Partial<DesignToolsState>) => void;
  onPickComparison: (file: File) => void;
  onClearComparison: () => void;
  showsFrame: boolean;
  onToggleFrame: () => void;
  showTouches: boolean;
  onToggleShowTouches: (checked: boolean) => void;
  /** Left out while the live device takes no photos or videos. */
  onImportMedia?: () => void;
  onOpenTypeText: () => void;
  canGoBack: boolean;
  onGoBack: () => void;
  canHideKeyboard: boolean;
  onHideKeyboard: () => void;
  canShake: boolean;
  onShake: () => void;
  canTouchFingerprint: boolean;
  onTouchFingerprint: () => void;
  /** Control Center, Notification Center and Spotlight, as the device has them. */
  systemItems: SystemMenuItem[];
  onSystemAction: (action: SystemActionName) => void;
  canMute: boolean;
  muted: boolean;
  /** Mute or Unmute is still stepping the volume. */
  muting: boolean;
  onToggleMute: () => void;
  onCopyScreen: () => void;
  canInspectViews: boolean;
  onInspectViews: () => void;
  onPressButton: (button: HardwareButton) => void;
  onReconnect: () => void;
  canShutdown: boolean;
  onBoot: (device: Device) => void;
  onShutdown: (device: Device) => void;
  inspectorAvailable: boolean;
  inspectorShown: boolean;
  onToggleInspector: () => void;
  themeMode: ThemeMode;
  onThemeChange: (mode: ThemeMode) => void;
  streamCodec: StreamCodecPreference;
  onStreamCodecChange: (preference: StreamCodecPreference) => void;
}

const CODEC_OPTIONS: readonly { value: StreamCodecPreference; label: string }[] = [
  { value: 'auto', label: 'Auto' },
  { value: 'h264', label: 'H.264' },
  { value: 'mjpeg', label: 'MJPEG' },
];

const THEME_OPTIONS: readonly { value: ThemeMode; label: string; icon: React.ReactNode }[] = [
  { value: 'system', label: 'System', icon: <Monitor className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden /> },
  { value: 'light', label: 'Light', icon: <Sun className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden /> },
  { value: 'dark', label: 'Dark', icon: <Moon className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden /> },
];

export function Titlebar({
  gridActive,
  onToggleGrid,
  device,
  activeDisplayLabel = null,
  mirrorStatus,
  capabilities,
  sidebarShown,
  compact,
  onShowSidebar,
  showSidebarButtonRef,
  capturesKeyboard,
  onToggleCaptureKeyboard,
  zoom,
  onZoomOut,
  onZoomFit,
  onZoomActual,
  onZoomIn,
  designTools,
  onChangeDesignTools,
  onPickComparison,
  onClearComparison,
  showsFrame,
  onToggleFrame,
  showTouches,
  onToggleShowTouches,
  onImportMedia,
  onOpenTypeText,
  canGoBack,
  onGoBack,
  canHideKeyboard,
  onHideKeyboard,
  canShake,
  onShake,
  canTouchFingerprint,
  onTouchFingerprint,
  systemItems,
  onSystemAction,
  canMute,
  muted,
  muting,
  onToggleMute,
  onCopyScreen,
  canInspectViews,
  onInspectViews,
  onPressButton,
  onReconnect,
  canShutdown,
  onBoot,
  onShutdown,
  inspectorAvailable,
  inspectorShown,
  onToggleInspector,
  themeMode,
  onThemeChange,
  streamCodec,
  onStreamCodecChange,
}: TitlebarProps) {
  const isAndroid = device?.platform === 'android';
  const hasPicture = mirrorStatus === 'live';
  const inspectorLabel = inspectorShown ? 'Hide Inspector' : 'Show Inspector';
  const frameLabel = showsFrame ? 'Hide Device Frame' : 'Show Device Frame';
  const keyboardLabel = capturesKeyboard ? 'Release Keyboard' : 'Capture Keyboard';
  const viewLabel = gridActive ? 'Switch to Single View' : 'Switch to Grid View';
  const subtitle = device
    ? [describeSystem(device), activeDisplayLabel].filter(Boolean).join(' · ')
    : '';

  return (
    <header className="relative z-10 flex flex-none items-center gap-3 h-[52px] px-4">
      <MacTooltip label="Show Sidebar">
        <button
          ref={showSidebarButtonRef}
          id="sidebar-show"
          type="button"
          className="glass-button -ml-1"
          aria-label="Show Sidebar"
          aria-controls="sidebar"
          aria-expanded={sidebarShown}
          hidden={sidebarShown && !compact}
          onClick={onShowSidebar}
        >
          <Icon name="sidebar" />
        </button>
      </MacTooltip>

      <div className="min-w-0 flex flex-col justify-center">
        <h2
          id="device-title"
          className="text-[13px] font-semibold leading-tight text-primary truncate"
        >
          {gridActive ? 'Devices' : device?.name ?? 'Tether'}
        </h2>
        <p
          id="device-subtitle"
          className="text-[11px] leading-tight text-secondary truncate mt-0.5"
        >
          {subtitle}
        </p>
      </div>

      <div className="flex flex-none items-center gap-2 ml-auto">
        <MacTooltip label={viewLabel}>
          <button
            type="button"
            className="glass-button"
            aria-label="Grid View"
            aria-pressed={gridActive}
            onClick={onToggleGrid}
          >
            <LayoutGrid size={16} strokeWidth={1.8} aria-hidden="true" />
          </button>
        </MacTooltip>
        <MacTooltip label={keyboardLabel}>
          <button
            id="button-capture-keyboard"
            type="button"
            className={`glass-button ${capturesKeyboard ? 'bg-accent! text-on-accent! border-accent!' : ''}`}
            aria-label={keyboardLabel}
            aria-pressed={capturesKeyboard}
            hidden={gridActive}
            disabled={!capabilities?.keyboard || !hasPicture}
            onClick={onToggleCaptureKeyboard}
          >
            <Icon name="keyboard" className="icon w-4 h-4" />
          </button>
        </MacTooltip>

        <div className="capsule titlebar-capsule" role="group" aria-label="Zoom" hidden={gridActive}>
          <MacTooltip label="Zoom Out" shortcut="⌘−">
            <button
              id="button-zoom-out"
              type="button"
              className="capsule-button"
              aria-label="Zoom Out"
              disabled={!hasPicture || !zoom.canZoomOut}
              onClick={onZoomOut}
            >
              <Icon name="zoom-out" className="icon w-4 h-4" />
            </button>
          </MacTooltip>
          <MacTooltip label="Zoom to Fit" shortcut="⌘0">
            <button
              id="button-zoom-fit"
              type="button"
              className="capsule-button"
              aria-label="Zoom to Fit"
              aria-pressed={zoom.mode === 'fit'}
              disabled={!hasPicture}
              onClick={onZoomFit}
            >
              <Icon name="zoom-fit" className="icon w-4 h-4" />
            </button>
          </MacTooltip>
          <MacTooltip label="Actual Size" shortcut="⌘1">
            <button
              id="button-zoom-actual"
              type="button"
              className="capsule-button"
              aria-label="Actual Size"
              aria-pressed={zoom.mode === 1}
              disabled={!hasPicture}
              onClick={onZoomActual}
            >
              <Icon name="zoom-actual" className="icon w-4 h-4" />
            </button>
          </MacTooltip>
          <MacTooltip label="Zoom In" shortcut="⌘+">
            <button
              id="button-zoom-in"
              type="button"
              className="capsule-button"
              aria-label="Zoom In"
              disabled={!hasPicture || !zoom.canZoomIn}
              onClick={onZoomIn}
            >
              <Icon name="zoom-in" className="icon w-4 h-4" />
            </button>
          </MacTooltip>
        </div>

        <div className="capsule titlebar-capsule">
          {!gridActive && (
            <DesignToolsPopover
              disabled={!hasPicture}
              state={designTools}
              onChange={onChangeDesignTools}
              onPickComparison={onPickComparison}
              onClearComparison={onClearComparison}
            />
          )}

          <MacTooltip label={frameLabel}>
            <button
              id="button-frame-toggle"
              type="button"
              className="capsule-button"
              aria-label={frameLabel}
              aria-pressed={showsFrame}
              hidden={gridActive}
              disabled={!device}
              onClick={onToggleFrame}
            >
              <Icon name={isAndroid ? 'android-frame' : 'device-frame'} className="icon w-4 h-4" />
            </button>
          </MacTooltip>

          <MacMenu
            trigger={(
              <button
                id="button-more-actions"
                type="button"
                className="capsule-button"
                aria-label="More Actions"
                title="More Actions"
              >
                <Icon name="ellipsis" className="icon w-4 h-4" />
              </button>
            )}
          >
            {device && (
              <>
                <MacMenuItem
                  icon={<Keyboard className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label="Type Text…"
                  disabled={!capabilities?.keyboard || !hasPicture}
                  onClick={onOpenTypeText}
                />
                {canHideKeyboard && (
                  <MacMenuItem
                    icon={<KeyboardOff className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Hide Keyboard"
                    disabled={device.state !== 'booted'}
                    onClick={onHideKeyboard}
                  />
                )}
                <MacMenuItem
                  icon={<Copy className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label="Copy Screen"
                  disabled={device.state !== 'booted'}
                  onClick={onCopyScreen}
                />
                {canInspectViews && (
                  <MacMenuItem
                    icon={<Layers3 className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Inspect Views…"
                    disabled={device.state !== 'booted'}
                    onClick={onInspectViews}
                  />
                )}
                <MacMenuCheckboxItem
                  label="Show Touches"
                  checked={showTouches}
                  onCheckedChange={onToggleShowTouches}
                />
                <MacMenuSeparator />
                {isAndroid && canGoBack && (
                  <MacMenuItem
                    icon={<ChevronLeft className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Back"
                    disabled={device.state !== 'booted'}
                    onClick={onGoBack}
                  />
                )}
                <MacMenuItem
                  icon={<LayoutGrid className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label={isAndroid ? 'Recents' : 'App Switcher'}
                  disabled={!capabilities?.buttons}
                  onClick={() => onPressButton('appSwitcher')}
                />
                {systemItems.map((item) => {
                  const SystemIcon = SYSTEM_ICONS[item.action];
                  return (
                    <MacMenuItem
                      key={item.action}
                      icon={<SystemIcon className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                      label={item.label}
                      disabled={device.state !== 'booted'}
                      onClick={() => onSystemAction(item.action)}
                    />
                  );
                })}
                <MacMenuItem
                  icon={isAndroid
                    ? <Power className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />
                    : <Lock className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label={isAndroid ? 'Power' : 'Lock'}
                  disabled={!capabilities?.buttons}
                  onClick={() => onPressButton('lock')}
                />
                <MacMenuItem
                  icon={<Volume2 className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label="Volume Up"
                  disabled={!capabilities?.buttons}
                  onClick={() => onPressButton('volumeUp')}
                />
                <MacMenuItem
                  icon={<Volume1 className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label="Volume Down"
                  disabled={!capabilities?.buttons}
                  onClick={() => onPressButton('volumeDown')}
                />
                {canMute && (
                  <MacMenuItem
                    icon={<VolumeX className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label={muteMenuItem(muted, muting).label}
                    disabled={device.state !== 'booted' || muteMenuItem(muted, muting).disabled}
                    onClick={onToggleMute}
                  />
                )}
                <MacMenuItem
                  icon={<Mic className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label={assistantButton(device).label}
                  disabled={!capabilities?.buttons}
                  onClick={() => onPressButton(assistantButton(device).button)}
                />
                <MacMenuSeparator />
                {canShake && (
                  <>
                    <MacMenuItem
                      icon={<Vibrate className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                      label="Shake"
                      shortcut="⌃⌘Z"
                      disabled={device.state !== 'booted'}
                      onClick={onShake}
                    />
                    <MacMenuSeparator />
                  </>
                )}
                {canTouchFingerprint && (
                  <>
                    <MacMenuItem
                      icon={<Fingerprint className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                      label="Touch Fingerprint Sensor"
                      disabled={device.state !== 'booted'}
                      onClick={onTouchFingerprint}
                    />
                    <MacMenuSeparator />
                  </>
                )}
                {onImportMedia && (
                  <>
                    <MacMenuItem
                      icon={<ImagePlus className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                      label="Import Media…"
                      onClick={onImportMedia}
                    />
                    <MacMenuSeparator />
                  </>
                )}
                <MacMenuItem
                  icon={<RefreshCw className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                  label="Reconnect"
                  disabled={device.state !== 'booted'}
                  onClick={onReconnect}
                />
                {device.kind !== 'physical' && device.state === 'shutdown' && device.canBoot && (
                  <MacMenuItem
                    icon={<Play className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Start"
                    onClick={() => onBoot(device)}
                  />
                )}
                {device.kind !== 'physical' && device.state === 'booted' && canShutdown && (
                  <MacMenuItem
                    icon={<Power className="w-3.5 h-3.5" strokeWidth={1.8} aria-hidden />}
                    label="Shut Down"
                    onClick={() => onShutdown(device)}
                  />
                )}
                <MacMenuSeparator />
              </>
            )}
            <MacMenuRadioGroup
              label="Stream Codec"
              value={streamCodec}
              options={CODEC_OPTIONS}
              onValueChange={onStreamCodecChange}
            />
            <MacMenuSeparator />
            <MacMenuRadioGroup
              label="Appearance"
              value={themeMode}
              options={THEME_OPTIONS}
              onValueChange={onThemeChange}
            />
          </MacMenu>
        </div>

        <MacTooltip label={inspectorLabel} shortcut="⌥⌘I">
          <button
            id="button-tools"
            type="button"
            className="glass-button"
            aria-label={inspectorLabel}
            aria-controls="tools"
            aria-expanded={inspectorShown}
            aria-pressed={inspectorShown}
            hidden={!inspectorAvailable}
            onClick={onToggleInspector}
          >
            <Icon name="inspector" />
          </button>
        </MacTooltip>
      </div>
    </header>
  );
}
